//! Recording into, and restoring from, the journal stores outside the project's git objects
//! ([`journal_store`](crate::journal_store)): nothing here writes an object or a ref of the project.

use crate::error::{Error, LOCKED, Result};
use crate::git::{Files, Git};
use crate::journal::{self, Event, Rec, SnapshotSource};
use crate::journal_spool::{Captured, Shot, Stored, Tip};
use crate::journal_store::{Staging, Store, View, reading};
use crate::repo::Repo;
use std::collections::BTreeMap;
use std::time::Duration;

/// Take the snapshot of a step for `store`, and what else belongs to the moment. `ready`: a ready tree resolved.
pub(crate) fn capture(
    repo: &Repo,
    store: &Store,
    session: &str,
    r: &Rec,
    snap: &Option<SnapshotSource>,
    ready: Option<(String, Option<String>)>,
) -> Result<Captured> {
    let (dir, git_dir) = journal::place_of(repo, snap)?;
    // a ready tree belongs to no worktree: only the step names its branch
    let branch =
        if ready.is_some() { r.branch.clone() } else { r.branch.clone().or_else(|| journal::head_branch(&git_dir)) };
    // (a step without a snapshot makes the store when it is published)
    let writing = if snap.is_some() { store.begin(repo)? } else { None };
    let tip = store.tip(repo, session)?.map_or_else(Tip::default, |(name, e)| Tip { name: Some(name), event: Some(e) });
    let at = repo.git.at(&dir);
    // (the tree, the project commit it was taken on)
    let (tree, base) = match (snap, ready) {
        (None, _) => return Ok(Captured { shot: None, branch, tip, writing }),
        (Some(_), Some((tree, parent))) => {
            store.import(repo, &repo.git, &tree)?;
            (tree, parent)
        }
        (Some(SnapshotSource::Dir(s)), None) => {
            let tree = journal::snapshot_tree(repo, store, &dir, &git_dir, s.exclude)?;
            let common = journal::same_common_dir(&git_dir, repo);
            let from_files = common
                .as_ref()
                .filter(|_| !repo.sha256)
                .and_then(|c| Files::new(&git_dir, c, repo.git.envs()))
                .and_then(|f| f.ref_id("HEAD"));
            (tree, from_files.unwrap_or_else(|| at.rev("HEAD")))
        }
        (Some(SnapshotSource::Tree(_)), None) => unreachable!("a ready tree is resolved before"),
    };
    let last = tip.event.as_ref();
    // the commit of the step before is used again when nothing changed
    let same = last.filter(|e| e.tree.as_deref() == Some(tree.as_str())).and_then(|e| e.snapshot.as_deref());
    let same = same.is_some_and(|s| store.odb().is_some_and(|o| o.has("commit", s)));
    let base_tree = match &base {
        Some(b) if last.is_none_or(|e| e.tree.is_none()) => {
            at.run(&["rev-parse", "--verify", "-q", &format!("{b}^{{tree}}")]).ok()
        }
        _ => None,
    };
    let commit = if same { None } else { Some(store.write_snapshot(repo, &tree, base.as_deref())?) };
    Ok(Captured { shot: Some(Shot { tree, commit, base, base_tree }), branch, tip, writing })
}

/// Write an accepted step into `store`, after `tip`.
pub(crate) fn publish(repo: &Repo, store: &Store, step: &Stored, tip: Tip) -> Result<Event> {
    for (name, bytes) in &step.attach {
        repo.check_record(name, bytes, "")?;
    }
    let _writing = store.begin(repo)?;
    let mut tip = tip;
    for attempt in 0..200u64 {
        // (no prune runs while `_writing` lives)
        step.check_there(&tip)?;
        let (snapshot, changed) = step.snapshot(repo, store, tip.event.as_ref())?;
        let ev = step.event(tip.event.as_ref(), snapshot, changed);
        if repo.is_safe() {
            Stored::check_event(repo, &ev)?;
        }
        let last = tip.name.clone().zip(tip.event.clone());
        if store.add(repo, &ev, &step.attach, last.as_ref())? {
            return Ok(ev);
        }
        // back off a little, more each time, so that many writers spread out
        std::thread::sleep(Duration::from_micros(200 * (attempt + 1).min(25)));
        tip = store
            .tip(repo, &step.session)?
            .map_or_else(Tip::default, |(name, e)| Tip { name: Some(name), event: Some(e) });
        if let Some(ev) = crate::journal_spool::already(repo, store, step, &tip)? {
            return Ok(ev);
        }
    }
    Err(Error::new(LOCKED, "busy", format!("journal {} keeps moving; try again", step.session)))
}

/// The user's index of a moment: a copy git may stage into, with its contents outside the project's objects. The
/// real index stays as it is, so nothing a restore brings back becomes an object of the project before the user
/// commits it.
pub(crate) struct AsideIndex {
    pub git: Git,
    file: std::path::PathBuf,
    _objects: Staging,
}

impl Drop for AsideIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(self.file.with_extension("index.lock"));
    }
}

/// `skip-worktree` entries: path → (mode, id). They are not on disk (a sparse worktree), only the index has them.
type Skipped = BTreeMap<String, (String, String)>;

fn skipped(git: &Git) -> Result<Skipped> {
    let out = git.run(&["ls-files", "-s", "-t", "-z"])?;
    Ok(out
        .split('\0')
        .filter_map(|e| {
            let (info, path) = e.split_once('\t')?;
            let f: Vec<&str> = info.split_whitespace().collect();
            matches!(f[..], ["S", _, _, "0"]).then(|| (path.to_string(), (f[1].to_string(), f[2].to_string())))
        })
        .collect())
}

impl AsideIndex {
    pub fn new(repo: &Repo, view: &View) -> Result<AsideIndex> {
        let objects = Staging::new(repo, view.objects.clone())?;
        let real = match repo.git.env_value("GIT_INDEX_FILE").filter(|v| !v.is_empty()) {
            Some(f) => repo.root.join(f),
            None => repo.git_dir.join("index"),
        };
        let file = repo.spruce_dir()?.join(format!("aside-{}-{}.index", std::process::id(), crate::util::rand_hex(6)));
        if real.is_file() {
            std::fs::copy(&real, &file)?;
            // as in `snapshot_tree`: git tells racily clean files by the index file's time
            let mtime = std::fs::metadata(&real)?.modified()?;
            std::fs::File::options().write(true).open(&file)?.set_modified(mtime)?;
        }
        let git = objects.git(&repo.git).with_env("GIT_INDEX_FILE", &file.to_string_lossy());
        Ok(AsideIndex { git, file, _objects: objects })
    }

    /// Bring what only an index can say into the real one: the files a sparse worktree does not have on disk.
    pub fn settle(&self, repo: &Repo) -> Result<()> {
        if crate::sparse::current(repo).is_none() {
            return Ok(());
        }
        let (before, after) = (skipped(&repo.git)?, skipped(&self.git)?);
        for path in before.keys().filter(|p| !after.contains_key(*p) && !repo.root.join(p).exists()) {
            repo.git.run(&["rm", "-q", "--cached", "--sparse", "--", &format!(":(top,literal){path}")])?;
        }
        for (path, (mode, id)) in after.iter().filter(|(p, v)| before.get(*p) != Some(v)) {
            if repo.git.ok(&["cat-file", "-e", id]) {
                // (an object the project has: a commit that takes it checks it)
                let entry = format!("{mode},{id},{path}");
                repo.git.vetted().run(&["update-index", "--add", "--cacheinfo", &entry])?;
                repo.git.run(&["update-index", "--skip-worktree", "--", path])?;
            } else {
                // the project does not have these contents: they come back as a file on disk
                let data = self.git.run_bytes(&["cat-file", "blob", id], None)?;
                crate::ops::undo::write_file(&repo.root.join(path), &data, Some(mode))?;
                if before.contains_key(path) {
                    repo.git.run(&["update-index", "--no-skip-worktree", "--", path])?;
                }
            }
        }
        Ok(())
    }
}

/// `git` reading the snapshots of `view`: for commands that write nothing.
pub(crate) fn read_with(repo: &Repo, view: &View) -> Git {
    reading(&repo.git, &[view])
}

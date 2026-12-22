//! Recording into, and restoring from, the journal stores outside the project's git objects
//! ([`journal_store`](crate::journal_store)): nothing here writes an object or a ref of the project.

use crate::error::{Error, LOCKED, Result};
use crate::git::{Files, Git};
use crate::journal::{self, Event, FORMAT, Rec, SnapshotSource};
use crate::journal_store::{BASE, Staging, Store, View, reading};
use crate::repo::Repo;
use crate::util::{now, one_line};
use std::collections::BTreeMap;
use std::time::Duration;

/// [`journal::append_from`] for `store`, the active one.
pub(crate) fn append(
    repo: &Repo,
    store: &Store,
    session: &str,
    agent: &str,
    r: Rec,
    snap: Option<SnapshotSource>,
) -> Result<Event> {
    // a ready tree is resolved first: a bad name leaves the journal as it is
    let ready = match &snap {
        Some(SnapshotSource::Tree(name)) => Some(journal::resolve_tree(repo, name)?),
        _ => None,
    };
    if let Some((tree, _)) = &ready {
        repo.check_tree(tree, "snapshot")?;
    }
    let (dir, git_dir) = journal::place_of(repo, &snap)?;
    let r = journal::masked(repo, r)?;
    for (name, bytes) in &r.attach {
        repo.check_record(name, bytes, "")?;
    }
    let _writing = store.begin(repo)?;
    let mut tip = store.tip(repo, session)?;
    let at = repo.git.at(&dir);
    // (the tree, the project commit it was taken on)
    let taken = match (&snap, &ready) {
        (None, _) => None,
        (Some(_), Some((tree, parent))) => {
            store.import(repo, &repo.git, tree)?;
            Some((tree.clone(), parent.clone()))
        }
        (Some(SnapshotSource::Dir(s)), None) => {
            let tree = journal::snapshot_tree(repo, store, &dir, &git_dir, s.exclude)?;
            let common = journal::same_common_dir(&git_dir, repo);
            let from_files = common
                .as_ref()
                .filter(|_| !repo.sha256)
                .and_then(|c| Files::new(&git_dir, c, repo.git.envs()))
                .and_then(|f| f.ref_id("HEAD"));
            Some((tree, from_files.unwrap_or_else(|| at.rev("HEAD"))))
        }
        (Some(SnapshotSource::Tree(_)), None) => unreachable!("a ready tree is resolved above"),
    };
    // snapshot: reuse the previous one when nothing changed
    let (tree, snapshot, changed) = match taken {
        None => (None, None, false),
        Some((tree, base)) => {
            let last = tip.as_ref().map(|(_, e)| e);
            let same = last.filter(|e| e.tree.as_deref() == Some(tree.as_str())).and_then(|e| e.snapshot.clone());
            match same.filter(|s| store.odb().is_some_and(|o| o.has("commit", s))) {
                Some(s) => (Some(tree), Some(s), false),
                None => {
                    let before = last.and_then(|e| e.tree.clone()).or_else(|| {
                        let base = base.as_ref()?;
                        at.run(&["rev-parse", "--verify", "-q", &format!("{base}^{{tree}}")]).ok()
                    });
                    // no parent: the project's history is not part of a journal kept elsewhere
                    let base = base.map(|b| format!("\n\n{BASE}{b}")).unwrap_or_default();
                    let odb = store.odb().expect("a store outside the project has a writer");
                    let c = odb.commit(&tree, &[], &repo.identity_string(), &format!("spruce snapshot{base}"))?;
                    let changed = before.as_deref() != Some(tree.as_str());
                    (Some(tree), Some(c), changed)
                }
            }
        }
    };
    // a ready tree belongs to no worktree: only the step names its branch
    let branch = if ready.is_some() { r.branch } else { r.branch.or_else(|| journal::head_branch(&git_dir)) };
    let time = r.time.unwrap_or_else(now);
    for attempt in 0..200u64 {
        // (no prune runs while `_writing` lives)
        repo.check_completing(session, tip.is_some())?;
        let last = tip.as_ref().map(|(_, e)| e);
        let ev = Event {
            format: FORMAT,
            seq: last.map_or(1, |e| e.seq + 1),
            time: time.clone(),
            session: session.into(),
            agent: agent.into(),
            branch: branch.clone(),
            kind: r.kind.clone(),
            summary: one_line(&r.summary, 120),
            data: r.data.clone(),
            snapshot: snapshot.clone(),
            tree: tree.clone(),
            changed,
            keep: r.keep || last.is_some_and(|e| e.keep),
        };
        if repo.is_safe() {
            let text = serde_json::to_string_pretty(&ev)?;
            repo.check_record("event.json", text.as_bytes(), &format!("{}: {}", ev.kind, ev.summary))?;
        }
        if store.add(repo, &ev, &r.attach, tip.as_ref())? {
            return Ok(ev);
        }
        // back off a little, more each time, so that many writers spread out
        std::thread::sleep(Duration::from_micros(200 * (attempt + 1).min(25)));
        tip = store.tip(repo, session)?;
    }
    Err(Error::new(LOCKED, "busy", format!("journal {session} keeps moving; try again")))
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

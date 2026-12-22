//! Objects of an operation in progress. An operation makes several objects (a commit, its metadata, a journal event)
//! and may be refused at a later one, or when it comes to publishing them. So while it runs, what it writes goes to a
//! private folder next to the store, and moves into the store when the first ref is about to name it, or when the
//! operation succeeds. A refused operation leaves the store as it was.
//!
//! A file that names such objects (the index a snapshot keeps for the next one) waits with them.
//!
//! A hold belongs to the thread that began it: what other threads write with the same repository is theirs.

use super::Guard;
use crate::error::{Error, GENERAL, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::ThreadId;

/// A name no other process and no other thread uses.
pub(super) fn unique(what: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!("{what}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed))
}

/// A folder git takes for an object store, with the repository's own as its alternate. Removed when dropped.
#[derive(Debug)]
pub(super) struct Place {
    pub dir: PathBuf,
    /// The store it stands in front of.
    pub objects: PathBuf,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Place {
    /// `base`: a scratch folder outside the object store.
    pub(super) fn new(base: &Path, objects: PathBuf) -> Result<Place> {
        std::fs::create_dir_all(base)?;
        sweep(base);
        let at = objects.to_string_lossy().into_owned();
        if at.contains('\n') || at.starts_with('#') || at.starts_with('"') {
            let why = "the path of the object store cannot be named in an alternates file";
            return Err(super::cannot("write", "objects", why));
        }
        let dir = base.join(unique("quarantine"));
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&dir)?;
        // made before anything else can fail: the folder goes away with it
        let place = Place { dir, objects };
        std::fs::create_dir_all(place.dir.join("info"))?;
        std::fs::write(place.dir.join("info/alternates"), format!("{at}\n"))?;
        Ok(place)
    }

    /// Move everything into the store.
    fn release(self) -> Result<()> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&self.dir)?.map(|e| Ok(e?.path())).collect::<Result<_>>()?;
        dirs.retain(|d| d.file_name().is_some_and(|n| n != "info") && d.is_dir());
        for d in dirs {
            let to = self.objects.join(d.file_name().unwrap_or_default());
            std::fs::create_dir_all(&to)?;
            let mut files: Vec<PathBuf> = std::fs::read_dir(&d)?.map(|e| Ok(e?.path())).collect::<Result<_>>()?;
            // a pack is there once its index is
            files.sort_by_key(|f| (f.extension().is_some_and(|e| e == "idx"), f.clone()));
            for f in files {
                let name = f.file_name().unwrap_or_default();
                if name.to_string_lossy().starts_with("tmp_") || to.join(name).exists() {
                    continue;
                }
                std::fs::rename(&f, to.join(name))
                    .map_err(|e| Error::new(GENERAL, "git", format!("cannot store an object: {}", e.kind())))?;
            }
        }
        Ok(())
    }
}

/// Remove what a killed process left behind: it may hold what was refused.
fn sweep(base: &Path) {
    let old = |p: &Path| {
        let t = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
        t.elapsed().ok().map(|d| d.as_secs() > 24 * 3600)
    };
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = e.file_name();
        if name.to_string_lossy().starts_with("quarantine-") && old(&e.path()) == Some(true) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Files written under a temporary name (from, to); dropped before their time, they are removed.
#[derive(Debug, Default)]
struct Files(Vec<(PathBuf, PathBuf)>);

impl Drop for Files {
    fn drop(&mut self) {
        for (tmp, _) in &self.0 {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

/// Objects, and the files that name them.
#[derive(Debug, Default)]
struct Kept {
    place: Option<Place>,
    files: Files,
}

impl Kept {
    /// The objects into the store, then the files to their places. A file that cannot go there only costs the next
    /// snapshot its speed.
    fn release(mut self) -> Result<()> {
        if let Some(place) = self.place.take() {
            place.release()?;
        }
        for (tmp, to) in std::mem::take(&mut self.files.0) {
            if std::fs::rename(&tmp, &to).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
        Ok(())
    }
}

/// What one thread holds back.
#[derive(Debug)]
pub(super) struct Held {
    thread: ThreadId,
    /// Operations inside operations: the outermost decides.
    depth: usize,
    kept: Kept,
}

/// An operation in progress; dropped without [`Hold::keep`], what it wrote is gone.
pub(crate) struct Hold(Option<Arc<Guard>>);

impl Hold {
    pub(crate) fn begin(guard: Option<&Arc<Guard>>) -> Hold {
        if let Some(g) = guard {
            let me = std::thread::current().id();
            let mut all = g.held.lock().unwrap_or_else(|e| e.into_inner());
            match all.iter_mut().find(|h| h.thread == me) {
                Some(h) => h.depth += 1,
                None => all.push(Held { thread: me, depth: 1, kept: Kept::default() }),
            }
        }
        Hold(guard.cloned())
    }

    /// The operation succeeded.
    pub(crate) fn keep(mut self) -> Result<()> {
        let Some(g) = self.0.take() else { return Ok(()) };
        match g.end_hold() {
            Some(kept) => kept.release(),
            None => Ok(()),
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(g) = self.0.take() {
            drop(g.end_hold());
        }
    }
}

impl Guard {
    fn end_hold(&self) -> Option<Kept> {
        let me = std::thread::current().id();
        let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let i = all.iter().position(|h| h.thread == me)?;
        all[i].depth -= 1;
        if all[i].depth > 0 { None } else { Some(all.swap_remove(i).kept) }
    }

    /// The folder this thread's objects are held in, when there are any.
    pub(crate) fn held_dir(&self) -> Option<PathBuf> {
        let me = std::thread::current().id();
        let all = self.held.lock().unwrap_or_else(|e| e.into_inner());
        all.iter().find(|h| h.thread == me)?.kept.place.as_ref().map(|p| p.dir.clone())
    }

    /// The folder this thread's next object goes to; `None`: no operation holds them back, write to the store.
    /// `objects`: the store.
    pub(crate) fn hold_dir(&self, objects: Option<PathBuf>) -> Result<Option<PathBuf>> {
        let me = std::thread::current().id();
        let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let Some(h) = all.iter_mut().find(|h| h.thread == me) else { return Ok(None) };
        if h.kept.place.is_none() {
            let objects = objects.unwrap_or_else(|| self.common_dir.join("objects"));
            h.kept.place = Some(Place::new(&self.common_dir.join("spruce"), objects)?);
        }
        Ok(h.kept.place.as_ref().map(|p| p.dir.clone()))
    }

    /// A ref is about to name what is held: into the store with it.
    pub(crate) fn release_held(&self) -> Result<()> {
        let me = std::thread::current().id();
        let kept = {
            let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
            all.iter_mut().find(|h| h.thread == me).map(|h| std::mem::take(&mut h.kept))
        };
        kept.map_or(Ok(()), Kept::release)
    }

    /// Put `tmp` in the place of `to` once the objects it names are in the store: now, when none are held back.
    pub(crate) fn with_objects(&self, tmp: PathBuf, to: PathBuf) -> Result<()> {
        let me = std::thread::current().id();
        let file = Files(vec![(tmp, to)]);
        {
            let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(h) = all.iter_mut().find(|h| h.thread == me) {
                let mut file = file;
                h.kept.files.0.append(&mut file.0);
                return Ok(());
            }
        }
        Kept { place: None, files: file }.release()
    }
}

/// What a git command has to do with the objects held back.
pub(crate) enum Needs {
    /// Nothing: it never looks at them (and must not: a fetch would take them for objects the store has).
    Nothing,
    /// It reads them.
    Reads,
    /// It makes objects, which are held back too.
    Writes,
    /// It may make refs, or anything else, of them: they go into the store first.
    Store,
}

pub(crate) fn needs(args: &[&str]) -> Needs {
    let has = |list: &[&str]| args.iter().any(|a| list.contains(a));
    match crate::fsmonitor::subcommand(args) {
        "" | "check-ref-format" | "clone" | "config" | "count-objects" | "fetch" | "fsmonitor--daemon" | "init"
        | "ls-remote" | "merge-file" | "remote" | "stripspace" | "var" | "version" => Needs::Nothing,
        "commit-tree" | "mktree" | "write-tree" => Needs::Writes,
        "hash-object" if has(&["-w"]) => Needs::Writes,
        "archive" | "blame" | "cat-file" | "check-attr" | "check-ignore" | "describe" | "diff" | "diff-files"
        | "diff-index" | "diff-tree" | "for-each-ref" | "grep" | "hash-object" | "hook" | "log" | "ls-files"
        | "ls-tree" | "merge-base" | "merge-tree" | "name-rev" | "read-tree" | "rev-list" | "rev-parse" | "show"
        | "rm" | "shortlog" | "show-ref" | "status" | "symbolic-ref" | "update-index" => Needs::Reads,
        "worktree" if has(&["list"]) => Needs::Reads,
        // refs go away: nothing is named
        "branch" if has(&["-d", "-D"]) => Needs::Reads,
        "update-ref" if has(&["-d"]) => Needs::Reads,
        "merge" if has(&["--no-commit", "--abort"]) => Needs::Reads,
        _ => Needs::Store,
    }
}

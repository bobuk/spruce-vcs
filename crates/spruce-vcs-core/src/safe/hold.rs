//! Objects of an operation in progress. An operation makes several objects (a commit, its metadata, a journal event)
//! and may be refused at a later one, or when it comes to publishing them. So while it runs, what it writes goes to a
//! private folder next to the store, and moves into the store when the first ref is about to name it, or when the
//! operation succeeds. A refused operation leaves the store as it was.
//!
//! A file that names such objects (the index a snapshot keeps for the next one) waits with them.
//!
//! The project's objects and those of a journal kept elsewhere (`journal_store`) wait apart, each in front of its own
//! store ([`Target`]): what is held for one is never seen, or let in, as the other's. The contents of ordinary files
//! (`journal.mode = "local"`) wait the same way.
//!
//! A hold belongs to the thread that began it: what other threads write with the same repository is theirs.

use super::Guard;
use crate::error::{Error, GENERAL, Result};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::ThreadId;

/// A name no other process and no other thread uses.
pub(super) fn unique(what: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!("{what}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed))
}

/// The store something is written for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// The project's objects.
    Project,
    /// A journal store: its folder of git objects, or of ordinary files (`plain`; see [`Odb`](crate::git::Odb)).
    Journal { dir: PathBuf, plain: bool },
}

/// The kernel's lock on an open file, without waiting: held until the file is closed, so until the process ends in
/// whatever way. (`File::try_lock` is newer than the Rust this is built with.)
pub(crate) fn try_lock(f: &File) -> bool {
    lock_now(f).unwrap_or(false)
}

/// [`try_lock`]: `Ok(false)` when another has it, an error where files cannot be locked.
#[cfg(unix)]
pub(crate) fn lock_now(f: &File) -> std::io::Result<bool> {
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    const EXCLUSIVE_NOW: i32 = 2 | 4;
    // SAFETY: the descriptor is open as long as `f` is borrowed
    if unsafe { flock(std::os::fd::AsRawFd::as_raw_fd(f), EXCLUSIVE_NOW) } == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    let other = matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted);
    if other { Ok(false) } else { Err(e) }
}

#[cfg(not(unix))]
pub(crate) fn lock_now(_: &File) -> std::io::Result<bool> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// The file in a scratch folder that its owner has locked as long as it lives.
const OWNED: &str = "owned";

/// Git's lock on an index, taken by spruce: other git commands wait or fail. Given back when dropped; the one of a
/// process that was killed is known by [`IndexLock::MARK`] with no lock of the kernel on it.
pub(super) struct IndexLock {
    path: PathBuf,
    _file: File,
}

impl IndexLock {
    const MARK: &[u8] = b"spruce safe mode\n";

    fn path_of(index: &Path) -> PathBuf {
        PathBuf::from(format!("{}.lock", index.display()))
    }

    pub(super) fn take(index: &Path) -> Result<IndexLock> {
        IndexLock::clear_dead(index);
        let path = IndexLock::path_of(index);
        let mut file = File::options().write(true).create_new(true).open(&path).map_err(|e| {
            let why = format!("unable to create the index lock ({}): is another git running here?", e.kind());
            Error::new(GENERAL, "git", why)
        })?;
        // the mark comes last: a file that has it was locked. Without locks (a file system may have none) there is none
        if try_lock(&file) {
            let _ = file.write_all(IndexLock::MARK);
        }
        Ok(IndexLock { path, _file: file })
    }

    /// Remove the lock a killed process of spruce left on `index`; never one of git's, or of someone who lives.
    pub(super) fn clear_dead(index: &Path) {
        let path = IndexLock::path_of(index);
        let Ok(mut file) = File::options().read(true).write(true).open(&path) else { return };
        let mut said = vec![];
        let read = (&mut file).take(IndexLock::MARK.len() as u64 + 1).read_to_end(&mut said);
        if read.is_err() || said != IndexLock::MARK || !try_lock(&file) {
            return;
        }
        // whoever clears it has the lock: the name still stands for this very file, or for a new one by now
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let id = |m: std::io::Result<std::fs::Metadata>| m.ok().map(|m| (m.dev(), m.ino()));
            if id(file.metadata()).is_some_and(|f| id(std::fs::symlink_metadata(&path)) == Some(f)) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A folder git takes for an object store, with the repository's own as its alternate (or one of ordinary files, for a
/// store of these). Removed when dropped; that of a process that was killed, by the next one ([`sweep`]).
#[derive(Debug)]
pub(super) struct Place {
    pub dir: PathBuf,
    /// The store it stands in front of.
    pub objects: PathBuf,
    /// [`OWNED`], locked.
    _owned: Option<File>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Place {
    /// `base`: a scratch folder outside the object store.
    pub(super) fn new(base: &Path, objects: PathBuf) -> Result<Place> {
        let at = Place::alternate(&objects)?;
        Place::named(base, QUARANTINE, objects)?.with_alternate(&at)
    }

    /// [`Place::new`], in the temporary folder of the system when `base` cannot be written: a check that only reads
    /// must work then too.
    pub(super) fn anywhere(base: &Path, objects: PathBuf) -> Result<Place> {
        Place::new(base, objects.clone()).or_else(|e| {
            if e.slug != "io" {
                return Err(e);
            }
            Place::outside(objects).map_err(|_| e)
        })
    }

    /// [`Place::new`] in the temporary folder of the system: nothing in the repository changes, not even for a moment.
    pub(super) fn outside(objects: PathBuf) -> Result<Place> {
        let at = Place::alternate(&objects)?;
        Place::named(&std::env::temp_dir(), "spruce-quarantine", objects)?.with_alternate(&at)
    }

    /// `objects` as a line of an alternates file.
    fn alternate(objects: &Path) -> Result<String> {
        let at = objects.to_string_lossy().into_owned();
        if at.contains('\n') || at.starts_with('#') || at.starts_with('"') {
            let why = "the path of the object store cannot be named in an alternates file";
            return Err(super::cannot("write", "objects", why));
        }
        Ok(at)
    }

    fn with_alternate(self, at: &str) -> Result<Place> {
        let place = self;
        std::fs::create_dir_all(place.dir.join("info"))?;
        std::fs::write(place.dir.join("info/alternates"), format!("{at}\n"))?;
        Ok(place)
    }

    /// One in front of a store of ordinary files.
    fn plain(base: &Path, objects: PathBuf) -> Result<Place> {
        Place::named(base, QUARANTINE, objects)
    }

    fn named(base: &Path, name: &str, objects: PathBuf) -> Result<Place> {
        std::fs::create_dir_all(base)?;
        sweep(base, name);
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        let dir = loop {
            let dir = base.join(unique(name));
            match b.create(&dir) {
                // a process with this id, in another container or before this one
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                made => made?,
            }
            break dir;
        };
        // made before anything else can fail: the folder goes away with it
        let mut place = Place { dir, objects, _owned: None };
        // it gets its name once it is locked: with the name and no lock, the owner is dead
        let new = place.dir.join("new");
        let owned = File::create_new(&new)?;
        if try_lock(&owned) {
            std::fs::rename(&new, place.dir.join(OWNED))?;
        }
        place._owned = Some(owned);
        Ok(place)
    }

    /// Move everything into the store: `order` (files of this folder) first and in this order, so that a tree gets
    /// there after what it holds, then the rest.
    fn release(self, order: &[PathBuf]) -> Result<()> {
        for f in order {
            self.move_in(f)?;
        }
        for d in std::fs::read_dir(&self.dir)? {
            let d = d?;
            let name = PathBuf::from(d.file_name());
            if name.as_os_str() == "info" || !d.file_type()?.is_dir() {
                continue;
            }
            let mut files = vec![];
            for f in std::fs::read_dir(d.path())? {
                let f = f?;
                if f.file_type()?.is_file() {
                    files.push(name.join(f.file_name()));
                }
            }
            // a pack is there once its index is
            files.sort_by_key(|f| (f.extension().is_some_and(|e| e == "idx"), f.clone()));
            files.iter().try_for_each(|f| self.move_in(f))?;
        }
        Ok(())
    }

    /// Move the file `f` of this folder into the store, unless it is there already.
    fn move_in(&self, f: &Path) -> Result<()> {
        let (from, to) = (self.dir.join(f), self.objects.join(f));
        let half = f.file_name().is_some_and(|n| n.to_string_lossy().starts_with("tmp_"));
        if half || to.exists() {
            return Ok(());
        }
        let mut done = std::fs::rename(&from, &to);
        if done.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            // the first one of its folder
            std::fs::create_dir_all(to.parent().unwrap_or(&self.objects))?;
            done = std::fs::rename(&from, &to);
        }
        done.map_err(|e| Error::new(GENERAL, "git", format!("cannot store an object: {}", e.kind())))
    }
}

/// The scratch folders of safe mode in a git directory are named so, with [`unique`].
const QUARANTINE: &str = "quarantine";

/// Remove what a killed process left behind: it may hold what was refused. What nobody can tell of (made by a version
/// before 0.9.1, or where files cannot be locked) goes after a day. `ours`: what the names of these folders begin with.
fn sweep(base: &Path, ours: &str) {
    let old = |p: &Path| {
        let t = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
        t.elapsed().ok().map(|d| d.as_secs() > 24 * 3600)
    };
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let (name, path) = (e.file_name(), e.path());
        let name = name.to_string_lossy();
        if name.starts_with("safe-index-") && old(&path) == Some(true) {
            let _ = std::fs::remove_file(&path);
        }
        if name.strip_prefix(ours).is_some_and(|n| n.starts_with('-')) {
            let dead = match File::options().write(true).open(path.join(OWNED)) {
                Ok(owned) => try_lock(&owned),
                Err(e) => e.kind() == std::io::ErrorKind::NotFound && old(&path) == Some(true),
            };
            if dead {
                let _ = std::fs::remove_dir_all(&path);
            }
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

/// Objects for one store, and the files that name them.
#[derive(Debug)]
struct Kept {
    target: Target,
    place: Option<Place>,
    /// What was written there, the parts before the whole (what git wrote is not in it).
    order: Vec<PathBuf>,
    files: Files,
}

impl Kept {
    fn new(target: &Target) -> Kept {
        Kept { target: target.clone(), place: None, order: vec![], files: Files::default() }
    }

    /// The objects into the store, then the files to their places. A file that cannot go there only costs the next
    /// snapshot its speed.
    fn release(mut self) -> Result<()> {
        if let Some(place) = self.place.take() {
            place.release(&self.order)?;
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
    /// At most one for each store.
    kept: Vec<Kept>,
}

impl Held {
    fn of(&self, target: &Target) -> Option<&Kept> {
        self.kept.iter().find(|k| k.target == *target)
    }

    fn of_mut(&mut self, target: &Target) -> &mut Kept {
        let i = self.kept.iter().position(|k| k.target == *target).unwrap_or_else(|| {
            self.kept.push(Kept::new(target));
            self.kept.len() - 1
        });
        &mut self.kept[i]
    }

    fn take(&mut self, target: &Target) -> Option<Kept> {
        let i = self.kept.iter().position(|k| k.target == *target)?;
        Some(self.kept.swap_remove(i))
    }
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
                None => all.push(Held { thread: me, depth: 1, kept: vec![] }),
            }
        }
        Hold(guard.cloned())
    }

    /// The operation succeeded.
    pub(crate) fn keep(mut self) -> Result<()> {
        let Some(g) = self.0.take() else { return Ok(()) };
        g.end_hold().into_iter().try_for_each(Kept::release)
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
    /// What is left to let in when the outermost operation of this thread ends.
    fn end_hold(&self) -> Vec<Kept> {
        let me = std::thread::current().id();
        let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let Some(i) = all.iter().position(|h| h.thread == me) else { return vec![] };
        all[i].depth -= 1;
        if all[i].depth > 0 { vec![] } else { all.swap_remove(i).kept }
    }

    /// `f` on what this thread holds back; `None`: no operation of it is in progress.
    fn with_held<T>(&self, f: impl FnOnce(&mut Held) -> T) -> Option<T> {
        let me = std::thread::current().id();
        let mut all = self.held.lock().unwrap_or_else(|e| e.into_inner());
        all.iter_mut().find(|h| h.thread == me).map(f)
    }

    /// The folder this thread's objects for `target` are held in, when there are any.
    pub(crate) fn held_dir(&self, target: &Target) -> Option<PathBuf> {
        self.with_held(|h| h.of(target)?.place.as_ref().map(|p| p.dir.clone())).flatten()
    }

    /// The folder this thread's next object for `target` goes to; `None`: no operation holds them back, write to the
    /// store. `objects`: where the project's store is, when it is not in the git directory.
    pub(crate) fn hold_dir(&self, target: &Target, objects: Option<PathBuf>) -> Result<Option<PathBuf>> {
        let base = self.common_dir.join("spruce");
        let dir = self.with_held(|h| -> Result<PathBuf> {
            let kept = h.of_mut(target);
            if kept.place.is_none() {
                kept.place = Some(match target {
                    Target::Project => Place::new(&base, objects.unwrap_or_else(|| self.common_dir.join("objects")))?,
                    Target::Journal { dir, plain: false } => Place::new(&base, dir.clone())?,
                    Target::Journal { dir, plain: true } => Place::plain(&base, dir.clone())?,
                });
            }
            Ok(kept.place.as_ref().map(|p| p.dir.clone()).unwrap_or_default())
        });
        dir.transpose()
    }

    /// `file` (inside the folder of [`Guard::hold_dir`]) was written: it goes into the store after those before it.
    pub(crate) fn held_file(&self, target: &Target, file: PathBuf) {
        self.with_held(|h| h.of_mut(target).order.push(file));
    }

    /// A ref (or a step) is about to name what is held for `target`: into the store with it.
    pub(crate) fn release_held(&self, target: &Target) -> Result<()> {
        // (the lock is not held while files move)
        let kept = self.with_held(|h| h.take(target)).flatten();
        kept.map_or(Ok(()), Kept::release)
    }

    /// What is held for `target` is not wanted any more.
    pub(crate) fn drop_held(&self, target: &Target) {
        let kept = self.with_held(|h| h.take(target)).flatten();
        drop(kept);
    }

    /// Put `tmp` in the place of `to` once the objects it names are in the store of `target`: now, when none are held
    /// back.
    pub(crate) fn with_objects(&self, target: &Target, tmp: PathBuf, to: PathBuf) -> Result<()> {
        let mut file = Files(vec![(tmp, to)]);
        if self.with_held(|h| h.of_mut(target).files.0.append(&mut file.0)).is_some() {
            return Ok(());
        }
        Kept { files: file, ..Kept::new(target) }.release()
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
        "" | "add" | "check-ref-format" | "clone" | "config" | "count-objects" | "fetch" | "fsmonitor--daemon"
        | "init" | "ls-remote" | "merge-file" | "remote" | "stripspace" | "var" | "version" => Needs::Nothing,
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

//! What `git add` and `git commit` store, checked before it is stored: git itself stages the selection, into a private
//! copy of the index and with its objects in [`quarantine`](super::quarantine). The entries of that index are looked at
//! by the ids they have, and those same objects are then written: a file changed meanwhile changes nothing.
//!
//! The programs of `filter=...` (such as git-lfs) are never run: they may keep what they are given anywhere. A file
//! that has one is refused, but for a pointer of git-lfs in the place of its file, which is stored as it is, and for one
//! that nobody changed, which stays as the index has it.
//!
//! What can be told before git reads a file is told by [`ahead`](super::ahead): its size, its filter, and what git needs
//! of the store, which it does not see.

use super::ahead::{self, Ahead, Ask, Index};
use super::hold::{IndexLock, unique};
use super::quarantine::Quarantine;
use super::{Batch, cannot, history};
use crate::error::{Error, ErrorKind, GENERAL, Result, USAGE};
use crate::git::Git;
use crate::journal_store::GITLINK;
use crate::repo::Repo;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// (mode, object id)
pub(super) type Entry = (String, String);

/// The files of an index, by path (none of the unmerged ones).
type Entries = BTreeMap<Vec<u8>, Entry>;

pub(super) fn records(out: &[u8]) -> impl Iterator<Item = &[u8]> {
    out.split(|&b| b == 0).filter(|r| !r.is_empty())
}

/// The path as the file system takes it.
pub(super) fn os(path: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(path).into_owned())
    }
}

/// What git staged.
pub(crate) struct Staged {
    entries: Entries,
    /// Options for git that keep it from running the programs of filters: also a command that only writes an index may
    /// compare files with it.
    off: Vec<String>,
    /// The index has files with a filter that git would take for changed ([`Index::only`]).
    keeps: bool,
}

/// A copy of the index for one operation, in the folder of its quarantine.
pub(crate) struct Private<'a> {
    q: &'a Quarantine,
    /// The git of `q` with this index.
    pub git: Git,
    copy: PathBuf,
    _lock: Option<IndexLock>,
}

impl<'a> Private<'a> {
    /// `lock`: hold git's own lock on the index, for [`Private::install`]: no other git command changes it meanwhile.
    pub(crate) fn new(q: &'a Quarantine, lock: bool) -> Result<Private<'a>> {
        let lock = if lock { Some(IndexLock::take(&q.index)?) } else { None };
        let copy = q.folder().join(unique("index"));
        if let Ok(m) = std::fs::metadata(&q.index) {
            std::fs::copy(&q.index, &copy)?;
            ahead::set_time(&copy, m.modified()?)?;
        }
        Ok(Private { q, git: q.git().with_env("GIT_INDEX_FILE", &copy.to_string_lossy()), copy, _lock: lock })
    }

    /// [`collect`] into it. `merged`: see [`Commit::merged`].
    pub(crate) fn collect(&self, dir: &Path, specs: &[String], merged: bool, batch: &mut Batch<'_>) -> Result<Staged> {
        let staged = add(self.q, &self.git, dir, specs, merged, batch)?;
        staged.checked(self.q, &self.git, batch)
    }

    /// Put it in the place of the index; its objects are in the store.
    pub(crate) fn install(self) -> Result<()> {
        Ok(std::fs::rename(&self.copy, &self.q.index)?)
    }
}

/// [`add`], with everything the index then holds given to `batch`: the new files, those staged before (by anyone) and
/// those that stay as they are.
pub(crate) fn collect(
    q: &Quarantine,
    git: &Git,
    dir: &Path,
    specs: &[String],
    batch: &mut Batch<'_>,
) -> Result<Staged> {
    add(q, git, dir, specs, false, batch)?.checked(q, git, batch)
}

/// `git add -A --sparse [-- specs]` in `dir`; `git` is that of `q` with a private index, at the root of the worktree:
/// in a folder git lists only what is there, by other names. What the index then holds is still to be checked; what
/// could not be staged, or is refused before git reads it ([`ahead`]), is in `batch`.
fn add(q: &Quarantine, git: &Git, dir: &Path, specs: &[String], merged: bool, batch: &mut Batch<'_>) -> Result<Staged> {
    let drivers = drivers(git)?;
    let off = off(&drivers);
    if crate::sparse::is_sparse(git, &q.git_dir) {
        // git needs the store to find the files behind the folders of a sparse index, and drops those it cannot find
        let whole = ["-c", "index.sparse=false", "update-index", "--force-write-index"];
        git.run(&off.iter().map(String::as_str).chain(whole).collect::<Vec<_>>())?;
    }
    let index = Index::read(q, git)?;
    let ask = Ask { q, git, dir, specs, drivers: &drivers, off: &off, index: &index, merged };
    let mut late = BTreeSet::new();
    for _ in 0..10 {
        let ahead = ahead::look(&ask, &late, batch)?;
        if !ahead.too_many() {
            ahead.mark(&ask, true)?;
            run(&ask, &ahead, batch)?;
            ahead.settle(&ask)?;
            ahead.mark(&ask, false)?;
            ahead.still(git, batch);
        }
        let entries = listed(q, git)?;
        let new = || entries.iter().filter(|(p, e)| !index.files.get(*p).is_some_and(|was| was.contains(e)));
        // a tracked file that git took for changed and `ls-files` did not: changed in between, or as new as the index
        // and not the same without what the store says of its line ends. Once more, with that
        let n = late.len();
        late.extend(
            new().map(|(p, _)| p).filter(|p| !ahead.seen.contains(*p) && index.files.contains_key(*p)).cloned(),
        );
        if late.len() > n {
            index.restore()?;
            continue;
        }
        if !drivers.is_empty() {
            filtered(git, &drivers, new().collect(), batch)?;
        }
        return Ok(Staged { entries, off, keeps: ahead.keeps() });
    }
    Err(cannot("operation", "worktree", "its files change all the time"))
}

/// `git add` for [`add`], with the store hidden.
fn run(ask: &Ask<'_>, ahead: &Ahead, batch: &mut Batch<'_>) -> Result<()> {
    let run = |args: &[&str]| -> Result<Vec<u8>> {
        // nothing of quarantine is kept: no time for compression, and no packs
        let how =
            ["core.compression=0", "core.looseCompression=0", "core.bigFileThreshold=1024g", "index.sparse=false"];
        let how = how.into_iter().flat_map(|v| ["-c", v]).chain(ask.off.iter().map(String::as_str));
        let mut a: Vec<&str> = how.chain(args.iter().copied()).collect();
        if !ask.specs.is_empty() || !ahead.without.is_empty() {
            a.push("--");
            a.extend(ask.specs.iter().chain(&ahead.without).map(String::as_str));
        }
        ask.q.alone(&ask.git.at(ask.dir), |git| git.run_bytes(&a, None))
    };
    let Err(e) = run(&["add", "-A", "--sparse", "--ignore-errors"]) else { return Ok(()) };
    // 1: it went on past what it could not take, which is still to be added
    let left = match e.kind {
        ErrorKind::Git { status: 1, .. } => run(&["ls-files", "-o", "-m", "--exclude-standard", "--full-name", "-z"])?,
        _ => vec![],
    };
    // what is wrong with the paths: none match, ignored (or nothing is left of them without what is refused)
    if left.is_empty() && ahead.without.is_empty() {
        return Err(e);
    }
    for path in records(&left) {
        batch.failed(path.strip_suffix(b"/").unwrap_or(path), "git could not read or stage it");
    }
    Ok(())
}

/// Options for git that turn the programs of `drivers` off.
fn off(drivers: &BTreeSet<String>) -> Vec<String> {
    let none = |d| ["clean=", "process=", "required=false"].map(|v| format!("filter.{d}.{v}"));
    drivers.iter().flat_map(none).flat_map(|v| ["-c".to_string(), v]).collect()
}

/// [`off`] for the filters of `git`.
pub(super) fn no_filters(git: &Git) -> Result<Vec<String>> {
    Ok(off(&drivers(git)?))
}

/// The names of the filters that have a program to run when a file is staged.
fn drivers(git: &Git) -> Result<BTreeSet<String>> {
    let list = git.output(&["config", "-z", "--name-only", "--get-regexp", r"^filter\..*\.(clean|process)$"], None)?;
    let name = |key: &[u8]| {
        let key = std::str::from_utf8(key).ok()?.strip_prefix("filter.")?;
        // `-c` takes the first `=` for the end of the name
        key.rsplit_once('.').map(|(name, _)| name.to_string()).filter(|n| !n.contains('='))
    };
    let odd = || cannot("operation", "filter", "a filter of the git config has a name that cannot be turned off");
    match list.status.code() {
        Some(0 | 1) => records(&list.stdout).map(|k| name(k).ok_or_else(odd)).collect(), // 1: there are none
        _ => Err(cannot("operation", "filter", "the git config cannot be read")),
    }
}

/// Those of `new` (staged with no program run) that one of `drivers` is for: refused, but for git-lfs pointers.
fn filtered(git: &Git, drivers: &BTreeSet<String>, new: Vec<(&Vec<u8>, &Entry)>, batch: &mut Batch<'_>) -> Result<()> {
    let files: Vec<_> = new.into_iter().filter(|(_, (mode, _))| mode.starts_with("100")).collect();
    let paths: Vec<&[u8]> = files.iter().map(|(p, _)| p.as_slice()).collect();
    let names = ahead::attributes(git, &["filter"], &paths)?;
    let of = |name: &[u8]| drivers.iter().any(|d| d.as_bytes() == name);
    let files: Vec<_> = files.into_iter().zip(names).filter(|(_, name)| of(&name[0])).collect();
    let lfs = files.iter().filter(|(_, n)| n[0] == b"lfs").map(|((_, (_, id)), _)| id.clone());
    let pointers = ahead::pointers(git, &lfs.collect::<Vec<_>>())?;
    for ((path, (_, id)), name) in files {
        if name[0] != b"lfs" || !pointers.contains_key(id) {
            batch.failed(path, ahead::FILTERED);
        }
    }
    Ok(())
}

/// What git-lfs stores in the place of a file, and leaves alone when it finds it there.
pub(super) fn is_pointer(b: &[u8]) -> bool {
    let of = |l: &str, key: &str, ok: fn(&u8) -> bool| {
        l.strip_prefix(key).is_some_and(|v| !v.is_empty() && v.bytes().all(|b| ok(&b)))
    };
    let lines: Vec<&str> = std::str::from_utf8(b).unwrap_or("-").split('\n').collect();
    match lines[..] {
        ["version https://git-lfs.github.com/spec/v1", oid, size, ""] => {
            of(oid, "oid sha256:", u8::is_ascii_hexdigit) && of(size, "size ", u8::is_ascii_digit)
        }
        _ => b.is_empty(),
    }
}

impl Staged {
    /// Everything the index holds is given to `batch`.
    fn checked(self, q: &Quarantine, git: &Git, batch: &mut Batch<'_>) -> Result<Staged> {
        check(&q.reading(git), self.entries.iter().collect(), batch)?;
        Ok(self)
    }

    /// The index of `git` as a tree, in the store of `q`; it must hold these entries, which were checked. `aside`: git
    /// may not see all their contents (they were checked where they are).
    pub(crate) fn write_tree(&self, q: &Quarantine, git: &Git, aside: bool, what: &str) -> Result<String> {
        if listed(q, git)? != self.entries {
            return Err(cannot(what, "index", "it is not what was checked"));
        }
        // the index may know a tree that is only in quarantine, from the merge made there: git names it, and does not
        // write it anywhere else. So it is made there, and what is new goes into the store
        let git = q.within(git);
        let mut args: Vec<&str> = self.off.iter().map(String::as_str).chain(["write-tree"]).collect();
        let git = if aside {
            args.push("--missing-ok");
            git.with_env("GIT_NO_LAZY_FETCH", "1")
        } else {
            git
        };
        let tree = if self.keeps {
            String::from_utf8_lossy(&Index::read(q, &git)?.only(q, &git, &args, None)?).trim().to_string()
        } else {
            git.run(&args)?
        };
        q.import_tree(&tree)?;
        Ok(tree)
    }

    /// Their objects into the store.
    pub(crate) fn import(&self, q: &Quarantine) -> Result<()> {
        q.import(self.entries.values().map(|(_, id)| id.clone()))
    }
}

fn listed(q: &Quarantine, git: &Git) -> Result<Entries> {
    Ok(merged(ahead::entries(q, git)?))
}

fn merged(all: Vec<(Vec<u8>, Entry, bool)>) -> Entries {
    all.into_iter().filter(|(.., merged)| *merged).map(|(p, e, _)| (p, e)).collect()
}

/// Every entry of the index, all three sides of an unmerged file too (`false`).
pub(super) fn listed_all(git: &Git) -> Result<Vec<(Vec<u8>, Entry, bool)>> {
    let out = git.run_bytes(&["ls-files", "-s", "-z"], None)?;
    let entry = |r: &[u8]| {
        let tab = r.iter().position(|&b| b == b'\t')?;
        let head = String::from_utf8_lossy(&r[..tab]).into_owned();
        let mut f = head.split(' ').map(String::from);
        Some((r[tab + 1..].to_vec(), (f.next()?, f.next()?), f.next()? == "0"))
    };
    let odd = || Error::new(GENERAL, "git", "git ls-files answered something else");
    records(&out).map(|r| entry(r).ok_or_else(odd)).collect()
}

/// Everything the index holds now.
pub(super) fn check_index(git: &Git, batch: &mut Batch<'_>) -> Result<()> {
    check(git, listed_all(git)?.iter().map(|(p, e, _)| (p, e)).collect(), batch)
}

fn check(git: &Git, entries: Vec<(&Vec<u8>, &Entry)>, batch: &mut Batch<'_>) -> Result<()> {
    let mut found = vec![];
    for (path, (mode, id)) in entries {
        if mode == GITLINK {
            batch.file_name(path, None);
        } else {
            found.push(history::Placed { path: path.clone(), id: id.clone(), rev: None });
        }
    }
    history::files(&history::plain(git), found, batch)
}

/// A commit made of the worktree, as `git add` and `git commit` make it.
pub(crate) struct Commit<'a> {
    /// Files or folders, relative to the caller's directory; empty: everything.
    pub specs: &'a [String],
    /// `None`: the message git prepared for the merge in progress.
    pub message: Option<&'a str>,
    /// Do not run the `pre-commit` and `commit-msg` hooks.
    pub no_verify: bool,
    /// The merge in progress was computed here: its objects are written with the commit.
    pub from: Option<&'a Quarantine>,
    /// The index was just made here by git (a merge, a revert): files with a filter are as git wrote them.
    pub merged: bool,
    pub what: &'a str,
}

/// Check, then commit. `Ok(None)`: nothing to commit. `pre` sees the changed paths before anything is written.
pub(crate) fn commit(repo: &Repo, c: Commit<'_>, pre: impl FnOnce(&[String]) -> Result<()>) -> Result<Option<String>> {
    repo.holding(|| commit_held(repo, c, pre))
}

fn commit_held(repo: &Repo, c: Commit<'_>, pre: impl FnOnce(&[String]) -> Result<()>) -> Result<Option<String>> {
    let guard = repo.guard.as_deref().ok_or_else(|| Error::new(USAGE, "safe_off", "safe mode is off"))?;
    let own = if c.from.is_none() { Some(Quarantine::new(&repo.git)?) } else { None };
    let q = c.from.or(own.as_ref()).expect("one of them");
    let index = Private::new(q, true)?;
    let mut batch = guard.batch();
    let dir = if c.specs.is_empty() { &repo.root } else { &repo.cwd };
    let real = repo.git.vetted();
    // (nothing the one needs of the other: at the same time)
    let (staged, before) = std::thread::scope(|t| {
        let before = t.spawn(|| -> Result<_> {
            let head = real.run(&["rev-parse", "--verify", "-q", "HEAD^{commit}"]).ok();
            let files = in_commit(&real, head.as_deref())?;
            Ok((head, files, Hooks::dir(&real)))
        });
        let staged = index.collect(dir, c.specs, c.merged, &mut batch);
        (staged, before.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
    });
    let (mut staged, (head, before, hooks)) = (staged?, before?);
    let merge_heads = std::fs::read_to_string(repo.git_dir.join("MERGE_HEAD")).unwrap_or_default();
    let merge_heads: Vec<String> =
        merge_heads.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    let text = match c.message {
        Some(m) => m.to_string(),
        None => std::fs::read_to_string(repo.git_dir.join("MERGE_MSG")).unwrap_or_default(),
    };
    let mut message = clean_message(&text);
    batch.text("commit-message", &message);
    let changed = changed(&staged.entries, &before);
    batch.done(c.what)?;
    if changed.is_empty() && merge_heads.is_empty() {
        // like `git add`: the index may still learn that a touched file is the same
        return Ok(None);
    }
    pre(&changed)?;

    // from here on everything written is what was checked
    staged.import(q)?;
    let hooks = Hooks { git: real.with_env("GIT_INDEX_FILE", &index.copy.to_string_lossy()), dir: hooks };
    let first = if merge_heads.is_empty() { "pre-commit" } else { "pre-merge-commit" };
    if !c.no_verify && hooks.has(&[first]) {
        hooks.run(first, &[])?;
        let now = listed(q, &hooks.git)?;
        if now != staged.entries {
            // the hook changed the index: what it put there is looked at as well
            let mut batch = guard.batch();
            check(&hooks.git, now.iter().collect(), &mut batch)?;
            batch.done(c.what)?;
            staged.entries = now;
        }
    }
    let note = repo.git_dir.join("COMMIT_EDITMSG");
    if hooks.has(&["prepare-commit-msg", "commit-msg"]) {
        std::fs::write(&note, &message)?;
        let file = note.to_string_lossy().into_owned();
        let kind = if merge_heads.is_empty() { "message" } else { "merge" };
        hooks.run("prepare-commit-msg", &[&file, kind])?;
        if !c.no_verify {
            hooks.run("commit-msg", &[&file])?;
        }
        message = clean_message(&std::fs::read_to_string(&note)?);
    }
    let tree = staged.write_tree(q, &hooks.git, false, c.what)?;
    let mut parents: Vec<String> = head.iter().cloned().collect();
    parents.extend(merge_heads.iter().cloned());
    let sign = real.config_get("commit.gpgsign").is_some_and(|v| crate::fsmonitor::truthy(&v));
    let new = repo.git.commit_tree_signed(&tree, &parents, &message, sign)?;
    let how = match (head.is_some(), merge_heads.is_empty()) {
        (false, _) => "commit (initial)",
        (true, true) => "commit",
        (true, false) => "commit (merge)",
    };
    let log = format!("{how}: {}", crate::util::first_line(&message));
    let old = head.clone().unwrap_or_else(|| "0".repeat(new.len()));
    real.run(&["update-ref", "-m", &log, "HEAD", &new, &old])?;
    index.install()?;
    for f in ["MERGE_HEAD", "MERGE_MODE", "MERGE_MSG", "AUTO_MERGE", "SQUASH_MSG", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        let _ = std::fs::remove_file(repo.git_dir.join(f));
    }
    let _ = hooks.run("post-commit", &[]);
    Ok(Some(new))
}

/// The files of the commit `head`.
pub(super) fn in_commit(git: &Git, head: Option<&str>) -> Result<Entries> {
    let Some(h) = head else { return Ok(Entries::new()) };
    let out = git.run_bytes(&["ls-tree", "-r", "-z", "--full-tree", h], None)?;
    let entry = |r: &[u8]| {
        let tab = r.iter().position(|&b| b == b'\t')?;
        let head = String::from_utf8_lossy(&r[..tab]).into_owned();
        let mut f = head.split(' ').map(String::from);
        Some((r[tab + 1..].to_vec(), (f.next()?, f.nth(1)?)))
    };
    Ok(records(&out).filter_map(entry).collect())
}

/// Paths that differ.
fn changed(a: &Entries, b: &Entries) -> Vec<String> {
    let paths: BTreeSet<&Vec<u8>> = a.keys().chain(b.keys()).collect();
    let differ = paths.into_iter().filter(|p| a.get(*p) != b.get(*p));
    differ.map(|p| String::from_utf8_lossy(p).into_owned()).collect()
}

/// `git commit`'s cleanup of a message that is not edited: no spaces at line ends, no empty lines around and only one
/// between paragraphs.
fn clean_message(s: &str) -> String {
    let mut out = String::new();
    let mut blank = false;
    for l in s.lines().map(str::trim_end) {
        if l.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if std::mem::take(&mut blank) {
            out.push('\n');
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

struct Hooks {
    git: Git,
    dir: PathBuf,
}

impl Hooks {
    /// The folder of the hooks of `git`.
    fn dir(git: &Git) -> PathBuf {
        git.run(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"]).unwrap_or_default().into()
    }

    fn has(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.dir.join(n).exists())
    }

    /// Run a hook of the repository as `git commit` does. What a hook writes by itself is outside safe mode.
    fn run(&self, name: &str, args: &[&str]) -> Result<()> {
        if !self.has(&[name]) {
            return Ok(());
        }
        let mut a = vec!["hook", "run", "--ignore-missing", name];
        if !args.is_empty() {
            a.push("--");
            a.extend(args);
        }
        let out = self.git.with_env("GIT_EDITOR", ":").output(&a, None)?;
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let said = if said.is_empty() { format!("the {name} hook refused") } else { super::scrub(&said) };
        Err(Error::new(GENERAL, "commit_failed", said).next("spruce commit --no-verify"))
    }
}

/// Safe mode: what is changed here since the last commit, staged or not, may be committed. Asked before an operation
/// takes it along to a branch it makes, to commit it there.
pub(crate) fn check_changes(repo: &Repo, what: &str) -> Result<()> {
    let Some(mut batch) = repo.batch() else { return Ok(()) };
    let q = Quarantine::new(&repo.git)?;
    let index = Private::new(&q, false)?;
    let staged = listed(&q, &index.git)?;
    let now = add(&q, &index.git, &repo.root, &[], false, &mut batch)?.entries;
    let old = in_commit(&index.git, repo.head().as_deref())?;
    check(
        &q.reading(&index.git),
        staged.iter().chain(&now).filter(|(p, e)| old.get(*p) != Some(*e)).collect(),
        &mut batch,
    )?;
    batch.done(what)
}

/// `git add` of `path`, as the caller's directory names it, once everything in the index is checked.
pub(crate) fn resolve(repo: &Repo, path: String) -> Result<()> {
    let Some(mut batch) = repo.batch() else { return Ok(()) };
    let q = Quarantine::new(&repo.git)?;
    let index = Private::new(&q, true)?;
    let staged = index.collect(&repo.cwd, &[path], false, &mut batch)?;
    batch.done("resolution")?;
    repo.holding(|| staged.import(&q))?;
    index.install()
}

/// The tree of the index `git` sees, once everything in it is checked.
pub(crate) fn index_tree(git: &Git, what: &str) -> Result<String> {
    if let Some(guard) = git.guard() {
        let mut batch = guard.batch();
        check(git, merged(listed_all(git)?).iter().collect(), &mut batch)?;
        batch.done(what)?;
    }
    git.vetted().run(&["write-tree"])
}

/// `git revert --no-commit` of `rev`: what it merges is made in quarantine, and reaches the store checked. An error
/// of git's (a conflict) comes back as it is, with the index and the files as git left them.
pub(crate) fn revert(repo: &Repo, rev: &str) -> Result<()> {
    let args = ["revert", "--no-commit", rev];
    let Some(guard) = &repo.guard else { return repo.git.run(&args).map(|_| ()) };
    let q = Quarantine::new(&repo.git)?;
    let done = q.git().run(&args);
    let index = listed_all(q.git())?;
    let mut batch = guard.batch();
    check(q.git(), index.iter().map(|(p, e, _)| (p, e)).collect(), &mut batch)?;
    if let Err(e) = batch.done("revert") {
        // the index must not name objects that are not here
        let _ = repo.git.run(&["reset", "-q"]);
        return Err(e);
    }
    q.import(index.into_iter().map(|(_, (_, id), _)| id))?;
    done.map(|_| ())
}

/// `git merge` of `r` into the branch checked out, with everything it makes checked before it is written: the merge
/// runs in quarantine without committing, then the result (with conflict markers where it conflicts) is committed.
/// `conflicts` reads the conflicted paths while the index still has them.
pub(crate) fn merge<T>(
    repo: &Repo,
    r: &str,
    msg: &str,
    env: Option<(&str, &str)>,
    keep_conflicts: bool,
    conflicts: impl FnOnce(&Git, &[String]) -> Result<T>,
) -> Result<(Vec<String>, Option<T>)> {
    let head = repo.head().unwrap_or_default();
    if repo.git.is_ancestor(&head, r) {
        // nothing is made: the branch moves to commits that are here already
        repo.git.vetted().run(&["merge", "-q", "--ff-only", r])?;
        return Ok((vec![], None));
    }
    let q = Quarantine::new(&repo.git)?;
    let mut git = q.git().clone();
    if let Some((k, v)) = env {
        git = git.with_env(k, v);
    }
    let out = git.output(&["merge", "-q", "--no-commit", "--no-ff", "--no-edit", "-m", msg, r], None)?;
    let abort = || {
        let _ = q.git().output(&["merge", "--abort"], None);
        let _ = std::fs::remove_file(repo.git_dir.join("AUTO_MERGE"));
    };
    let result = (|| {
        let list = q.git().run_bytes(&["diff", "--name-only", "--diff-filter=U", "-z"], None)?;
        let paths: Vec<String> = records(&list).map(|p| String::from_utf8_lossy(p).into_owned()).collect();
        if !out.status.success() && (paths.is_empty() || !keep_conflicts) {
            let said = super::scrub(String::from_utf8_lossy(&out.stderr).trim());
            return Err(Error::new(GENERAL, "merge_failed", said));
        }
        let seen = if paths.is_empty() { None } else { Some(conflicts(q.git(), &paths)?) };
        let message = if paths.is_empty() { Some(msg) } else { None };
        let c = Commit { specs: &[], message, no_verify: true, from: Some(&q), merged: true, what: "merge" };
        commit(repo, c, |_| Ok(()))?;
        Ok((paths, seen))
    })();
    if result.is_err() {
        abort();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::{Guard, Policy};
    use super::*;
    use crate::config::Config;

    #[test]
    fn what_is_written_is_what_was_checked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let git = Git::new(&root).with_env("GIT_CONFIG_GLOBAL", "/dev/null").with_env("GIT_CONFIG_NOSYSTEM", "1");
        git.run(&["init", "-q"]).unwrap();
        let file = root.join("a.txt");
        std::fs::write(&file, "checked\n").unwrap();
        let config = Config::load_with(&root, &root.join(".git"), true).unwrap();
        let guard = Guard::new(Policy::from_config(&config).unwrap(), &root.join(".git"), false);
        let q = Quarantine::new(&git).unwrap();
        let index = Private::new(&q, false).unwrap();
        let mut batch = guard.batch();
        let staged = index.collect(&root, &[], false, &mut batch).unwrap();
        batch.done("test").unwrap();
        let g = git.with_env("GIT_INDEX_FILE", &index.copy.to_string_lossy());
        // now another content, then no file at all
        for next in [Some("later\n"), None] {
            match next {
                Some(text) => std::fs::write(&file, text).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            staged.import(&q).unwrap();
            let tree = staged.write_tree(&q, &g, false, "test").unwrap();
            assert_eq!(git.run(&["show", &format!("{tree}:a.txt")]).unwrap(), "checked");
        }
        let all = git.run(&["cat-file", "--batch-all-objects", "--batch-check=%(objecttype)"]).unwrap();
        let mut all: Vec<&str> = all.lines().collect();
        all.sort();
        assert_eq!(all, ["blob", "tree"], "nothing else was stored");
        // an index someone else changed since is not written as a tree
        g.run(&["update-index", "--force-remove", "a.txt"]).unwrap();
        assert!(staged.write_tree(&q, &g, false, "test").is_err());
    }
}

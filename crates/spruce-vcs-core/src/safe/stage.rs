//! What `git add` and `git commit` would store, found out without storing it: the files a selection takes from the
//! worktree in the exact bytes git keeps, and the index they go into. Everything is checked together, then the
//! checked bytes themselves are written: a file changed after the check changes nothing.
//!
//! Git tells the id a file gets (`git hash-object`, which writes nothing here); the bytes are ours, and used only
//! when they have that id: as they are, or with the conversions of line ends, `$Id$` and encodings undone. Output of
//! other filters (`filter=...`, such as git-lfs) cannot be known before it is written, so it is refused.

use super::quarantine::{Quarantine, objects_dir, scratch_dir, store, unique};
use super::{Batch, cannot, history};
use crate::error::{Error, GENERAL, Result, USAGE};
use crate::git::Git;
use crate::journal_store::GITLINK;
use crate::repo::Repo;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const LINK: &str = "120000";

/// (mode, object id)
type Entry = (String, String);

pub(crate) struct Stage {
    git: Git,
    root: PathBuf,
    /// The index as it will be.
    entries: BTreeMap<Vec<u8>, Entry>,
    /// What changes in it; `None`: removed.
    updates: Vec<(Vec<u8>, Option<Entry>)>,
    /// New blobs, checked.
    blobs: BTreeMap<String, Vec<u8>>,
}

fn records(out: &[u8]) -> impl Iterator<Item = &[u8]> {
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

fn os_bytes(p: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str()).to_vec()
    }
    #[cfg(not(unix))]
    {
        p.to_string_lossy().replace('\\', "/").into_bytes()
    }
}

impl Stage {
    /// What `git add -A --sparse [-- specs]` run by `select` (in the caller's directory) would stage over the index
    /// `git` sees, with everything of the result given to `batch`: the new files, those staged before and those that
    /// stay as they are.
    pub(crate) fn collect(
        git: &Git,
        root: &Path,
        select: &Git,
        specs: &[String],
        batch: &mut Batch<'_>,
    ) -> Result<Stage> {
        let stage = Stage::take(git, root, select, specs, batch)?;
        // everything else the index holds: staged before (by anyone), or the same as in the last commit
        let new: BTreeSet<&Vec<u8>> = stage.updates.iter().map(|(p, _)| p).collect();
        let rest: Vec<(&Vec<u8>, &Entry)> = stage.entries.iter().filter(|(p, _)| !new.contains(p)).collect();
        check(&stage.git, rest, batch)?;
        Ok(stage)
    }

    /// [`Stage::collect`] with only what comes from the worktree given to `batch`.
    fn take(git: &Git, root: &Path, select: &Git, specs: &[String], batch: &mut Batch<'_>) -> Result<Stage> {
        let git = git.vetted();
        let mut entries: BTreeMap<Vec<u8>, Entry> = BTreeMap::new();
        for r in records(&git.run_bytes(&["ls-files", "-s", "-z"], None)?) {
            let tab = r.iter().position(|&b| b == b'\t').unwrap_or(r.len());
            let head = String::from_utf8_lossy(&r[..tab]).into_owned();
            let (path, f) = (r.get(tab + 1..).unwrap_or_default().to_vec(), head.split(' ').collect::<Vec<_>>());
            match f[..] {
                [mode, id, "0"] => {
                    entries.insert(path, (mode.into(), id.into()));
                }
                [_, _, _] => {} // unmerged: git makes no tree of an index that still has one
                _ => return Err(Error::new(GENERAL, "git", "git ls-files answered something else")),
            }
        }
        let with = |args: &[&str]| -> Vec<String> {
            let mut a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            if !specs.is_empty() {
                a.push("--".into());
                a.extend(specs.iter().cloned());
            }
            a
        };
        let ask = |args: &[&str]| -> Result<Vec<u8>> {
            let a = with(args);
            select.run_bytes(&a.iter().map(String::as_str).collect::<Vec<_>>(), None)
        };
        // changed files of the index: path -> mode they have now
        let mut taken: BTreeMap<Vec<u8>, String> = BTreeMap::new();
        let changed = ask(&[
            "diff-files",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--no-relative",
            "--ignore-submodules=dirty",
        ])?;
        let mut parts = records(&changed);
        while let (Some(head), Some(path)) = (parts.next(), parts.next()) {
            let head = String::from_utf8_lossy(head).into_owned();
            taken.insert(path.to_vec(), head.split(' ').nth(1).unwrap_or_default().to_string());
        }
        for path in records(&ask(&["ls-files", "-o", "--exclude-standard", "--full-name", "-z"])?) {
            let path = path.strip_suffix(b"/").map_or(path, |p| p);
            taken.entry(path.to_vec()).or_default();
        }
        let bit = git
            .config_get("core.filemode")
            .is_none_or(|v| !matches!(v.to_ascii_lowercase().as_str(), "false" | "no" | "off" | "0"));
        let mut stage = Stage { git, root: root.to_path_buf(), entries, updates: vec![], blobs: BTreeMap::new() };
        let mut read: Vec<(Vec<u8>, String, Vec<u8>)> = vec![];
        for (path, mode) in taken {
            match stage.read(&path, &mode, bit, batch) {
                Ok(Taken::File(mode, bytes)) => read.push((path, mode, bytes)),
                Ok(Taken::Link(entry, bytes)) => {
                    batch.file(&path, &bytes);
                    stage.blobs.insert(entry.1.clone(), bytes);
                    stage.updates.push((path, Some(entry)));
                }
                Ok(Taken::Module(entry)) => {
                    batch.file_name(&path, None);
                    stage.updates.push((path, Some(entry)));
                }
                Ok(Taken::Gone) => stage.updates.push((path, None)),
                Ok(Taken::Refused) => {}
                Err(why) => batch.failed(&path, why),
            }
        }
        let ids = stage.ids(&read)?;
        for ((path, mode, raw), id) in read.into_iter().zip(ids) {
            let Some(id) = id else {
                batch.failed(&path, "git could not read the file");
                continue;
            };
            match as_stored(raw, &id) {
                Some(bytes) => {
                    batch.file_name(&path, Some(&bytes));
                    batch.file_content(&path, &bytes, Some(&id));
                    stage.blobs.insert(id.clone(), bytes);
                    stage.updates.push((path, Some((mode, id))));
                }
                None => batch.failed(
                    &path,
                    "a filter of .gitattributes changes it (or it changed just now): what git would store cannot be \
                     checked before it is written",
                ),
            }
        }
        for (path, to) in &stage.updates {
            match to {
                Some(e) => stage.entries.insert(path.clone(), e.clone()),
                None => stage.entries.remove(path),
            };
        }
        Ok(stage)
    }

    fn read(&self, path: &[u8], mode: &str, bit: bool, batch: &mut Batch<'_>) -> std::result::Result<Taken, String> {
        use std::io::ErrorKind::{NotADirectory, NotFound};
        let full = self.root.join(os(path));
        let why = |e: std::io::Error| format!("cannot read it: {}", e.kind());
        let meta = match std::fs::symlink_metadata(&full) {
            Ok(m) => m,
            Err(e) if matches!(e.kind(), NotFound | NotADirectory) => return Ok(Taken::Gone),
            Err(e) => return Err(why(e)),
        };
        if meta.is_symlink() {
            let bytes = os_bytes(&std::fs::read_link(&full).map_err(why)?);
            let id = self.blob_id(&bytes).map_err(|e| e.message.clone())?;
            return Ok(Taken::Link((LINK.into(), id), bytes));
        }
        if meta.is_dir() {
            // a repository inside this one: only the commit it is at is stored
            if self.entries.contains_key(path) && !full.join(".git").exists() {
                return Ok(Taken::Gone);
            }
            let head = self.git.at(&full).run(&["rev-parse", "--verify", "-q", "HEAD^{commit}"]);
            return match head {
                Ok(id) => Ok(Taken::Module((GITLINK.into(), id))),
                Err(_) => Err("a repository inside this one with no commit".into()),
            };
        }
        if !meta.is_file() {
            return Err("neither a file, a link nor a folder".into());
        }
        if batch.too_big(path, meta.len()) {
            batch.file_name(path, None);
            return Ok(Taken::Refused);
        }
        let bytes = std::fs::read(&full).map_err(why)?;
        #[cfg(unix)]
        let exec = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o100 != 0;
        #[cfg(not(unix))]
        let exec = false;
        let old = self.entries.get(path).map(|(m, _)| m.as_str()).filter(|m| m.starts_with("100"));
        let mode = match (bit, old) {
            (true, _) if exec => "100755",
            (true, _) => "100644",
            (false, Some(m)) => m,
            (false, None) if mode == "100755" => mode,
            (false, None) => "100644",
        };
        Ok(Taken::File(mode.into(), bytes))
    }

    fn blob_id(&self, bytes: &[u8]) -> Result<String> {
        self.git.run_input(&["hash-object", "--stdin"], Some(bytes))
    }

    /// The id git gives each file, its conversions and filters applied. Nothing is written.
    fn ids(&self, files: &[(Vec<u8>, String, Vec<u8>)]) -> Result<Vec<Option<String>>> {
        // one name per line, `"` starts a quoted one: such names go as arguments
        let odd = |p: &[u8]| p.contains(&b'\n') || p.starts_with(b"\"") || p.ends_with(b"\r");
        let plain: Vec<&[u8]> = files.iter().map(|(p, ..)| p.as_slice()).filter(|p| !odd(p)).collect();
        let mut input = plain.join(&b'\n');
        input.push(b'\n');
        let mut found: HashMap<&[u8], String> = HashMap::new();
        if !plain.is_empty() {
            let out = self.git.output(&["hash-object", "--stdin-paths"], Some(&input))?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            // it stops at the first file it cannot read
            found.extend(plain.iter().copied().zip(text.lines().map(String::from)));
        }
        Ok(files
            .iter()
            .map(|(p, _, bytes)| {
                if let Some(id) = found.remove(p.as_slice()) {
                    return Some(id);
                }
                let name = std::str::from_utf8(p).ok()?;
                self.git.run_input(&["hash-object", "--stdin", "--path", name], Some(bytes)).ok()
            })
            .collect())
    }

    /// Write the checked blobs where the objects of `git` go.
    fn write(&self, git: &Git) -> Result<()> {
        if self.blobs.is_empty() {
            return Ok(());
        }
        let objects = objects_dir(git)?;
        for (id, bytes) in &self.blobs {
            store(git, &objects, "blob", bytes, id)?;
        }
        Ok(())
    }

    /// Put the changes into the index file `index`.
    fn apply(&self, index: &Path) -> Result<()> {
        if self.updates.is_empty() {
            return Ok(());
        }
        let null = "0".repeat(self.entries.values().next().map_or(40, |(_, id)| id.len()));
        let mut input = vec![];
        // removals first: a file may take the place of a folder, and the other way round
        for (path, _) in &self.updates {
            input.extend_from_slice(format!("0 {null}\t").as_bytes());
            input.extend_from_slice(path);
            input.push(0);
        }
        for (path, to) in &self.updates {
            if let Some((mode, id)) = to {
                input.extend_from_slice(format!("{mode} {id}\t").as_bytes());
                input.extend_from_slice(path);
                input.push(0);
            }
        }
        let g = self.git.with_env("GIT_INDEX_FILE", &index.to_string_lossy());
        g.run_bytes(&["update-index", "-z", "--index-info"], Some(&input))?;
        // the sizes and times of the files: the next status need not read them
        let _ = g.output(&["update-index", "-q", "--refresh"], None);
        Ok(())
    }

    /// The tree of the index file `index`, whose entries must be the checked ones. `aside`: git may not see all their
    /// contents (they were checked where they are).
    fn tree(&self, index: &Path, aside: bool, what: &str) -> Result<String> {
        let g = self.git.with_env("GIT_INDEX_FILE", &index.to_string_lossy());
        if listed(&g)? != self.entries {
            return Err(cannot(what, "index", "it is not what was checked"));
        }
        if aside {
            return g.with_env("GIT_NO_LAZY_FETCH", "1").run(&["write-tree", "--missing-ok"]);
        }
        g.run(&["write-tree"])
    }

    /// `git add` of what was checked.
    pub(crate) fn add(&self) -> Result<()> {
        self.write(&self.git)?;
        self.apply(Path::new(&self.git.run(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?))
    }

    /// Write what was checked as a tree (a snapshot). `index`: a private index file, left with the changes. `aside`: the
    /// snapshot is for a journal store, and the index may name contents that only the store has.
    pub(crate) fn write_tree(&self, index: &Path, aside: bool) -> Result<String> {
        self.write(&self.git)?;
        self.apply(index)?;
        self.tree(index, aside, "snapshot")
    }
}

fn listed(git: &Git) -> Result<BTreeMap<Vec<u8>, Entry>> {
    Ok(listed_all(git)?.into_iter().collect())
}

/// Every entry of the index, all three sides of an unmerged file too.
fn listed_all(git: &Git) -> Result<Vec<(Vec<u8>, Entry)>> {
    let out = git.run_bytes(&["ls-files", "-s", "-z"], None)?;
    Ok(records(&out)
        .filter_map(|r| {
            let tab = r.iter().position(|&b| b == b'\t')?;
            let head = String::from_utf8_lossy(&r[..tab]).into_owned();
            let mut f = head.split(' ');
            Some((r[tab + 1..].to_vec(), (f.next()?.to_string(), f.next()?.to_string())))
        })
        .collect())
}

/// Everything the index holds now.
pub(super) fn check_index(git: &Git, batch: &mut Batch<'_>) -> Result<()> {
    check(git, listed_all(git)?.iter().map(|(p, e)| (p, e)).collect(), batch)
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

enum Taken {
    File(String, Vec<u8>),
    Link(Entry, Vec<u8>),
    Module(Entry),
    Gone,
    /// A finding already, and too big to read.
    Refused,
}

/// The bytes git stores for a file with these contents under this id: as they are, or converted the ways git converts
/// text. `None`: none of them has the id.
fn as_stored(raw: Vec<u8>, id: &str) -> Option<Vec<u8>> {
    let is = |b: &[u8]| blob_id(b, id.len()) == id;
    if is(&raw) {
        return Some(raw);
    }
    let lf = |b: &[u8]| -> Vec<u8> {
        let next = b.iter().skip(1).map(Some).chain([None]);
        b.iter().zip(next).filter(|(c, n)| !(**c == b'\r' && *n == Some(&b'\n'))).map(|(c, _)| *c).collect()
    };
    let utf8 = super::detect::utf8_of(&raw);
    let mut shapes: Vec<Vec<u8>> = vec![raw];
    shapes.extend(utf8);
    for s in shapes {
        for s in [ident(&s), s] {
            if is(&s) {
                return Some(s);
            }
            let s = lf(&s);
            if is(&s) {
                return Some(s);
            }
        }
    }
    None
}

/// `$Id: ...$` as `ident` stores it: `$Id$`.
fn ident(b: &[u8]) -> Vec<u8> {
    let (mut out, mut at) = (Vec::with_capacity(b.len()), 0);
    while at < b.len() {
        if b[at..].starts_with(b"$Id:") {
            let end = b[at + 4..].iter().position(|&c| c == b'$' || c == b'\n').map(|e| at + 4 + e);
            if let Some(end) = end.filter(|&e| b[e] == b'$') {
                out.extend_from_slice(b"$Id$");
                at = end + 1;
                continue;
            }
        }
        out.push(b[at]);
        at += 1;
    }
    out
}

fn blob_id(b: &[u8], len: usize) -> String {
    let head = format!("blob {}\0", b.len());
    if len == 64 {
        use sha2::{Digest, Sha256};
        return super::hex(&Sha256::new().chain_update(head.as_bytes()).chain_update(b).finalize());
    }
    let mut h = sha1_smol::Sha1::new();
    h.update(head.as_bytes());
    h.update(b);
    h.digest().to_string()
}

/// Files made for one operation, removed when it ends.
struct Scratch(Vec<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
            let _ = std::fs::remove_file(format!("{}.lock", p.display()));
        }
    }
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
    pub what: &'a str,
}

/// Check, then commit. `Ok(None)`: nothing to commit. `pre` sees the changed paths before anything is written.
pub(crate) fn commit(repo: &Repo, c: Commit<'_>, pre: impl FnOnce(&[String]) -> Result<()>) -> Result<Option<String>> {
    repo.holding(|| commit_held(repo, c, pre))
}

fn commit_held(repo: &Repo, c: Commit<'_>, pre: impl FnOnce(&[String]) -> Result<()>) -> Result<Option<String>> {
    let guard = repo.guard.as_deref().ok_or_else(|| Error::new(USAGE, "safe_off", "safe mode is off"))?;
    let git = c.from.map_or(&repo.git, |q| q.git()).vetted();
    if !c.specs.is_empty() {
        // git says what is wrong with the paths (none match, ignored); it only looks
        let mut args = vec!["add".to_string(), "-A".into(), "--sparse".into(), "--dry-run".into(), "--".into()];
        args.extend(c.specs.iter().cloned());
        repo.cwd_git().vetted().run_owned(&args)?;
    }
    // git's own lock: no other git command changes the index meanwhile
    let index = PathBuf::from(git.run(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?);
    let lock = PathBuf::from(format!("{}.lock", index.display()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).map_err(|e| {
        Error::new(
            GENERAL,
            "git",
            format!("unable to create the index lock ({}): is another git running here?", e.kind()),
        )
    })?;
    let mut scratch = Scratch(vec![lock.clone()]);
    let private = scratch_dir(&repo.git)?.join(unique("safe-index"));
    scratch.0.push(private.clone());
    if index.exists() {
        std::fs::copy(&index, &private)?;
    }
    let seen = git.with_env("GIT_INDEX_FILE", &private.to_string_lossy());
    let select = if c.specs.is_empty() { seen.clone() } else { seen.at(&repo.cwd) };

    let mut batch = guard.batch();
    let mut stage = Stage::collect(&seen, &repo.root, &select, c.specs, &mut batch)?;
    let merge_heads = std::fs::read_to_string(repo.git_dir.join("MERGE_HEAD")).unwrap_or_default();
    let merge_heads: Vec<String> =
        merge_heads.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    let text = match c.message {
        Some(m) => m.to_string(),
        None => std::fs::read_to_string(repo.git_dir.join("MERGE_MSG")).unwrap_or_default(),
    };
    let mut message = clean_message(&text);
    batch.text("commit-message", &message);
    let head = repo.git.vetted().run(&["rev-parse", "--verify", "-q", "HEAD^{commit}"]).ok();
    let changed = stage.changed(head.as_deref())?;
    batch.done(c.what)?;
    if changed.is_empty() && merge_heads.is_empty() {
        // like `git add`: the index may still learn that a touched file is the same
        return Ok(None);
    }
    pre(&changed)?;

    // from here on everything written is what was checked
    if let Some(q) = c.from {
        q.import(stage.entries.values().map(|(_, id)| id.clone()))?;
    }
    stage.write(&repo.git)?;
    stage.apply(&private)?;
    let hooks = Hooks { git: repo.git.vetted().with_env("GIT_INDEX_FILE", &private.to_string_lossy()) };
    if !c.no_verify {
        hooks.run(if merge_heads.is_empty() { "pre-commit" } else { "pre-merge-commit" }, &[])?;
        let now = listed(&hooks.git)?;
        if now != stage.entries {
            // the hook changed the index: what it put there is looked at as well
            let mut batch = guard.batch();
            check(&hooks.git, now.iter().collect(), &mut batch)?;
            batch.done(c.what)?;
            stage.entries = now;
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
    let real = repo.git.vetted();
    let tree = Stage { git: real.clone(), ..stage }.tree(&private, false, c.what)?;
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
    std::fs::rename(&private, &index)?;
    for f in ["MERGE_HEAD", "MERGE_MODE", "MERGE_MSG", "AUTO_MERGE", "SQUASH_MSG", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        let _ = std::fs::remove_file(repo.git_dir.join(f));
    }
    drop(scratch);
    let _ = hooks.run("post-commit", &[]);
    Ok(Some(new))
}

impl Stage {
    /// Paths that differ from the commit `head`.
    fn changed(&self, head: Option<&str>) -> Result<Vec<String>> {
        let mut old: BTreeMap<Vec<u8>, Entry> = BTreeMap::new();
        if let Some(h) = head {
            let out = self.git.run_bytes(&["ls-tree", "-r", "-z", "--full-tree", h], None)?;
            for r in records(&out) {
                let tab = r.iter().position(|&b| b == b'\t').unwrap_or(r.len());
                let f = String::from_utf8_lossy(&r[..tab]).into_owned();
                let f: Vec<&str> = f.split(' ').collect();
                if let [mode, _, id] = f[..] {
                    old.insert(r.get(tab + 1..).unwrap_or_default().to_vec(), (mode.into(), id.into()));
                }
            }
        }
        let paths: BTreeSet<&Vec<u8>> = old.keys().chain(self.entries.keys()).collect();
        let differ = paths.into_iter().filter(|p| old.get(*p) != self.entries.get(*p));
        Ok(differ.map(|p| String::from_utf8_lossy(p).into_owned()).collect())
    }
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
}

impl Hooks {
    fn has(&self, names: &[&str]) -> bool {
        let dir = self.git.run(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"]).unwrap_or_default();
        names.iter().any(|n| Path::new(&dir).join(n).exists())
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
    let git = repo.git.vetted();
    Stage::take(&git, &repo.root, &git, &[], &mut batch)?;
    let (entries, updates, blobs) = (listed(&git)?, vec![], BTreeMap::new());
    let index = Stage { git, root: repo.root.clone(), entries, updates, blobs };
    let staged: BTreeSet<String> = index.changed(repo.head().as_deref())?.into_iter().collect();
    let staged = index.entries.iter().filter(|(p, _)| staged.contains(&*String::from_utf8_lossy(p))).collect();
    check(&index.git, staged, &mut batch)?;
    batch.done(what)
}

/// The tree of the index `git` sees, once everything in it is checked.
pub(crate) fn index_tree(git: &Git, what: &str) -> Result<String> {
    if let Some(guard) = git.guard() {
        let mut batch = guard.batch();
        check(git, listed(git)?.iter().collect(), &mut batch)?;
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
    check(q.git(), index.iter().map(|(p, e)| (p, e)).collect(), &mut batch)?;
    if let Err(e) = batch.done("revert") {
        // the index must not name objects that are not here
        let _ = repo.git.run(&["reset", "-q"]);
        return Err(e);
    }
    q.import(index.into_iter().map(|(_, (_, id))| id))?;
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
        let c = Commit { specs: &[], message, no_verify: true, from: Some(&q), what: "merge" };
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
        let mut batch = guard.batch();
        let stage = Stage::collect(&git, &root, &git, &[], &mut batch).unwrap();
        batch.done("test").unwrap();
        // now another content, then no file at all
        for (n, next) in [Some("later\n"), None].into_iter().enumerate() {
            match next {
                Some(text) => std::fs::write(&file, text).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            let tree = stage.write_tree(&root.join(format!(".git/private{n}")), false).unwrap();
            assert_eq!(git.run(&["show", &format!("{tree}:a.txt")]).unwrap(), "checked");
        }
        let all = git.run(&["cat-file", "--batch-all-objects", "--batch-check=%(objecttype)"]).unwrap();
        let mut all: Vec<&str> = all.lines().collect();
        all.sort();
        assert_eq!(all, ["blob", "tree"], "nothing else was stored");
        // an index someone else changed since is not written as a tree
        let index = root.join(".git/private0");
        let g = git.with_env("GIT_INDEX_FILE", &index.to_string_lossy());
        g.run(&["update-index", "--force-remove", "a.txt"]).unwrap();
        assert!(stage.tree(&index, false, "test").is_err());
    }
}

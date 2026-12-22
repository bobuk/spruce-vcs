//! Agent journal: `refs/spruce/journal/<session>`, one commit per event.
//! Tree: event.json (+ attachments). Parents: [previous event, working-tree snapshot].

use crate::error::{Error, LOCKED, Result, USAGE};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{now, one_line, short, truncate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const PREFIX: &str = "refs/spruce/journal/";

/// Format of `event.json` this build writes (0: before formats were versioned). Newer ones are refused.
pub const FORMAT: u32 = 1;

pub fn jref(session: &str) -> String {
    format!("{PREFIX}{session}")
}

pub fn sanitize_session(s: &str) -> String {
    let s: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    if s.is_empty() { "unknown".into() } else { s }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Event {
    /// Format of `event.json`; see [`FORMAT`].
    #[serde(default)]
    pub format: u32,
    pub seq: u64,
    pub time: String,
    pub session: String,
    pub agent: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub snapshot: Option<String>,
    /// Tree of the snapshot (to see whether the next step changed anything without reading the snapshot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    #[serde(default)]
    pub changed: bool,
    /// The session is kept: `journal prune` never deletes it. Sticky: once a step sets it, every later step of the
    /// session carries it, so the newest event tells.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
}

pub struct Rec {
    pub kind: String,
    pub summary: String,
    pub data: Value,
    pub snapshot: bool,
    pub time: Option<String>,
    pub attach: Vec<(String, Vec<u8>)>,
    /// Branch to attribute the event to instead of the current one (e.g. from a transcript).
    pub branch: Option<String>,
    /// Mark the session kept (see [`Event::keep`]).
    pub keep: bool,
}

impl Rec {
    pub fn new(kind: &str, summary: &str, data: Value) -> Rec {
        Rec {
            kind: kind.into(),
            summary: summary.into(),
            data,
            snapshot: false,
            time: None,
            attach: vec![],
            branch: None,
            keep: false,
        }
    }

    pub fn snap(mut self) -> Rec {
        self.snapshot = true;
        self
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct State {
    pub last_tree: Option<String>,
    pub last_snapshot: Option<String>,
    pub transcript_lines: usize,
    pub transcript: Option<String>,
    /// Summary for a branch to start once the agent actually changes files.
    pub pending_start: Option<String>,
    /// Conflicts with other open tasks the agent was told about already (branch, path, declarations).
    pub warned: Vec<String>,
    /// To tell the agent with its next prompt (what happened to its task between turns).
    pub note: Option<String>,
}

fn state_path(repo: &Repo, session: &str) -> Result<PathBuf> {
    Ok(repo.spruce_dir()?.join(format!("journal-{session}.json")))
}

pub fn load_state(repo: &Repo, session: &str) -> State {
    state_path(repo, session)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_state(repo: &Repo, session: &str, st: &State) -> Result<()> {
    std::fs::write(state_path(repo, session)?, serde_json::to_string(st)?)?;
    Ok(())
}

fn walk_strings(v: &mut Value, f: &dyn Fn(&str) -> String) {
    crate::redact::walk_strings(v, f)
}

/// Tree of the working directory as it is now (tracked and untracked, honouring .gitignore), built in spruce's own
/// index: the user's index and branch are never touched.
pub fn working_tree(repo: &Repo, _session: &str) -> Result<String> {
    snapshot_tree(repo, &repo.root, &repo.git_dir, &[])
}

/// The git directory of a worktree (`<dir>/.git`, or what its `.git` file points to).
pub(crate) fn worktree_git_dir(dir: &Path) -> Option<PathBuf> {
    let dot = dir.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let p = PathBuf::from(text.strip_prefix("gitdir:")?.trim());
    Some(if p.is_absolute() { p } else { dir.join(p) })
}

/// The common git directory of another worktree's git directory, when it is the repository's own (else `None`:
/// the worktree belongs to another repository, and only git knows its refs).
fn same_common_dir(git_dir: &Path, repo: &Repo) -> Option<PathBuf> {
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(t) => git_dir.join(t.trim_end_matches(['\n', '\r'])),
        Err(_) => git_dir.to_path_buf(),
    };
    let same = common.canonicalize().ok()? == repo.common_dir.canonicalize().ok()?;
    same.then(|| repo.common_dir.clone())
}

/// The branch checked out in a worktree, read from its `HEAD` file.
fn head_branch(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    head.trim().strip_prefix("ref: refs/heads/").map(String::from)
}

/// Write the tree of `dir` minus `exclude` (paths relative to its root). Uses a private index per worktree and
/// exclusion set (so excluded paths never get into it), copied for each call so that parallel writers don't
/// collide on its lock and the stat cache stays warm.
fn snapshot_tree(repo: &Repo, dir: &Path, git_dir: &Path, exclude: &[String]) -> Result<String> {
    use std::hash::{Hash, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let all = crate::paths::PathRules::lenient(&repo.config);
    let mut caches = untracked_caches(repo, dir, git_dir);
    // a `source` rule before them keeps them in
    caches.retain(|n| all.classify(n, true).class != crate::paths::Class::Source);
    let rules = snapshot_rules(repo, dir, git_dir, &all);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // a different exclusion set gets its own index: entries a wider one added would otherwise stay
    (exclude, &caches, rules.signature()).hash(&mut h);
    let sd = git_dir.join("spruce");
    std::fs::create_dir_all(&sd)?;
    let idx = sd.join(format!("snapshot-{:016x}.index", h.finish()));
    let tmp = sd.join(format!(
        "snapshot-{:016x}.{}-{}.tmp",
        h.finish(),
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    // in this process when nothing needs git (see `snapshot.rs`); else `git add` + `write-tree` as below, on the
    // same index file
    if !git_reads_forced()
        && same_common_dir(git_dir, repo).is_some()
        && let Some(tree) = crate::snapshot::take(repo, dir, git_dir, &idx, exclude, &caches, &rules)?
    {
        return Ok(tree);
    }
    // a sparse worktree lacks the files outside its cone: a private index would record them as deleted. Its own
    // index has them (with the skip-worktree bit, as they were last checked out or merged), so the snapshot starts
    // from a copy of it and is not kept: the next one copies the index again
    let sparse = crate::sparse::is_sparse(&repo.git.at(dir), git_dir) && git_dir.join("index").is_file();
    let from = if sparse { git_dir.join("index") } else { idx.clone() };
    if from.exists() {
        std::fs::copy(&from, &tmp)?;
        // git tells a file changed since the index was written from one that is unchanged by the index file's mtime
        // ("racy git": entries as new as the index are re-read, by seconds and nanoseconds where both have them,
        // else by whole seconds). A copy gets a new mtime, which would make a file changed after the last snapshot
        // (within the same second, at the same size) look unchanged, and the snapshot would keep its old content:
        // keep the original's mtime, nanoseconds included.
        let mtime = std::fs::metadata(&from)?.modified()?;
        std::fs::File::options().write(true).open(&tmp)?.set_modified(mtime)?;
    }
    let g = repo.git.at(dir).with_env("GIT_INDEX_FILE", &tmp.to_string_lossy());
    // `--sparse`: files written outside the cone are in the snapshot too (and the copied index keeps those it
    // leaves out); excluded paths the index has keep its version
    let mut args: Vec<String> = ["add", "-A", "--sparse", "--", ":/"].map(String::from).to_vec();
    args.extend(exclude.iter().flat_map(|p| exclude_specs(p)));
    args.extend(caches.iter().map(|n| format!(":(top,exclude,glob)**/{n}/**")));
    let left_out = rules_leave_out(&g, &args[4..], &rules);
    args.extend(left_out.iter().flat_map(|p| exclude_specs(p)));
    let res = match &repo.guard {
        None => g.run_owned(&args).and_then(|_| g.run(&["write-tree"])),
        Some(guard) => (|| {
            let mut batch = guard.batch();
            let stage = crate::safe::stage::Stage::collect(&g, dir, &g, &args[4..], &mut batch)?;
            batch.done("snapshot")?;
            stage.write_tree(&tmp)
        })(),
    };
    match &res {
        Ok(_) if !sparse => match &repo.guard {
            // the index is kept for the next step: what it names must be in the store by then
            Some(g) => g.with_objects(tmp, idx)?,
            None => {
                let _ = std::fs::rename(&tmp, &idx);
            }
        },
        _ => {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    res
}

/// The `:(top,exclude)` pathspecs for one `exclude` entry of a snapshot. `git add` (without `-f`) refuses to run
/// when an ignored path matches the literal prefix of any pathspec, exclude pathspecs included, so an exclude of
/// an ignored `target` would fail the step. The first character goes in brackets (`target/**` → `[t]arget/**`): the
/// pathspec matches the same paths but has no literal prefix. git matches a plain pathspec both as a literal path
/// (the path itself and what is under it) and, if it has glob characters, as a pattern; so each entry gives the
/// literal path (a trailing `/` dropped, the other glob characters escaped) and what is under it (no `glob` magic:
/// `*` crosses `/`), and a pattern also gives itself. An entry that starts with a glob character has no literal
/// prefix already and stays as it is.
fn exclude_specs(p: &str) -> Vec<String> {
    let glob = |c: char| matches!(c, '*' | '?' | '[' | '\\');
    let p = p.trim_start_matches("./");
    let first = p.chars().next().unwrap_or('\\');
    let lit = p.trim_end_matches('/');
    // `""`, `.` and `/` name the whole tree (or nothing): they stay as they were
    if glob(first) || lit.is_empty() || lit == "." {
        return vec![format!(":(top,exclude){p}")];
    }
    // `!`, `^` and `]` right after `[` open a negated set or close nothing, and a bracket matches one byte (git's
    // wildmatch is byte-wise): a backslash keeps those and a multi-byte character literal
    let head =
        if matches!(first, '!' | '^' | ']') || !first.is_ascii() { format!("\\{first}") } else { format!("[{first}]") };
    let mut esc = head.clone();
    for c in lit[first.len_utf8()..].chars() {
        if glob(c) {
            esc.push('\\');
        }
        esc.push(c);
    }
    let mut out = vec![format!(":(top,exclude){esc}"), format!(":(top,exclude){esc}/*")];
    if p.contains(glob) {
        out.push(format!(":(top,exclude){head}{}", &p[first.len_utf8()..]));
    }
    out
}

/// The `journal.snapshot_ignore` folders that hold no tracked file (one `ls-files` over the real index). The answer
/// is kept in `<git dir>/spruce/untracked-caches.json`, keyed by the index file (git replaces it on every write, so
/// a new inode, mtime or size means it may have changed) and the folder names: the next step, in any process,
/// runs `ls-files` again only when the index changed.
fn untracked_caches(repo: &Repo, dir: &Path, git_dir: &Path) -> Vec<String> {
    let names: Vec<String> =
        repo.config.journal.snapshot_ignore.iter().filter(|n| !n.is_empty() && !n.contains('/')).cloned().collect();
    if names.is_empty() {
        return vec![];
    }
    let cache = git_dir.join("spruce").join("untracked-caches.json");
    // the key is read before `ls-files`: an index written meanwhile gets another key, never this answer
    let key = (!git_reads_forced()).then(|| index_key(repo, git_dir)).flatten();
    if let Some(key) = &key {
        let hit = std::fs::read(&cache).ok().and_then(|b| serde_json::from_slice::<UntrackedCaches>(&b).ok());
        if let Some(hit) = hit.filter(|h| &h.index == key && h.names == names) {
            return hit.untracked;
        }
    }
    // the real index read here when this reader knows its format (not split, sparse or v4); else `git ls-files`
    let from_index = key.as_ref().and_then(|_| crate::snapshot::index_paths(&git_dir.join("index")));
    let tracked: Vec<Vec<u8>> = match from_index {
        Some(paths) => paths,
        None => {
            let mut args: Vec<String> = ["ls-files", "--cached", "-z", "--"].map(String::from).to_vec();
            args.extend(names.iter().map(|n| format!(":(top,glob)**/{n}/**")));
            let Ok(out) = repo.git.at(dir).run_owned(&args) else { return names };
            out.split('\0').filter(|p| !p.is_empty()).map(|p| p.as_bytes().to_vec()).collect()
        }
    };
    let has = |n: &str| tracked.iter().any(|p| p.split(|&b| b == b'/').rev().skip(1).any(|c| c == n.as_bytes()));
    let untracked: Vec<String> = names.iter().filter(|n| !has(n)).cloned().collect();
    if let Some(index) = key {
        let entry = UntrackedCaches { index, names, untracked: untracked.clone() };
        let _ = write_atomic(&cache, &serde_json::to_vec(&entry).unwrap_or_default());
    }
    untracked
}

/// The path rules for a snapshot of `dir` (see `paths.rs`): `all`, with the tracked paths they would leave out
/// exempt. The answer is kept in `<git dir>/spruce/path-rules-tracked.json`, keyed like `untracked_caches` by the
/// index file and the rules.
fn snapshot_rules(repo: &Repo, dir: &Path, git_dir: &Path, all: &crate::paths::PathRules) -> crate::paths::PathRules {
    let rules = all.signature();
    let cache = git_dir.join("spruce").join("path-rules-tracked.json");
    let key = (!git_reads_forced()).then(|| index_key(repo, git_dir)).flatten();
    if let Some(key) = &key {
        let hit = std::fs::read(&cache).ok().and_then(|b| serde_json::from_slice::<TrackedRules>(&b).ok());
        if let Some(hit) = hit.filter(|h| &h.index == key && h.rules == rules) {
            return all.with_exempt(hit.exempt);
        }
    }
    let from_index = key.as_ref().and_then(|_| crate::snapshot::index_paths(&git_dir.join("index")));
    let tracked: Vec<Vec<u8>> = match from_index {
        Some(paths) => paths,
        None => match repo.git.at(dir).run_bytes(&["ls-files", "--cached", "-z"], None) {
            Ok(out) => out.split(|&b| b == 0).filter(|p| !p.is_empty()).map(<[u8]>::to_vec).collect(),
            Err(_) => vec![],
        },
    };
    let exempt = all.tracked_exceptions(&tracked);
    if let Some(index) = key {
        let entry = TrackedRules { index, rules, exempt: exempt.clone() };
        let _ = write_atomic(&cache, &serde_json::to_vec(&entry).unwrap_or_default());
    }
    all.with_exempt(exempt)
}

/// The path rules journal snapshots of `repo`'s worktree use (for `spruce explain`).
pub fn snapshot_rules_of(repo: &Repo) -> crate::paths::PathRules {
    snapshot_rules(repo, &repo.root, &repo.git_dir, &crate::paths::PathRules::lenient(&repo.config))
}

/// What `snapshot_rules` found for one state of the index: the tracked paths the rules would leave out.
#[derive(Serialize, Deserialize)]
struct TrackedRules {
    index: String,
    rules: String,
    exempt: Vec<Vec<u8>>,
}

/// For a snapshot through git (`g` runs on the private index): the untracked, not ignored paths the path rules leave
/// out, the highest folder for what is below one. `pathspecs` are the snapshot's own (`:/` and its excludes), so that
/// git does not list what they leave out already.
fn rules_leave_out(g: &crate::git::Git, pathspecs: &[String], rules: &crate::paths::PathRules) -> Vec<String> {
    let mut args: Vec<&str> = vec!["ls-files", "-z", "--others", "--exclude-standard", "--"];
    args.extend(pathspecs.iter().map(String::as_str));
    let Ok(out) = g.run_bytes(&args, None) else { return vec![] };
    let mut left: Vec<String> = vec![];
    for path in out.split(|&b| b == 0).filter(|p| !p.is_empty()) {
        let Ok(path) = std::str::from_utf8(path) else { continue };
        if left.last().is_some_and(|l| path.starts_with(l.as_str()) && path.as_bytes().get(l.len()) == Some(&b'/')) {
            continue;
        }
        let dirs = path.match_indices('/').map(|(i, _)| (&path[..i], true));
        if let Some((level, _)) =
            dirs.chain(std::iter::once((path, false))).find(|(l, is_dir)| rules.leaves_out(l.as_bytes(), *is_dir))
        {
            left.push(level.to_string());
        }
    }
    left
}

/// What `untracked_caches` found for one state of the index.
#[derive(Serialize, Deserialize)]
struct UntrackedCaches {
    index: String,
    names: Vec<String>,
    untracked: Vec<String>,
}

/// The real index's identity: inode, size and mtime (ns). `None` when another index is in use (`GIT_INDEX_FILE`).
fn index_key(repo: &Repo, git_dir: &Path) -> Option<String> {
    if std::env::var_os("GIT_INDEX_FILE").is_some() || repo.git.envs().iter().any(|(k, _)| k == "GIT_INDEX_FILE") {
        return None;
    }
    let m = match std::fs::metadata(git_dir.join("index")) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some("none".into()),
        Err(_) => return None,
    };
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", m.dev(), m.ino())
    };
    #[cfg(not(unix))]
    let ino = String::new();
    Some(format!("{ino} {} {mtime}", m.len()))
}

/// Write `path` whole or not at all (a temporary file renamed over it), so a reader in another process never sees
/// half of it.
fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

std::thread_local! {
    static GIT_READS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Make the journal steps of this thread go through git as before spruce did them in process: the journal tip,
/// HEAD and the tracked `snapshot_ignore` folders read with git, the snapshot taken with `git add` + `write-tree`,
/// the journal ref moved with `git update-ref`, and `Repo::open` asking git again instead of using what it kept.
/// For tests and benchmarks that compare the two ways. Not for programs.
#[doc(hidden)]
pub fn force_git_reads(on: bool) {
    GIT_READS.with(|c| c.set(on));
}

pub(crate) fn git_reads_forced() -> bool {
    GIT_READS.with(|c| c.get())
}

static SNAPSHOT_READ_FILES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SNAPSHOT_READ_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The files and bytes the snapshot taken in process (`snapshot.rs`) read in this process, all threads together.
/// Steps through git are not counted. For tests and benchmarks (how many files a step reads again). Not for
/// programs.
#[doc(hidden)]
pub fn snapshot_reads() -> (u64, u64) {
    use std::sync::atomic::Ordering;
    (SNAPSHOT_READ_FILES.load(Ordering::Relaxed), SNAPSHOT_READ_BYTES.load(Ordering::Relaxed))
}

pub(crate) fn count_snapshot_read(bytes: u64) {
    use std::sync::atomic::Ordering;
    SNAPSHOT_READ_FILES.fetch_add(1, Ordering::Relaxed);
    SNAPSHOT_READ_BYTES.fetch_add(bytes, Ordering::Relaxed);
}

/// What to snapshot with a journal step.
pub struct SnapshotOf<'a> {
    /// A worktree of the repository (its root).
    pub dir: &'a Path,
    /// Paths (relative to `dir`) left out of the snapshot.
    pub exclude: &'a [String],
}

pub fn record(repo: &Repo, session: &str, agent: &str, r: Rec) -> Result<Event> {
    let snap = (r.snapshot && repo.config.journal.snapshots).then_some(SnapshotOf { dir: &repo.root, exclude: &[] });
    let ev = append(repo, session, agent, r, snap)?;
    if ev.snapshot.is_some() {
        // the hooks compare the working tree with the one at the prompt (lazy branch start)
        let mut st = load_state(repo, session);
        st.last_tree = ev.tree.clone();
        st.last_snapshot = ev.snapshot.clone();
        save_state(repo, session, &st)?;
    }
    Ok(ev)
}

/// Append one event to `refs/spruce/journal/<session>`. Several writers may append to one session at once: the ref
/// moves by compare-and-swap (`update-ref <new> <old>`), and a writer that lost the race rebuilds its event on the
/// new tip and tries again. The snapshot, when asked for, is taken once.
pub fn append(repo: &Repo, session: &str, agent: &str, r: Rec, snap: Option<SnapshotOf>) -> Result<Event> {
    append_from(repo, session, agent, r, snap.map(SnapshotSource::Dir))
}

/// Where a step's snapshot comes from.
pub enum SnapshotSource<'a> {
    /// A worktree, snapshotted as it is now.
    Dir(SnapshotOf<'a>),
    /// A ready tree: any git name that resolves with `<name>^{tree}` (a tree, a commit, a ref). Neither the
    /// worktree nor its HEAD is read; a commit's first parent becomes the snapshot's parent.
    Tree(&'a str),
}

/// A ready tree resolved: (tree, the snapshot's parent: the commit's first parent, if a commit was named).
fn resolve_tree(repo: &Repo, name: &str) -> Result<(String, Option<String>)> {
    let missing = || Error::not_found("tree", format!("{name} does not name a tree"));
    if name.is_empty() || name.starts_with('-') {
        return Err(missing());
    }
    let tree = repo.git.run(&["rev-parse", "--verify", "-q", &format!("{name}^{{tree}}")]).map_err(|_| missing())?;
    if tree.is_empty() {
        return Err(missing());
    }
    let parent = repo.git.rev(name).and_then(|c| repo.git.rev(&format!("{c}^1")));
    Ok((tree, parent))
}

/// [`append`] with any [`SnapshotSource`].
pub fn append_from(repo: &Repo, session: &str, agent: &str, r: Rec, snap: Option<SnapshotSource>) -> Result<Event> {
    repo.holding(|| append_held(repo, session, agent, r, snap))
}

/// Safe mode: what the caller gave for a step, before any of it is masked or cut, may be written.
fn check_step(repo: &Repo, session: &str, agent: &str, r: &Rec) -> Result<()> {
    let Some(g) = &repo.guard else { return Ok(()) };
    let ev = json!({ "session": session, "agent": agent, "branch": r.branch, "type": r.kind, "summary": r.summary,
                     "time": r.time, "data": r.data });
    let mut batch = g.batch();
    batch.record("event.json", serde_json::to_string_pretty(&ev)?.as_bytes());
    for (name, bytes) in &r.attach {
        batch.text("event.json#attachment", name);
        batch.record(name, bytes);
    }
    batch.done("journal step")
}

fn append_held(repo: &Repo, session: &str, agent: &str, r: Rec, snap: Option<SnapshotSource>) -> Result<Event> {
    check_step(repo, session, agent, &r)?;
    let cfg = &repo.config.journal;
    let refname = jref(session);
    // a ready tree is resolved first: a bad name leaves the journal as it is
    let ready = match &snap {
        Some(SnapshotSource::Tree(name)) => Some(resolve_tree(repo, name)?),
        _ => None,
    };
    if let Some((tree, _)) = &ready {
        repo.check_tree(tree, "snapshot")?;
    }
    let (dir, git_dir) = match &snap {
        Some(SnapshotSource::Dir(s)) if s.dir != repo.root => {
            let gd = worktree_git_dir(s.dir).ok_or_else(|| {
                Error::new(USAGE, "not_a_worktree", format!("{} is not a git worktree", s.dir.display()))
            })?;
            (s.dir.to_path_buf(), gd)
        }
        _ => (repo.root.clone(), repo.git_dir.clone()),
    };
    let at = repo.git.at(&dir);
    let with_head = ready.is_none();
    // the refs and loose objects are read from the files when they can be (no git process); else with git
    let common = if dir == repo.root { Some(repo.common_dir.clone()) } else { same_common_dir(&git_dir, repo) };
    let files = match (&repo.odb, &common) {
        (Some(_), Some(common)) if !git_reads_forced() => crate::git::Files::new(&git_dir, common, repo.git.envs()),
        _ => None,
    };
    // (journal tip, its event, the worktree's HEAD, HEAD's tree when it was read); a ready tree reads no HEAD
    type Tip = (Option<String>, Option<Event>, Option<String>, Option<Option<String>>);
    // (journal tip, its event.json, HEAD)
    type Read = (Option<String>, Option<Vec<u8>>, Option<String>);
    let from_files = || -> Option<Read> {
        let f = files.as_ref()?;
        let tip = f.ref_id(&refname)?;
        let ev = match &tip {
            Some(c) => match f.tree_blob(&f.commit_tree(c)?, "event.json")? {
                Some(blob) => Some(f.object(&blob, "blob")?),
                None => None,
            },
            None => None,
        };
        let head = if with_head { f.ref_id("HEAD")? } else { None };
        Some((tip, ev, head))
    };
    let read_tip = || -> Result<Tip> {
        let (tip, ev, head, head_tree) = match from_files() {
            Some((tip, ev, head)) => (tip, ev, head, None),
            None => {
                let mut specs = vec![refname.clone(), format!("{refname}:event.json")];
                if with_head {
                    specs.extend(["HEAD".to_string(), "HEAD^{tree}".to_string()]);
                }
                let got = at.read_many_ids(&specs)?;
                let id = |i: usize| got.get(i).cloned().flatten().map(|(id, _)| id);
                let ev = got.get(1).cloned().flatten().map(|(_, b)| b);
                (id(0), ev, id(2), Some(id(3)))
            }
        };
        let ev = ev.and_then(|b| serde_json::from_slice::<Event>(&b).ok());
        if let (Some(e), Some(t)) = (&ev, &tip) {
            crate::util::check_format("journal event", t, e.format, FORMAT)?; // never append onto a newer format
        }
        Ok((tip, ev, head, head_tree))
    };
    let (mut tip, mut tip_ev, head, head_tree) = read_tip()?;
    // HEAD's tree, read only when "changed" needs it (no snapshot before in this journal, or a step without one)
    let head_tree = || -> Result<Option<String>> {
        let (Some(h), Some(f)) = (&head, &files) else { return Ok(head_tree.clone().flatten()) };
        if let Some(t) = f.commit_tree(h) {
            return Ok(Some(t));
        }
        // a packed commit (a clone, after gc): git reads it, and as a commit's tree never changes, the last one
        // read is kept for the next steps
        let known = git_dir.join("spruce").join("head-tree");
        let cached = std::fs::read_to_string(&known).ok();
        if let Some(t) = cached.as_deref().and_then(|c| c.trim_end().strip_prefix(h.as_str())?.strip_prefix(' ')) {
            return Ok(Some(t.to_string()));
        }
        let t = match &head_tree {
            Some(t) => t.clone(),
            None => at.read_many_ids(&[format!("{h}^{{tree}}")])?.into_iter().next().flatten().map(|(id, _)| id),
        };
        if let Some(t) = &t {
            let _ = write_atomic(&known, format!("{h} {t}\n").as_bytes());
        }
        Ok(t)
    };
    // the tree, the snapshot's parents and the tree "changed" compares with when there is no previous one
    let (tree, parents, base_tree) = match (&snap, &ready) {
        (None, _) => (None, vec![], None),
        (Some(_), Some((tree, parent))) => {
            let base = parent.as_ref().and_then(|p| repo.git.run(&["rev-parse", &format!("{p}^{{tree}}")]).ok());
            (Some(tree.clone()), parent.iter().cloned().collect(), base)
        }
        (Some(SnapshotSource::Dir(s)), None) => {
            let tree = snapshot_tree(repo, &dir, &git_dir, s.exclude)?;
            let base = if tip_ev.as_ref().is_some_and(|e| e.tree.is_some()) { None } else { head_tree()? };
            (Some(tree), head.iter().cloned().collect(), base)
        }
        (Some(SnapshotSource::Tree(_)), None) => unreachable!("a ready tree is resolved above"),
    };
    // snapshot: reuse the previous one when nothing changed
    let (snapshot, changed) = match &tree {
        None => (None, false),
        Some(tree) => {
            let prev_tree = tip_ev.as_ref().and_then(|e| e.tree.clone()).or(base_tree);
            match tip_ev.as_ref().filter(|e| e.tree.as_deref() == Some(tree.as_str())).and_then(|e| e.snapshot.clone())
            {
                Some(same) => (Some(same), false),
                None => {
                    let c = repo.write_commit(tree, &parents, "spruce snapshot")?;
                    (Some(c), prev_tree.as_deref() != Some(tree.as_str()))
                }
            }
        }
    };
    let mut data = r.data;
    if matches!(r.kind.as_str(), "tool" | "tool.call") {
        let max = cfg.max_output_bytes;
        walk_strings(&mut data, &|s| truncate(s, max));
    }
    let redactor = if cfg.redact { Some(crate::redact::Redactor::new(&cfg.redact_patterns)?) } else { None };
    let mut summary = r.summary;
    let mut attach = r.attach;
    if let Some(red) = &redactor {
        red.redact_value(&mut data);
        summary = red.redact(&summary);
        // attachments (the full transcript) go through the same rules when they are text
        for (_, bytes) in attach.iter_mut() {
            if let Ok(text) = std::str::from_utf8(bytes) {
                *bytes = red.redact(text).into_bytes();
            }
        }
    }
    let mut attached = vec![];
    for (name, bytes) in attach {
        repo.check_record(&name, &bytes, "")?;
        attached.push((name, repo.write_blob(&bytes)?));
    }
    // a ready tree belongs to no worktree: only the step names its branch
    let branch = if ready.is_some() { r.branch.clone() } else { r.branch.clone().or_else(|| head_branch(&git_dir)) };
    let time = r.time.unwrap_or_else(now);
    for attempt in 0..200u64 {
        let ev = Event {
            format: FORMAT,
            seq: tip_ev.as_ref().map_or(1, |e| e.seq + 1),
            time: time.clone(),
            session: session.into(),
            agent: agent.into(),
            branch: branch.clone(),
            kind: r.kind.clone(),
            summary: one_line(&summary, 120),
            data: data.clone(),
            snapshot: snapshot.clone(),
            tree: tree.clone(),
            changed,
            keep: r.keep || tip_ev.as_ref().is_some_and(|e| e.keep),
        };
        let text = serde_json::to_string_pretty(&ev)?;
        repo.check_record("event.json", text.as_bytes(), &format!("{}: {}", ev.kind, ev.summary))?;
        let mut entries = vec![("event.json".to_string(), repo.write_blob(text.as_bytes())?)];
        entries.extend(attached.iter().cloned());
        let t = repo.write_tree(&entries)?;
        let mut parents: Vec<String> = tip.iter().cloned().collect();
        parents.extend(snapshot.iter().cloned());
        let c = repo.write_commit(&t, &parents, &format!("{}: {}", ev.kind, ev.summary))?;
        match update_ref(repo, files.as_ref(), &refname, &c, tip.as_deref()) {
            Ok(_) => return Ok(ev),
            Err(e) => {
                let (now_tip, now_ev, _, _) = read_tip()?;
                if now_tip == tip {
                    return Err(e); // not a race: something else is wrong
                }
                (tip, tip_ev) = (now_tip, now_ev);
                // back off a little, more each time, so that many writers spread out
                std::thread::sleep(Duration::from_micros(200 * (attempt + 1).min(25)));
            }
        }
    }
    Err(Error::new(LOCKED, "busy", format!("journal {session} keeps moving; try again")))
}

/// Move the journal ref from `old` (`None`: it must not exist) to `new`, as `git update-ref -m "spruce journal"`
/// would: by the ref files in this process when they allow it (see `Files::update_ref`), else with git.
fn update_ref(
    repo: &Repo,
    files: Option<&crate::git::Files>,
    refname: &str,
    new: &str,
    old: Option<&str>,
) -> Result<()> {
    const MSG: &str = "spruce journal";
    if let Some(g) = &repo.guard {
        g.release_held()?;
    }
    if let Some(f) = files
        && !git_reads_forced()
        && let Some(done) = f.update_ref(&repo.git, refname, new, old, MSG)
    {
        return done;
    }
    repo.git.run(&["update-ref", "-m", MSG, refname, new, old.unwrap_or("")]).map(|_| ())
}

/// All events of a session, oldest first, with their commit ids.
/// Reads the full journal, or the metadata copy (`journal.push = "metadata"`) when that is all there is
/// or when it is further along.
pub fn read_events(repo: &Repo, session: &str) -> Result<Vec<(String, Event)>> {
    Ok(events(repo, session)?.as_ref().clone())
}

/// A session's events, shared: one read of both journal tips (full and metadata copy, as in `session_ref`), then
/// memory when the journal did not change.
pub fn events(repo: &Repo, session: &str) -> Result<Events> {
    let meta = crate::journal_sync::META_PREFIX;
    let refs = [format!("{PREFIX}{session}"), format!("{meta}{session}")];
    let tips: Vec<Option<(String, Event)>> = repo
        .git
        .read_many_ids(&refs.iter().map(|r| format!("{r}:event.json")).collect::<Vec<_>>())?
        .into_iter()
        .map(|t| t.and_then(|(id, b)| serde_json::from_slice::<Event>(&b).ok().map(|e| (id, e))))
        .collect();
    let pick = match (&tips[0], &tips[1]) {
        (Some((_, f)), Some((_, m))) if m.seq > f.seq => 1,
        (None, Some(_)) => 1,
        (Some(_), _) => 0,
        (None, None) => return Ok(Arc::new(vec![])),
    };
    let (blob, tip) = tips[pick].as_ref().expect("picked");
    cached_events(repo, &refs[pick], blob, tip)
}

/// All events behind a journal ref (full or metadata), oldest first.
pub fn read_events_at(repo: &Repo, refname: &str) -> Result<Vec<(String, Event)>> {
    if refname.contains("..") {
        return read_events_uncached(repo, refname);
    }
    let tip = repo.git.read_many_ids(&[format!("{refname}:event.json")])?.into_iter().next().flatten();
    let Some((blob, tip)) = tip.and_then(|(id, b)| serde_json::from_slice::<Event>(&b).ok().map(|e| (id, e))) else {
        return Ok(vec![]);
    };
    Ok(cached_events(repo, refname, &blob, &tip)?.as_ref().clone())
}

/// Shared events of one journal.
pub type Events = Arc<Vec<(String, Event)>>;

/// Every session's events, newest session first, from one `for-each-ref` and one read of all tips; journals this
/// process has read before and that did not change come from memory, grown ones are read from where they were.
pub fn all_events(repo: &Repo) -> Result<Vec<(String, Events)>> {
    all_events_where(repo, |_, _| true)
}

/// `all_events` for the sessions `keep(session, tip event)` accepts; the others are not read.
pub fn all_events_where(repo: &Repo, keep: impl Fn(&str, &Event) -> bool) -> Result<Vec<(String, Events)>> {
    let meta = crate::journal_sync::META_PREFIX;
    let out = repo.git.run(&["for-each-ref", "--format=%(refname)", PREFIX, meta])?;
    let refs: Vec<&str> = out.lines().filter(|l| !l.is_empty()).collect();
    let specs: Vec<String> = refs.iter().map(|r| format!("{r}:event.json")).collect();
    let tips = repo.git.read_many_ids(&specs)?;
    // as in session_ref: the metadata copy wins only when it is ahead of the full journal
    // session → (ref, tip blob id, tip event, is the metadata copy)
    type Tip<'a> = (&'a str, String, Event, bool);
    let mut best: std::collections::BTreeMap<String, Tip> = Default::default();
    for (r, t) in refs.iter().zip(tips) {
        let Some((blob, e)) = t.and_then(|(id, b)| serde_json::from_slice::<Event>(&b).ok().map(|e| (id, e))) else {
            continue;
        };
        let is_meta = r.starts_with(meta);
        let s = r.strip_prefix(PREFIX).or_else(|| r.strip_prefix(meta)).unwrap_or(r).to_string();
        let better = match best.get(&s) {
            None => true,
            Some((_, _, old, old_meta)) => {
                if is_meta {
                    e.seq > old.seq
                } else {
                    *old_meta && e.seq >= old.seq
                }
            }
        };
        if better {
            best.insert(s, (r, blob, e, is_meta));
        }
    }
    let mut rows: Vec<(String, Tip)> = best.into_iter().filter(|(s, (_, _, e, _))| keep(s, e)).collect();
    rows.sort_by(|a, b| b.1.2.time.cmp(&a.1.2.time));
    rows.into_iter().map(|(s, (r, blob, e, _))| Ok((s, cached_events(repo, r, &blob, &e)?))).collect()
}

/// A journal's events by its tip: a journal only grows, and its tip event's blob id names its whole content (the
/// event carries its seq, time and session). Long-lived readers (the viewer) re-read the same journals on every page.
fn cached_events(repo: &Repo, refname: &str, tip_blob: &str, tip: &Event) -> Result<Events> {
    let key = (repo.common_dir.clone(), refname.to_string());
    let known = events_cache().lock().ok().and_then(|c| c.get(&key).cloned());
    let evs = match known {
        Some((blob, evs)) if blob == tip_blob => return Ok(evs),
        Some((_, old)) if old.last().is_some_and(|(_, e)| e.seq < tip.seq) => {
            let (last_commit, last) = old.last().expect("checked");
            let new = read_events_uncached(repo, &format!("{last_commit}..{refname}"))?;
            // a rewritten journal (seq gap or overlap) is read again from scratch
            let continues = new.first().is_some_and(|(_, e)| e.seq == last.seq + 1)
                && new.last().is_some_and(|(_, e)| e.seq == tip.seq);
            if continues {
                let mut all = old.as_ref().clone();
                all.extend(new);
                all
            } else {
                read_events_uncached(repo, refname)?
            }
        }
        _ => read_events_uncached(repo, refname)?,
    };
    let evs = Arc::new(evs);
    if let Ok(mut c) = events_cache().lock() {
        // bounded: forget everything when it grows past what a viewer needs
        if c.len() >= 512 {
            c.clear();
        }
        c.insert(key, (tip_blob.to_string(), evs.clone()));
    }
    Ok(evs)
}

type EventsCache = std::collections::HashMap<(PathBuf, String), (String, Events)>;

/// Journals already read in this process: (common git dir, ref) → (tip event blob id, events).
fn events_cache() -> &'static std::sync::Mutex<EventsCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<EventsCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn read_events_uncached(repo: &Repo, refname: &str) -> Result<Vec<(String, Event)>> {
    // the chain of events is exactly `seq` long: stop there instead of walking on from the first event's snapshot
    // parent into the code history
    // `refname` may be a range `from..to` (only the events after `from`)
    let (from, to) = match refname.split_once("..") {
        Some((a, b)) => (Some(a), b),
        None => (None, refname),
    };
    let mut specs = vec![format!("{to}:event.json")];
    specs.extend(from.map(|f| format!("{f}:event.json")));
    let seqs: Vec<Option<u64>> = repo
        .git
        .read_many(&specs)?
        .into_iter()
        .map(|b| b.and_then(|b| serde_json::from_slice::<Event>(&b).ok()).map(|e| e.seq))
        .collect();
    let Some(seq) = seqs.first().copied().flatten() else { return Ok(vec![]) };
    let count = seq.saturating_sub(seqs.get(1).copied().flatten().unwrap_or(0));
    if count == 0 {
        return Ok(vec![]);
    }
    let n = format!("--max-count={count}");
    let list = repo.git.run(&["rev-list", "--first-parent", "--reverse", &n, refname])?;
    let commits: Vec<String> = list.lines().filter(|l| !l.is_empty()).map(String::from).collect();
    let specs: Vec<String> = commits.iter().map(|c| format!("{c}:event.json")).collect();
    let blobs = repo.git.read_many(&specs)?;
    let evs: Vec<(String, Event)> = commits
        .into_iter()
        .zip(blobs)
        .filter_map(|(c, b)| b.and_then(|b| serde_json::from_slice::<Event>(&b).ok()).map(|e| (c, e)))
        .collect();
    if let Some((c, e)) = evs.iter().find(|(_, e)| e.format > FORMAT) {
        crate::util::check_format("journal event", c, e.format, FORMAT)?;
    }
    Ok(evs)
}

/// (session, tip event), newest first. Full journals and metadata copies; a session in both counts once.
pub fn sessions(repo: &Repo) -> Result<Vec<(String, Event)>> {
    let meta = crate::journal_sync::META_PREFIX;
    let out = repo.git.run(&["for-each-ref", "--format=%(refname)\t%(objectname)", PREFIX, meta])?;
    let rows: Vec<(String, String)> = out
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(r, c)| (r.strip_prefix(PREFIX).or_else(|| r.strip_prefix(meta)).unwrap_or(r).to_string(), c.to_string()))
        .collect();
    let specs: Vec<String> = rows.iter().map(|(_, c)| format!("{c}:event.json")).collect();
    let blobs = repo.git.read_many(&specs)?;
    let mut best: std::collections::BTreeMap<String, Event> = Default::default();
    for ((s, _), b) in rows.into_iter().zip(blobs) {
        let Some(e) = b.and_then(|b| serde_json::from_slice::<Event>(&b).ok()) else { continue };
        if best.get(&s).is_none_or(|old| e.seq > old.seq) {
            best.insert(s, e);
        }
    }
    let mut res: Vec<(String, Event)> = best.into_iter().collect();
    res.sort_by(|a, b| b.1.time.cmp(&a.1.time));
    Ok(res)
}

pub fn sessions_for_branch(repo: &Repo, branch: &str) -> Result<Vec<String>> {
    Ok(all_events(repo)?
        .into_iter()
        .filter(|(_, evs)| evs.iter().any(|(_, e)| e.branch.as_deref() == Some(branch)))
        .map(|(s, _)| s)
        .collect())
}

pub fn resolve_session(repo: &Repo, given: Option<String>) -> Result<String> {
    let all = sessions(repo)?;
    if let Some(g) = given {
        let hits: Vec<&String> = all.iter().map(|(s, _)| s).filter(|s| s.starts_with(&g)).collect();
        return match hits.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(Error::new(USAGE, "unknown_session", format!("no journal session '{g}'"))
                .next("spruce journal sessions")),
            _ => Err(Error::new(USAGE, "ambiguous_session", format!("'{g}' matches several sessions"))),
        };
    }
    let cur = repo.current_branch();
    all.iter()
        .find(|(_, e)| cur.is_some() && e.branch == cur)
        .or_else(|| all.first())
        .map(|(s, _)| s.clone())
        .ok_or_else(|| Error::new(USAGE, "no_journal", "no journal yet").next("spruce agent install <agent>"))
}

/// Push journals as `journal.push` says (all | metadata | none); never forced.
pub fn push_journals(repo: &Repo) -> Value {
    crate::journal_sync::push(repo)
}

/// [`push_journals`]; safe mode refusing it is an error, as every caller that reports to a person or an agent needs.
pub fn try_push_journals(repo: &Repo) -> Result<Value> {
    crate::journal_sync::try_push(repo)
}

fn event_line(e: &Event) -> String {
    let t = e.time.get(11..19).unwrap_or(&e.time);
    format!("{:>4}  {t}  {:<14} {} {}", e.seq, e.kind, if e.changed { "●" } else { " " }, e.summary)
}

pub fn brief(e: &Event) -> Value {
    json!({ "seq": e.seq, "time": e.time, "type": e.kind, "summary": e.summary, "branch": e.branch,
            "changed": e.changed, "snapshot": e.snapshot, "keep": e.keep })
}

pub fn list_cmd(repo: &Repo, session: Option<String>, n: Option<usize>) -> Result<Out> {
    let s = resolve_session(repo, session)?;
    let evs = read_events(repo, &s)?;
    let skip = n.map(|n| evs.len().saturating_sub(n)).unwrap_or(0);
    let shown: Vec<&Event> = evs.iter().skip(skip).map(|(_, e)| e).collect();
    let keep = evs.last().is_some_and(|(_, e)| e.keep);
    let mut human = format!("session {s}{}\n", if keep { "  (kept)" } else { "" });
    for e in &shown {
        human.push_str(&event_line(e));
        human.push('\n');
    }
    Ok(Out::new(
        human,
        json!({ "session": s, "keep": keep, "events": shown.iter().map(|e| brief(e)).collect::<Vec<_>>() }),
    )
    .next("spruce journal show <N>")
    .next("spruce journal diff <N>")
    .next("spruce restore --step <N>"))
}

pub fn sessions_cmd(repo: &Repo) -> Result<Out> {
    let all = sessions(repo)?;
    let mut human = String::new();
    for (s, e) in &all {
        human.push_str(&format!(
            "{s}  {:<24} {:>4} steps  {}  {}{}\n",
            e.branch.clone().unwrap_or_else(|| "-".into()),
            e.seq,
            e.time,
            e.agent,
            if e.keep { "  (kept)" } else { "" }
        ));
    }
    if all.is_empty() {
        human = "no journal sessions".into();
    }
    let rows: Vec<Value> = all
        .iter()
        .map(|(s, e)| {
            json!({ "session": s, "branch": e.branch, "steps": e.seq, "last": e.time, "agent": e.agent, "keep": e.keep })
        })
        .collect();
    Ok(Out::new(human, json!({ "sessions": rows })))
}

fn find_step(evs: &[(String, Event)], step: u64) -> Result<usize> {
    evs.iter()
        .position(|(_, e)| e.seq == step)
        .ok_or_else(|| Error::new(USAGE, "unknown_step", format!("no step {step}")))
}

pub fn show_cmd(repo: &Repo, step: u64, session: Option<String>) -> Result<Out> {
    let s = resolve_session(repo, session)?;
    let evs = read_events(repo, &s)?;
    let (c, e) = &evs[find_step(&evs, step)?];
    let v = serde_json::to_value(e)?;
    Ok(Out::new(serde_json::to_string_pretty(&v)?, json!({ "commit": c, "event": v }))
        .next(format!("spruce journal diff {step}")))
}

/// What one step changed in the working tree: the snapshots it is between and the patch (or `--stat`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepDiff {
    /// None: the step has no snapshot, or it is the first snapshot of the repository.
    pub from: Option<String>,
    pub to: Option<String>,
    pub diff: String,
}

pub fn step_diff(repo: &Repo, session: &str, step: u64, stat: bool) -> Result<StepDiff> {
    let evs = read_events(repo, session)?;
    let i = find_step(&evs, step)?;
    let Some(snap) = evs[i].1.snapshot.clone() else {
        return Ok(StepDiff { from: None, to: None, diff: String::new() });
    };
    let prev =
        evs[..i].iter().rev().find_map(|(_, e)| e.snapshot.clone()).or_else(|| repo.git.rev(&format!("{snap}^")));
    let Some(prev) = prev else {
        return Ok(StepDiff { from: None, to: Some(snap), diff: String::new() });
    };
    let mut args = vec!["diff"];
    if stat {
        args.push("--stat");
    }
    args.push(&prev);
    args.push(&snap);
    let diff = repo.git.run(&args)?;
    Ok(StepDiff { from: Some(prev), to: Some(snap), diff })
}

pub fn diff_cmd(repo: &Repo, step: u64, session: Option<String>, stat: bool) -> Result<Out> {
    let s = resolve_session(repo, session)?;
    let d = step_diff(repo, &s, step, stat)?;
    let (Some(from), Some(to)) = (&d.from, &d.to) else {
        let why = if d.to.is_none() { "this step has no snapshot" } else { "first snapshot of the repository" };
        return Ok(Out::new(why, json!({ "diff": "" })));
    };
    let human = if d.diff.is_empty() { "no changes in this step".to_string() } else { d.diff.clone() };
    Ok(Out::new(human, json!({ "from": from, "to": to, "diff": d.diff })))
}

/// `spruce journal record` without a step file: `r` is the event to record (kind, summary, data, snapshot, keep).
pub fn record_cmd(repo: &Repo, session: Option<String>, agent: String, r: Rec) -> Result<Out> {
    let session = session
        .map(|s| sanitize_session(&s))
        .ok_or_else(|| Error::new(USAGE, "no_session", "pass --session or set SPRUCE_SESSION"))?;
    let e = record(repo, &session, &agent, r)?;
    Ok(Out::new(format!("recorded step {} in {session}", e.seq), json!({ "event": brief(&e) })))
}

/// The result of rolling the working tree back to a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Restored {
    pub session: String,
    /// The step whose snapshot the tree now matches (the last one with a snapshot at or before the asked step).
    pub step: u64,
    pub snapshot: String,
    /// The step recorded first with the tree as it was before: restore it to undo.
    pub undo_step: u64,
    /// What was rolled back, relative to the worktree root; empty: the whole tree.
    pub paths: Vec<String>,
}

/// `spruce restore --step N [PATH...]`: the whole working tree, or only `paths` (relative to the current directory).
pub fn restore_step(repo: &Repo, step: u64, session: Option<String>, paths: &[String]) -> Result<Out> {
    let s = resolve_session(repo, session)?;
    let r = restore_to(repo, &s, step, paths)?;
    let what = if r.paths.is_empty() { "working tree".to_string() } else { r.paths.join(" ") };
    Ok(Out::new(
        format!("{what} restored to step {} ({}) of {s}", r.step, short(&r.snapshot)),
        json!({ "session": s, "step": r.step, "snapshot": r.snapshot, "undo_step": r.undo_step, "paths": r.paths }),
    )
    .next(format!("spruce restore --step {}   # undo", r.undo_step))
    .next("spruce commit"))
}

/// A path given relative to the current directory, made relative to the worktree root (lexically: it need not
/// exist). Refused when it leads outside the worktree.
fn root_relative(repo: &Repo, p: &str) -> Result<String> {
    use std::path::Component;
    let abs = if Path::new(p).is_absolute() { PathBuf::from(p) } else { repo.cwd.join(p) };
    let mut parts: Vec<String> = vec![];
    for c in abs.strip_prefix(&repo.root).unwrap_or(&abs).components() {
        match c {
            Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
            Component::ParentDir if parts.pop().is_some() => {}
            Component::CurDir => {}
            _ => return Err(Error::new(USAGE, "outside_worktree", format!("{p} is outside the worktree"))),
        }
    }
    Ok(if parts.is_empty() { ".".into() } else { parts.join("/") })
}

/// Roll the working tree back to the snapshot of `step`, after recording the current tree as a step. With
/// `paths` (relative to the current directory), only they are rolled back, exactly: files under them that the
/// snapshot does not have are removed (ignored files are left alone), everything else stays as it is.
pub fn restore_to(repo: &Repo, s: &str, step: u64, paths: &[String]) -> Result<Restored> {
    let paths: Vec<String> = paths.iter().map(|p| root_relative(repo, p)).collect::<Result<_>>()?;
    if repo.merge_in_progress() {
        return Err(Error::new(USAGE, "merge_in_progress", "finish or abort the pull first"));
    }
    let evs = read_events(repo, s)?;
    let target = evs
        .iter()
        .rev()
        .map(|(_, e)| e)
        .find(|e| e.seq <= step && e.snapshot.is_some())
        .ok_or_else(|| Error::new(USAGE, "no_snapshot", format!("no snapshot at or before step {step}")))?;
    let snap = target.snapshot.clone().expect("snapshot");
    let undo = record(
        repo,
        s,
        repo.opts.agent.as_deref().unwrap_or("user"),
        Rec::new(
            "restore",
            &format!("restore to step {}", target.seq),
            json!({ "to_step": target.seq, "snapshot": snap, "paths": paths }),
        )
        .snap(),
    )?;
    // staging first makes files the snapshot lacks known to git, so the restore removes them
    let specs: Vec<String> =
        if paths.is_empty() { vec![":/".into()] } else { paths.iter().map(|p| format!(":(top,literal){p}")).collect() };
    // `git add` refuses an ignored path named on its command line: those are left out of it (the restore still
    // takes them: a file of the snapshot or the index under them comes back, ignored files are left alone)
    let ignored = ignored_paths(repo, &paths)?;
    let add_specs: Vec<&String> = if paths.is_empty() {
        specs.iter().collect()
    } else {
        specs.iter().zip(&paths).filter(|(_, p)| !ignored.contains(*p)).map(|(s, _)| s).collect()
    };
    if paths.is_empty() || !add_specs.is_empty() {
        let mut add: Vec<String> = ["add", "-A", "--sparse", "--"].map(String::from).to_vec();
        add.extend(add_specs.into_iter().cloned());
        if repo.is_safe() {
            // only the names are needed: no content goes into the store
            add[1] = "-N".into();
            repo.git.vetted().run_owned(&add)?;
        } else {
            repo.git.run_owned(&add)?;
        }
    }
    // an ignored path that neither the snapshot nor the index has matches nothing (git would refuse it): there is
    // nothing to restore under it
    let g = repo.git.at(&repo.root);
    let has = |p: &String| {
        let spec = format!(":(top,literal){p}");
        let tree = g.run(&["ls-tree", "-r", "--name-only", &snap, "--", p]).unwrap_or_default();
        !tree.is_empty() || !g.run(&["ls-files", "--cached", "--", &spec]).unwrap_or_default().is_empty()
    };
    let restore_specs: Vec<String> = if paths.is_empty() {
        specs
    } else {
        specs.into_iter().zip(&paths).filter(|(_, p)| !ignored.contains(*p) || has(p)).map(|(s, _)| s).collect()
    };
    if !restore_specs.is_empty() {
        let mut restore: Vec<String> =
            vec!["restore".into(), format!("--source={snap}"), "--staged".into(), "--worktree".into(), "--".into()];
        restore.extend(restore_specs);
        repo.git.run_owned(&restore)?;
    }
    Ok(Restored { session: s.to_string(), step: target.seq, snapshot: snap, undo_step: undo.seq, paths })
}

/// Those of `paths` (relative to the worktree root) that `git check-ignore` reports as ignored.
fn ignored_paths(repo: &Repo, paths: &[String]) -> Result<std::collections::HashSet<String>> {
    if paths.is_empty() {
        return Ok(Default::default());
    }
    let input: Vec<u8> = paths.iter().flat_map(|p| p.bytes().chain([0])).collect();
    let args = ["check-ignore", "-z", "--stdin"];
    let out = repo.git.at(&repo.root).output(&args, Some(&input))?;
    // 0: some are ignored, 1: none is
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Err(crate::git::classify(&args, &out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).split('\0').filter(|p| !p.is_empty()).map(String::from).collect())
}

/// A real user prompt (older journals may hold harness-injected `<...>` turns as prompts).
pub fn is_user_prompt(e: &Event) -> bool {
    e.kind == "prompt" && !is_system_text(e.data["prompt"].as_str().unwrap_or(&e.summary))
}

/// Text an agent's harness injects into the conversation (`<task-notification>…`, `<system-reminder>…`), not a
/// person's words.
pub fn is_system_text(t: &str) -> bool {
    t.trim_start().starts_with('<')
}

/// Prompts of a session that led to work on `branch`. A prompt typed on main belongs to the branch
/// its turn went on to start (branches start lazily, at the first change).
pub fn prompts_of_branch(repo: &Repo, session: &str, branch: &str) -> Vec<Event> {
    let mut evs: Vec<Event> = read_events(repo, session).unwrap_or_default().into_iter().map(|(_, e)| e).collect();
    evs.sort_by_key(|e| (crate::util::ts_ms(&e.time), e.seq));
    let work = |e: &Event| e.branch.clone().filter(|b| *b != repo.main);
    let (mut out, mut pending) = (vec![], vec![]);
    for e in evs {
        if is_user_prompt(&e) {
            pending.clear();
            match work(&e) {
                Some(b) if b == branch => out.push(e),
                Some(_) => {}
                None => pending.push(e),
            }
        } else if let Some(b) = work(&e) {
            if b == branch {
                out.append(&mut pending);
            }
            pending.clear();
        }
    }
    out
}

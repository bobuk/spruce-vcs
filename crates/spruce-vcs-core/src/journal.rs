//! Agent journal: `refs/spruce/journal/<session>`, one commit per event.
//! Tree: event.json (+ attachments). Parents: [previous event, working-tree snapshot].
//!
//! That is `journal.mode = "normal"`; with `local` and `remote` the same events are kept elsewhere, chosen before
//! anything is written (see [`crate::journal_store`]). The functions here read every store: a session id may be
//! written `<source>:<session>`, and has to be when several sources have the session.

use crate::error::{Error, LOCKED, Result, USAGE};
use crate::journal_cache::{self as cache, Want};
use crate::journal_spool::{self as spool, Captured, Shot, StepId, StepOutcome, Stored, Tip, fault};
use crate::journal_store::{self as store, Store};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{now, short, truncate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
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
    /// The step's own id: the one its writer gave it ([`Repo::journal_accept`]) or a random one. No session has two
    /// steps with one id (`None`: an older spruce wrote it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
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
    /// The journal source the session belongs to since its first step (see [`crate::journal_store`]): what is still
    /// to come of it (a late reply in the transcript) goes there or nowhere.
    pub source: Option<String>,
}

fn state_path(repo: &Repo, session: &str) -> Result<PathBuf> {
    Ok(repo.spruce_dir()?.join(format!("journal-{}.json", store::split(session).1)))
}

/// This worktree has a state file of the session.
pub(crate) fn has_state(repo: &Repo, session: &str) -> bool {
    state_path(repo, session).is_ok_and(|p| p.exists())
}

/// The session's state in this worktree. For `<source>:<session>`, only when it is that source's.
pub fn load_state(repo: &Repo, session: &str) -> State {
    let st: State = state_path(repo, session)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    match (store::split(session).0, &st.source) {
        (Some(want), Some(has)) if want != has => State::default(),
        _ => st,
    }
}

/// [`sanitize_session`] of the session in `[<source>:]<session>`.
pub fn sanitize_id(id: &str) -> String {
    match store::split(id) {
        (Some(src), bare) => format!("{src}:{}", sanitize_session(bare)),
        (None, bare) => sanitize_session(bare),
    }
}

/// Before the first step of an agent's turn: the session may be recorded by the configuration as it is now, and it
/// belongs to that journal source from here on. Returns how to name it so that no other source is read by mistake.
/// An error says why nothing is recorded.
pub fn bind_session(repo: &Repo, session: &str) -> Result<String> {
    let (store, bare) = store::for_append(repo, session)?;
    let mut st = load_state(repo, &bare);
    if st.source.is_none() {
        st.source = Some(store.id().to_string());
        match save_state(repo, &bare, &st) {
            // the disk is full: the steps that are kept say where the session belongs
            Err(e) if e.slug == "io" => {}
            saved => saved?,
        }
    }
    Ok(if store.is_project() && store::only_project(repo) { bare } else { format!("{}:{bare}", store.id()) })
}

/// Whole or not at all, also when the process is killed. A [`Repo::completing`] handle leaves no state of a session that
/// has no steps (`unknown_session`): it would pass for a session that is still to get its first one.
pub fn save_state(repo: &Repo, session: &str, st: &State) -> Result<()> {
    let path = state_path(repo, session)?;
    let there = || repo.check_steps(session);
    there()?;
    write_atomic(&path, serde_json::to_string(st)?.as_bytes())?;
    // a prune deletes the steps first and the state files after that: either it finds this one, or its work shows here
    there().inspect_err(|_| {
        let _ = std::fs::remove_file(&path);
    })
}

fn walk_strings(v: &mut Value, f: &dyn Fn(&str) -> String) {
    crate::redact::walk_strings(v, f)
}

/// Tree of the working directory as it is now (tracked and untracked, honouring .gitignore), built in spruce's own
/// index: the user's index and branch are never touched.
pub fn working_tree(repo: &Repo, _session: &str) -> Result<String> {
    // its contents go where the journal goes now, whatever store the session is in
    let store = store::active(repo)?;
    let _writing = store.begin(repo)?;
    repo.holding(|| {
        let tree = snapshot_tree(repo, &store, &repo.root, &repo.git_dir, &[])?;
        store.release_held()?;
        Ok(tree)
    })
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
pub(crate) fn same_common_dir(git_dir: &Path, repo: &Repo) -> Option<PathBuf> {
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(t) => git_dir.join(t.trim_end_matches(['\n', '\r'])),
        Err(_) => git_dir.to_path_buf(),
    };
    let same = common.canonicalize().ok()? == repo.common_dir.canonicalize().ok()?;
    same.then(|| repo.common_dir.clone())
}

/// The branch checked out in a worktree, read from its `HEAD` file.
pub(crate) fn head_branch(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    head.trim().strip_prefix("ref: refs/heads/").map(String::from)
}

/// Write the tree of `dir` minus `exclude` (paths relative to its root). Uses a private index per worktree and
/// exclusion set (so excluded paths never get into it), copied for each call so that parallel writers don't
/// collide on its lock and the stat cache stays warm.
/// The objects go to `store`; each has its own index, whose entries say "this content is in the store".
pub(crate) fn snapshot_tree(
    repo: &Repo,
    store: &Store,
    dir: &Path,
    git_dir: &Path,
    exclude: &[String],
) -> Result<String> {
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
    let name = format!("{}{:016x}", store.index_prefix(), h.finish());
    let idx = sd.join(format!("{name}.index"));
    let tmp = sd.join(format!("{name}.{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    // in this process when nothing needs git (see `snapshot.rs`); else `git add` + `write-tree` as below, on the
    // same index file
    if !git_reads_forced()
        && same_common_dir(git_dir, repo).is_some()
        && let Some(odb) = store.odb().or(repo.odb.as_ref())
        && let Some(tree) = crate::snapshot::take(repo, odb, dir, git_dir, &idx, exclude, &caches, &rules)?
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
    // another store than the project's: what git writes goes to a folder of its own first
    let aside = store.staging(repo)?;
    let g = match &aside {
        Some(a) => a.git(&repo.git.at(dir)),
        None => repo.git.at(dir),
    };
    let g = g.with_env("GIT_INDEX_FILE", &tmp.to_string_lossy());
    // `--sparse`: files written outside the cone are in the snapshot too (and the copied index keeps those it
    // leaves out); excluded paths the index has keep its version
    let mut args: Vec<String> = ["add", "-A", "--sparse", "--", ":/"].map(String::from).to_vec();
    args.extend(exclude.iter().flat_map(|p| exclude_specs(p)));
    args.extend(caches.iter().map(|n| format!(":(top,exclude,glob)**/{n}/**")));
    let left_out = rules_leave_out(&g, &args[4..], &rules);
    args.extend(left_out.iter().flat_map(|p| exclude_specs(p)));
    let written = match &repo.guard {
        None => g.run_owned(&args).and_then(|_| match &aside {
            None => g.run(&["write-tree"]),
            // the index may name contents only the store has
            Some(_) => g.with_env("GIT_NO_LAZY_FETCH", "1").run(&["write-tree", "--missing-ok"]),
        }),
        Some(guard) => (|| {
            let mut batch = guard.batch();
            if let Some(odb) = store.odb() {
                batch.also_in(odb);
            }
            let q = crate::safe::quarantine::Quarantine::new(&g)?;
            let staged = crate::safe::stage::collect(&q, q.git(), dir, &args[4..], &mut batch)?;
            batch.done("snapshot")?;
            staged.import(&q)?;
            staged.write_tree(&q, &g.vetted(), aside.is_some(), "snapshot")
        })(),
    };
    // (the project's objects have it already)
    let res = written.and_then(|tree| store.import(repo, &g, &tree).map(|_| tree));
    match &res {
        Ok(_) if !sparse => match &repo.guard {
            // the index is kept for the next step: what it names must be in the store by then
            Some(g) => g.with_objects(&store.target(), tmp, idx)?,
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
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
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

/// [`record_step`], for those who need the event: a step that waits or was lost is an error (`journal_queued`,
/// `journal_skipped`).
pub fn record(repo: &Repo, session: &str, agent: &str, r: Rec) -> Result<Event> {
    record_step(repo, StepId::New, session, agent, r)?.event()
}

/// Record a step of the session, with a snapshot of the repository's worktree when `r` asks for one.
pub fn record_step(repo: &Repo, id: StepId, session: &str, agent: &str, r: Rec) -> Result<StepOutcome> {
    let snap = (r.snapshot && repo.config.journal.snapshots).then_some(SnapshotOf { dir: &repo.root, exclude: &[] });
    let done = append_step(repo, id, session, agent, r, snap.map(SnapshotSource::Dir))?;
    let taken = match &done {
        StepOutcome::Recorded(ev) => ev.snapshot.is_some().then(|| (ev.tree.clone(), ev.snapshot.clone())),
        StepOutcome::Queued(u) => u.shot.clone().map(|(tree, commit)| (Some(tree), commit)),
        StepOutcome::Skipped(_) => None,
    };
    if let Some((tree, commit)) = taken {
        // the hooks compare the working tree with the one at the prompt (lazy branch start)
        let session = store::split(session).1;
        let mut st = load_state(repo, session);
        st.last_tree = tree;
        st.last_snapshot = commit.or(st.last_snapshot);
        if session != crate::ops::throwaway::SESSION {
            st.source = store::active_id(repo);
        }
        match save_state(repo, session, &st) {
            // the step is kept: a note about it that is not does not undo that
            Err(e) if e.slug == "io" => {}
            saved => saved?,
        }
    }
    Ok(done)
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
pub(crate) fn resolve_tree(repo: &Repo, name: &str) -> Result<(String, Option<String>)> {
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
    append_step(repo, StepId::New, session, agent, r, snap)?.event()
}

/// The one way into every journal: the step is accepted first (kept as a file, see [`crate::journal_spool`]), then
/// published with those that wait before it. An error means the step was refused: by what the caller gave, the
/// configuration or safe mode.
pub fn append_step(
    repo: &Repo,
    id: StepId,
    session: &str,
    agent: &str,
    r: Rec,
    snap: Option<SnapshotSource>,
) -> Result<StepOutcome> {
    crate::journal_spool::append(repo, id, session, agent, r, snap)
}

/// Safe mode: what the caller gave for a step, before any of it is masked or cut, may be written.
pub(crate) fn check_step(repo: &Repo, session: &str, agent: &str, r: &Rec) -> Result<()> {
    let Some(g) = &repo.guard else { return Ok(()) };
    let ev = json!({ "session": session, "agent": agent, "branch": r.branch, "type": r.kind, "summary": r.summary,
                     "time": r.time, "data": r.data });
    let mut batch = g.batch();
    batch.record("event.json", serde_json::to_string_pretty(&ev)?.as_bytes());
    for (name, bytes) in &r.attach {
        batch.record_name(name.as_bytes());
        batch.record(name, bytes);
    }
    batch.done("journal step")
}

/// The files the refs and loose objects of `common` are read from when they can be (no git process); else git is asked.
fn files_of<'a>(repo: &Repo, git_dir: &'a Path, common: Option<&'a PathBuf>) -> Option<crate::git::Files<'a>> {
    let common = common.filter(|_| repo.odb.is_some() && !git_reads_forced())?;
    crate::git::Files::new(git_dir, common, repo.git.envs())
}

/// (journal tip, the worktree's HEAD, HEAD's tree when it was read)
type TipHead = (Tip, Option<String>, Option<Option<String>>);

/// The last event of a session in the project's refs, and with `head` the HEAD of the worktree `git` runs in.
fn read_tip(git: &crate::git::Git, files: Option<&crate::git::Files>, session: &str, head: bool) -> Result<TipHead> {
    let refname = jref(session);
    let from_files = || {
        let f = files?;
        let tip = f.ref_id(&refname)?;
        let ev = match &tip {
            Some(c) => match f.tree_blob(&f.commit_tree(c)?, "event.json")? {
                Some(blob) => Some(f.object(&blob, "blob")?),
                None => None,
            },
            None => None,
        };
        Some((tip, ev, if head { f.ref_id("HEAD")? } else { None }))
    };
    let (name, ev, head, head_tree) = match from_files() {
        Some((tip, ev, head)) => (tip, ev, head, None),
        None => {
            let mut specs = vec![refname.clone(), format!("{refname}:event.json")];
            if head {
                specs.extend(["HEAD".to_string(), "HEAD^{tree}".to_string()]);
            }
            let got = git.read_many_ids(&specs)?;
            let id = |i: usize| got.get(i).cloned().flatten().map(|(id, _)| id);
            let ev = got.get(1).cloned().flatten().map(|(_, b)| b);
            (id(0), ev, id(2), Some(id(3)))
        }
    };
    let event = ev.and_then(|b| serde_json::from_slice::<Event>(&b).ok());
    if let (Some(e), Some(t)) = (&event, &name) {
        crate::util::check_format("journal event", t, e.format, FORMAT)?; // never append onto a newer format
    }
    Ok((Tip { name, event }, head, head_tree))
}

/// The last event of a session in the project's journals.
pub(crate) fn project_tip(repo: &Repo, session: &str) -> Result<Tip> {
    let files = files_of(repo, &repo.git_dir, Some(&repo.common_dir));
    Ok(read_tip(&repo.git, files.as_ref(), session, false)?.0)
}

/// Take the snapshot of a step for the project's journal, and what else belongs to the moment. `ready`: a ready tree
/// resolved.
pub(crate) fn capture(
    repo: &Repo,
    store: &Store,
    session: &str,
    r: &Rec,
    snap: &Option<SnapshotSource>,
    ready: Option<(String, Option<String>)>,
) -> Result<Captured> {
    let (dir, git_dir) = place_of(repo, snap)?;
    let at = repo.git.at(&dir);
    let common = if dir == repo.root { Some(repo.common_dir.clone()) } else { same_common_dir(&git_dir, repo) };
    let files = files_of(repo, &git_dir, common.as_ref());
    // a ready tree reads no HEAD
    let (tip, head, head_tree) = read_tip(&at, files.as_ref(), session, ready.is_none())?;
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
    // a ready tree belongs to no worktree: only the step names its branch
    let branch = if ready.is_some() { r.branch.clone() } else { r.branch.clone().or_else(|| head_branch(&git_dir)) };
    // the tree, the commit it was taken on and the tree "changed" compares with when there is no snapshot before
    let (tree, base, base_tree) = match (snap, ready) {
        (None, _) => return Ok(Captured { shot: None, branch, tip, writing: None }),
        (Some(_), Some((tree, parent))) => {
            let base = parent.as_ref().and_then(|p| repo.git.run(&["rev-parse", &format!("{p}^{{tree}}")]).ok());
            (tree, parent, base)
        }
        (Some(SnapshotSource::Dir(s)), None) => {
            let tree = snapshot_tree(repo, store, &dir, &git_dir, s.exclude)?;
            let base = if tip.event.as_ref().is_some_and(|e| e.tree.is_some()) { None } else { head_tree()? };
            (tree, head.clone(), base)
        }
        (Some(SnapshotSource::Tree(_)), None) => unreachable!("a ready tree is resolved before"),
    };
    // the commit of the step before is used again when nothing changed
    let same = tip.event.as_ref().is_some_and(|e| e.snapshot.is_some() && e.tree.as_deref() == Some(tree.as_str()));
    let commit = if same { None } else { Some(store.write_snapshot(repo, &tree, base.as_deref())?) };
    Ok(Captured { shot: Some(Shot { tree, commit, base, base_tree }), branch, tip, writing: None })
}

/// Write an accepted step into the project's journal, after `tip`. Several writers may do so at once: the ref moves by
/// compare-and-swap, and one that lost the race rebuilds the event on the new tip and tries again.
pub(crate) fn publish(repo: &Repo, store: &Store, step: &Stored, mut tip: Tip) -> Result<Event> {
    let files = files_of(repo, &repo.git_dir, Some(&repo.common_dir));
    let refname = jref(&step.session);
    let mut attached = vec![];
    for (name, bytes) in &step.attach {
        repo.check_record(name, bytes, "")?;
        attached.push((name.clone(), repo.write_blob(bytes)?));
    }
    for attempt in 0..200u64 {
        step.check_there(&tip)?;
        let (snapshot, changed) = step.snapshot(repo, store, tip.event.as_ref())?;
        let ev = step.event(tip.event.as_ref(), snapshot, changed);
        let text = Stored::check_event(repo, &ev)?;
        let mut entries = vec![("event.json".to_string(), repo.write_blob(text.as_bytes())?)];
        entries.extend(attached.iter().cloned());
        let t = repo.write_tree(&entries)?;
        let mut parents: Vec<String> = tip.name.iter().cloned().collect();
        parents.extend(ev.snapshot.iter().cloned());
        let c = repo.write_commit(&t, &parents, &format!("{}: {}", ev.kind, ev.summary))?;
        fault("ref")?;
        match update_ref(repo, files.as_ref(), &refname, &c, tip.name.as_deref()) {
            Ok(_) => return Ok(ev),
            Err(e) => {
                let (now_tip, _, _) = read_tip(&repo.git, files.as_ref(), &step.session, false)?;
                if now_tip.name == tip.name {
                    return Err(e); // not a race: something else is wrong
                }
                if let Some(ev) = crate::journal_spool::already(repo, store, step, &now_tip)? {
                    return Ok(ev);
                }
                tip = now_tip;
                // back off a little, more each time, so that many writers spread out
                std::thread::sleep(Duration::from_micros(200 * (attempt + 1).min(25)));
            }
        }
    }
    Err(Error::new(LOCKED, "busy", format!("journal {} keeps moving; try again", step.session)))
}

/// The worktree a step is recorded for and its git directory: the snapshot's, else the repository's.
pub(crate) fn place_of(repo: &Repo, snap: &Option<SnapshotSource>) -> Result<(PathBuf, PathBuf)> {
    match snap {
        Some(SnapshotSource::Dir(s)) if s.dir != repo.root => {
            let gd = worktree_git_dir(s.dir).ok_or_else(|| {
                Error::new(USAGE, "not_a_worktree", format!("{} is not a git worktree", s.dir.display()))
            })?;
            Ok((s.dir.to_path_buf(), gd))
        }
        _ => Ok((repo.root.clone(), repo.git_dir.clone())),
    }
}

/// `r` as it may be written: tool outputs cut to `journal.max_output_bytes`, secrets masked (`journal.redact`).
pub(crate) fn masked(repo: &Repo, mut r: Rec) -> Result<Rec> {
    let cfg = &repo.config.journal;
    if matches!(r.kind.as_str(), "tool" | "tool.call") {
        let max = cfg.max_output_bytes;
        walk_strings(&mut r.data, &|s| truncate(s, max));
    }
    if cfg.redact {
        let red = crate::redact::Redactor::new(&cfg.redact_patterns)?;
        red.redact_value(&mut r.data);
        r.summary = red.redact(&r.summary);
        // attachments (the full transcript) go through the same rules when they are text
        for (_, bytes) in r.attach.iter_mut() {
            if let Ok(text) = std::str::from_utf8(bytes) {
                *bytes = red.redact(text).into_bytes();
            }
        }
    }
    Ok(r)
}

/// Move the journal ref from `old` (`None`: it must not exist) to `new`, as `git update-ref -m "spruce journal"`
/// would: by the ref files in this process when they allow it (see `Files::update_ref`), else with git.
pub(crate) fn update_ref(
    repo: &Repo,
    files: Option<&crate::git::Files>,
    refname: &str,
    new: &str,
    old: Option<&str>,
) -> Result<()> {
    const MSG: &str = "spruce journal";
    repo.git.release_held()?;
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
    let (store, bare) = store::locate(repo, session)?;
    store.events(repo, &bare)
}

/// [`events`] of a journal in the refs of `repo` itself.
pub(crate) fn git_events(repo: &Repo, session: &str) -> Result<Events> {
    let refs = [jref(session), format!("{}{session}", crate::journal_sync::META_PREFIX)];
    let mut tips = repo.git.revs(&[&refs[0], &refs[1]])?;
    let (full, copy) = (tips.remove(0), tips.remove(0));
    let (pick, commit, seq) = match (full, copy) {
        (None, None) => return Ok(Arc::new(vec![])),
        (Some(f), None) => (0, f, None),
        (None, Some(m)) => (1, m, None),
        (Some(f), Some(m)) => {
            let tips = repo.git.read_many(&[format!("{f}:event.json"), format!("{m}:event.json")])?;
            let seq = |i: usize| -> Option<u64> {
                serde_json::from_slice::<Event>(tips.get(i)?.as_deref()?).ok().map(|e| e.seq)
            };
            match (seq(0), seq(1)) {
                (Some(f), Some(n)) if n > f => (1, m, Some(n)),
                (None, Some(n)) => (1, m, Some(n)),
                (n, _) => (0, f, n),
            }
        }
    };
    let [refname, copy] = refs;
    read_one(repo, if pick == 0 { refname } else { copy }, commit, seq)
}

fn read_one(repo: &Repo, refname: String, commit: String, seq: Option<u64>) -> Result<Events> {
    cache::read(repo, &[Want { refname, commit, seq }]).remove(0)
}

/// All events behind a journal ref (full or metadata), oldest first.
pub fn read_events_at(repo: &Repo, refname: &str) -> Result<Vec<(String, Event)>> {
    if refname.contains("..") {
        return read_events_uncached(repo, refname);
    }
    let Some(commit) = repo.git.revs(&[refname])?.remove(0) else { return Ok(vec![]) };
    Ok(read_one(repo, refname.to_string(), commit, None)?.as_ref().clone())
}

/// Shared events of one journal.
pub type Events = Arc<Vec<(String, Event)>>;

/// Every session's events, newest session first, with a number of git processes that does not depend on theirs; journals
/// read before come from memory or `.git/spruce/journal-cache`, grown ones are read from where they were.
pub fn all_events(repo: &Repo) -> Result<Vec<(String, Events)>> {
    all_events_where(repo, |_, _| true)
}

/// `all_events` for the sessions `keep(session, tip event)` accepts; the others are not read.
pub fn all_events_where(repo: &Repo, keep: impl Fn(&str, &Event) -> bool) -> Result<Vec<(String, Events)>> {
    if store::only_project(repo) {
        return git_events_where(repo, &keep);
    }
    let mut all = store::listed(repo)?;
    all.retain(|l| keep(&l.name, &l.tip));
    // the sessions of each git database at once: (source, session) → events
    let mut read: HashMap<(String, String), Events> = HashMap::new();
    for from in store::all(repo) {
        let id = from.id().to_string();
        let ours: HashSet<&str> = all.iter().filter(|l| l.store.id() == id).map(|l| l.session.as_str()).collect();
        if let Some(j) = from.refs_repo(repo) {
            let evs = git_events_where(j, &|s, _| ours.contains(s))?;
            read.extend(evs.into_iter().map(|(s, evs)| ((id.clone(), s), evs)));
        }
    }
    all.into_iter()
        .map(|l| {
            let evs = match read.remove(&(l.store.id().to_string(), l.session.clone())) {
                Some(evs) => evs,
                None => l.store.events(repo, &l.session)?,
            };
            Ok((l.name, evs))
        })
        .collect()
}

/// [`all_events_where`] of the journals in the refs of `repo` itself.
pub(crate) fn git_events_where(repo: &Repo, keep: &dyn Fn(&str, &Event) -> bool) -> Result<Vec<(String, Events)>> {
    let meta = crate::journal_sync::META_PREFIX;
    let out = repo.git.run(&["for-each-ref", "--format=%(refname) %(objectname)", PREFIX, meta])?;
    let refs: Vec<(&str, &str)> = out.lines().filter_map(|l| l.split_once(' ')).collect();
    cache::forget_gone(repo, &refs.iter().map(|(r, _)| *r).collect());
    let specs: Vec<String> = refs.iter().map(|(_, c)| format!("{c}:event.json")).collect();
    let tips = repo.git.read_many(&specs)?;
    // as in session_ref: the metadata copy wins only when it is ahead of the full journal
    // session → (ref, tip commit, tip event, is the metadata copy)
    type Tip<'a> = (&'a str, &'a str, Event, bool);
    let mut best: std::collections::BTreeMap<String, Tip> = Default::default();
    for ((r, commit), t) in refs.iter().zip(tips) {
        let Some(e) = t.and_then(|b| serde_json::from_slice::<Event>(&b).ok()) else { continue };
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
            best.insert(s, (r, commit, e, is_meta));
        }
    }
    let mut rows: Vec<(String, Tip)> = best.into_iter().filter(|(s, (_, _, e, _))| keep(s, e)).collect();
    rows.sort_by(|a, b| b.1.2.time.cmp(&a.1.2.time));
    let wants: Vec<Want> = rows
        .iter()
        .map(|(_, (r, c, e, _))| Want { refname: r.to_string(), commit: c.to_string(), seq: Some(e.seq) })
        .collect();
    rows.into_iter().zip(cache::read(repo, &wants)).map(|((s, _), evs)| Ok((s, evs?))).collect()
}

/// Read a journal by itself, with git processes of its own.
pub(crate) fn read_events_uncached(repo: &Repo, refname: &str) -> Result<Vec<(String, Event)>> {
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

/// (session, tip event), newest first. Full journals and metadata copies; a session in both counts once. A session
/// id several journal sources have is `<source>:<session>` in each.
pub fn sessions(repo: &Repo) -> Result<Vec<(String, Event)>> {
    if store::only_project(repo) {
        return git_sessions(repo);
    }
    Ok(store::listed(repo)?.into_iter().map(|l| (l.name, l.tip)).collect())
}

/// [`sessions`] in the refs of `repo` itself.
pub(crate) fn git_sessions(repo: &Repo) -> Result<Vec<(String, Event)>> {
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
    Ok(sessions_on(&all_events(repo)?, branch))
}

/// [`sessions_for_branch`] among journals that are read already.
pub(crate) fn sessions_on(all: &[(String, Events)], branch: &str) -> Vec<String> {
    let on = |evs: &Events| evs.iter().any(|(_, e)| e.branch.as_deref() == Some(branch));
    all.iter().filter(|(_, evs)| on(evs)).map(|(s, _)| s.clone()).collect()
}

/// The session `given` names (an id or a beginning of one, with `<source>:` in front only in that source), as
/// [`sessions`] writes it; without one, the newest of the current branch, else the newest.
pub fn resolve_session(repo: &Repo, given: Option<String>) -> Result<String> {
    let mut all = store::listed(repo)?;
    let (source, want) = match &given {
        Some(g) => store::split(g),
        None => (None, ""),
    };
    if let Some(src) = source {
        let id = store::by_id(repo, src)?.id().to_string();
        all.retain(|l| l.store.id() == id);
    }
    if !want.is_empty() {
        let hits: Vec<&store::Listed> = all.iter().filter(|l| l.session.starts_with(want)).collect();
        return match hits.as_slice() {
            [one] => Ok(one.name.clone()),
            [] => {
                let given = given.as_deref().unwrap_or(want);
                let why = match crate::journal_summary::resolve(repo, given) {
                    Some((name, p)) => format!(
                        "the journal of session {name} was pruned ({}): only a summary of it is left, for `spruce \
                         usage` and `spruce why`",
                        p.when()
                    ),
                    None => format!("no journal session '{want}'"),
                };
                Err(Error::new(USAGE, "unknown_session", why).next("spruce journal sessions"))
            }
            // one id in several sources: naming the source settles it
            [a, rest @ ..] if rest.iter().all(|l| l.session == a.session) => {
                Err(store::ambiguous(&a.session, &hits.iter().map(|l| l.name.clone()).collect::<Vec<_>>()))
            }
            _ => Err(Error::new(USAGE, "ambiguous_session", format!("'{want}' matches several sessions"))),
        };
    }
    let all: Vec<(String, Event)> = all.into_iter().map(|l| (l.name, l.tip)).collect();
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
    let missing = spool::counts(repo);
    let s = match resolve_session(repo, session) {
        Ok(s) => s,
        // nothing is recorded, but there are steps to tell of
        Err(e) if e.slug == "no_journal" && missing.iter().any(|c| c.pending > 0 || c.skipped > 0) => {
            return Ok(Out::new(
                format!("no journal yet\n{}", spool::report(&missing, true)),
                json!({ "session": null, "source": null, "keep": false, "events": [], "unrecorded": missing }),
            )
            .next("spruce journal sources"));
        }
        Err(e) => return Err(e),
    };
    let source = store::source_of(repo, &s);
    let evs = read_events(repo, &s)?;
    let skip = n.map(|n| evs.len().saturating_sub(n)).unwrap_or(0);
    let shown: Vec<&Event> = evs.iter().skip(skip).map(|(_, e)| e).collect();
    let keep = evs.last().is_some_and(|(_, e)| e.keep);
    let from = if source == store::NORMAL { String::new() } else { format!("  [{source}]") };
    let mut human = format!("session {s}{from}{}\n", if keep { "  (kept)" } else { "" });
    for e in &shown {
        human.push_str(&event_line(e));
        human.push('\n');
    }
    human.push_str(&spool::report(&missing, true));
    Ok(Out::new(
        human,
        json!({ "session": s, "source": source, "keep": keep,
                "events": shown.iter().map(|e| brief(e)).collect::<Vec<_>>(), "unrecorded": missing }),
    )
    .next("spruce journal show <N>")
    .next("spruce journal diff <N>")
    .next("spruce restore --step <N>"))
}

pub fn sessions_cmd(repo: &Repo) -> Result<Out> {
    sessions_of_cmd(repo, None)
}

/// `spruce journal sessions`; with `source`, only of that journal source.
pub fn sessions_of_cmd(repo: &Repo, source: Option<&str>) -> Result<Out> {
    let only = source.map(|s| store::by_id(repo, s).map(|s| s.id().to_string())).transpose()?;
    let mut all = store::listed(repo)?;
    all.retain(|l| only.as_ref().is_none_or(|o| l.store.id() == o));
    let mut human = String::new();
    for l in &all {
        let (s, e) = (&l.name, &l.tip);
        human.push_str(&format!(
            "{s}  {:<24} {:>4} steps  {}  {}{}{}\n",
            e.branch.clone().unwrap_or_else(|| "-".into()),
            e.seq,
            e.time,
            e.agent,
            if l.store.is_project() { String::new() } else { format!("  [{}]", l.store.id()) },
            if e.keep { "  (kept)" } else { "" }
        ));
    }
    if all.is_empty() {
        human = "no journal sessions".into();
    }
    let rows: Vec<Value> = all
        .iter()
        .map(|l| {
            let e = &l.tip;
            json!({ "session": l.name, "source": l.store.id(), "branch": e.branch, "steps": e.seq, "last": e.time,
                    "agent": e.agent, "keep": e.keep })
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
    let source = store::source_of(repo, &s);
    Ok(Out::new(serde_json::to_string_pretty(&v)?, json!({ "commit": c, "source": source, "event": v }))
        .next(format!("spruce journal diff {step}")))
}

/// What one step changed in the working tree: the snapshots it is between and the patch (or `--stat`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepDiff {
    /// None: the step has no snapshot, or it is the first snapshot of the repository.
    pub from: Option<String>,
    pub to: Option<String>,
    pub diff: String,
    /// The journal source of the session ([`crate::journal_store`]).
    pub source: String,
}

pub fn step_diff(repo: &Repo, session: &str, step: u64, stat: bool) -> Result<StepDiff> {
    let (store, bare) = store::locate(repo, session)?;
    let source = store.id().to_string();
    let evs = store.events(repo, &bare)?;
    let i = find_step(&evs, step)?;
    let Some(snap) = evs[i].1.snapshot.clone() else {
        return Ok(StepDiff { from: None, to: None, diff: String::new(), source });
    };
    let before = evs[..i].iter().rev().find_map(|(_, e)| e.snapshot.clone());
    let needed: Vec<&str> = before.iter().map(String::as_str).chain([snap.as_str()]).collect();
    let view = store.view(repo, &needed)?;
    let prev = before.clone().or_else(|| store.base_commit(repo, &snap));
    let Some(prev) = prev else {
        return Ok(StepDiff { from: None, to: Some(snap), diff: String::new(), source });
    };
    let mut args = vec!["diff", "-M", "--no-color", "--no-ext-diff"];
    if stat {
        args.push("--stat");
    }
    args.push(&prev);
    args.push(&snap);
    let git = store::reading(&repo.git, &[&view]);
    let diff = git.run(&args)?;
    Ok(StepDiff { from: Some(prev), to: Some(snap), diff, source })
}

pub fn diff_cmd(repo: &Repo, step: u64, session: Option<String>, stat: bool) -> Result<Out> {
    let s = resolve_session(repo, session)?;
    let d = step_diff(repo, &s, step, stat)?;
    let source = &d.source;
    let (Some(from), Some(to)) = (&d.from, &d.to) else {
        let why = if d.to.is_none() { "this step has no snapshot" } else { "first snapshot of the repository" };
        return Ok(Out::new(why, json!({ "source": source, "diff": "" })));
    };
    let human = if d.diff.is_empty() { "no changes in this step".to_string() } else { d.diff.clone() };
    Ok(Out::new(human, json!({ "source": source, "from": from, "to": to, "diff": d.diff })))
}

/// `spruce journal record` without a step file: `r` is the event to record (kind, summary, data, snapshot, keep).
pub fn record_cmd(repo: &Repo, session: Option<String>, agent: String, r: Rec) -> Result<Out> {
    let session = session
        .map(|s| sanitize_id(&s))
        .ok_or_else(|| Error::new(USAGE, "no_session", "pass --session or set SPRUCE_SESSION"))?;
    outcome_out(repo, record_step(repo, StepId::New, &session, &agent, r)?)
}

/// What `spruce journal record` says of a step. One that waits or was lost does not fail the command: who records is
/// not to be stopped by a full disk.
pub fn outcome_out(repo: &Repo, done: StepOutcome) -> Result<Out> {
    let (what, u) = match done {
        StepOutcome::Recorded(e) => {
            return Ok(Out::new(
                format!("recorded step {} in {}", e.seq, e.session),
                json!({ "event": brief(&e), "source": store::active_id(repo), "outcome": "recorded", "id": e.id }),
            ));
        }
        StepOutcome::Queued(u) => ("queued", u),
        StepOutcome::Skipped(u) => ("skipped", u),
    };
    let human = match what {
        "queued" => format!("the step waits ({}): the next spruce command writes it", u.reason),
        _ => format!("the step was not kept ({})", u.reason),
    };
    Ok(Out::new(
        human,
        json!({ "event": null, "source": u.source, "outcome": what, "id": u.id, "reason": u.reason, "noted": u.noted }),
    )
    .next("spruce journal"))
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
    /// The session of `undo_step`: `session`, or a new one when `session` belongs to a journal source steps are not
    /// recorded in now.
    pub undo_session: String,
    /// The journal source `snapshot` came from.
    pub source: String,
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
        json!({ "session": s, "source": r.source, "step": r.step, "snapshot": r.snapshot, "undo_step": r.undo_step,
                "undo_session": r.undo_session, "paths": r.paths }),
    )
    .next(if r.undo_session == s {
        format!("spruce restore --step {}   # undo", r.undo_step)
    } else {
        format!("spruce restore --step {} --session {}   # undo", r.undo_step, r.undo_session)
    })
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
    let (store, bare) = store::locate(repo, s)?;
    let evs = store.events(repo, &bare)?;
    if !evs.is_empty() && evs.iter().all(|(_, e)| e.snapshot.is_none()) {
        return Err(no_snapshots(&bare));
    }
    let target = evs
        .iter()
        .rev()
        .map(|(_, e)| e)
        .find(|e| e.seq <= step && e.snapshot.is_some())
        .ok_or_else(|| Error::new(USAGE, "no_snapshot", format!("no snapshot at or before step {step}")))?;
    let snap = target.snapshot.clone().expect("snapshot");
    // read before the step is recorded: a snapshot that is not here changes nothing
    let view = store.view(repo, &[&snap])?;
    let into = continuation(repo, &store, &bare)?;
    let undo = record(
        repo,
        &into,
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
    // a snapshot kept outside the project's objects, or a working tree that must stay out of them: staged aside
    let aside = if store.is_project() && store::in_project(repo) {
        None
    } else {
        Some(crate::journal_private::AsideIndex::new(repo, &view)?)
    };
    let git = aside.as_ref().map(|a| &a.git).unwrap_or(&repo.git);
    let ignored = ignored_paths(repo, git, &paths)?;
    // nor one that is neither on disk nor in the index: only the snapshot has it
    let known = |p: &String, spec: &String| {
        repo.root.join(p).symlink_metadata().is_ok()
            || !git.run(&["ls-files", "--cached", "--", spec]).unwrap_or_default().is_empty()
    };
    let add_specs: Vec<&String> = if paths.is_empty() {
        specs.iter().collect()
    } else {
        specs.iter().zip(&paths).filter(|(s, p)| !ignored.contains(*p) && known(p, s)).map(|(s, _)| s).collect()
    };
    if paths.is_empty() || !add_specs.is_empty() {
        let mut add: Vec<String> = ["add", "-A", "--sparse", "--"].map(String::from).to_vec();
        add.extend(add_specs.into_iter().cloned());
        if repo.is_safe() {
            // only the names are needed: no content goes into the store
            add[1] = "-N".into();
            git.vetted().run_owned(&add)?;
        } else {
            git.run_owned(&add)?;
        }
    }
    // an ignored path that neither the snapshot nor the index has matches nothing (git would refuse it): there is
    // nothing to restore under it
    let g = git.at(&repo.root);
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
        git.run_owned(&restore)?;
    }
    if let Some(a) = &aside {
        a.settle(repo)?;
    }
    Ok(Restored {
        session: s.to_string(),
        step: target.seq,
        snapshot: snap,
        undo_step: undo.seq,
        undo_session: if undo.session == bare { s.to_string() } else { undo.session },
        source: store.id().to_string(),
        paths,
    })
}

/// A session without any snapshot: a metadata copy, or `journal.snapshots = false`.
pub(crate) fn no_snapshots(session: &str) -> Error {
    Error::new(
        USAGE,
        "no_snapshot",
        format!(
            "no step of {session} has a snapshot here: it was pushed as metadata only (journal.push = \"metadata\") or \
             recorded without snapshots"
        ),
    )
}

/// The session steps about `session` of `store` go to: itself, or a new one of the active source when steps are not
/// recorded in `store` now.
pub(crate) fn continuation(repo: &Repo, store: &Store, session: &str) -> Result<String> {
    let active = store::active(repo)?;
    if active.id() != store.id() {
        let t: String = now().chars().filter(char::is_ascii_digit).collect();
        return Ok(format!("restore-{t}-{}", crate::util::rand_hex(4)));
    }
    Ok(match store {
        Store::Project if store::only_project(repo) => session.to_string(),
        _ => format!("{}:{session}", store.id()),
    })
}

/// Those of `paths` (relative to the worktree root) that `git check-ignore` reports as ignored.
fn ignored_paths(repo: &Repo, git: &crate::git::Git, paths: &[String]) -> Result<std::collections::HashSet<String>> {
    if paths.is_empty() {
        return Ok(Default::default());
    }
    let input: Vec<u8> = paths.iter().flat_map(|p| p.bytes().chain([0])).collect();
    let args = ["check-ignore", "-z", "--stdin"];
    let out = git.at(&repo.root).output(&args, Some(&input))?;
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
    events(repo, session).map(|evs| prompts_in(repo, &evs, branch)).unwrap_or_default()
}

/// [`prompts_of_branch`] of a session whose events are read already.
pub(crate) fn prompts_in(repo: &Repo, events: &[(String, Event)], branch: &str) -> Vec<Event> {
    let mut evs: Vec<Event> = events.iter().map(|(_, e)| e.clone()).collect();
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

//! `spruce run`: a command in a throwaway worktree (decision d-0016). The worktree is detached at a commit (only
//! committed work: the dirty tree stays where it is), may take some paths from other revisions, gets the usual
//! preparation of a new worktree, and goes away when the command ends.
//!
//! The process that runs the command (the CLI) owns the worktree. While it lives, the worktree is locked with
//! `git worktree lock --reason "spruce run (pid N)"`: plain `git worktree remove` refuses it, and
//! `spruce worktree prune` skips it. A worktree whose process is gone (killed with SIGKILL, a crash) is removed by
//! the next prune. `--keep` unlocks it: then it is an ordinary detached worktree.

use super::worktree;
use crate::error::{Error, Result, USAGE};
use crate::journal::{self, Rec};
use crate::journal_store as store;
use crate::repo::Repo;
use crate::util::{rand_hex, short};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The start of a throwaway worktree's directory name (after `worktree.dir` puts it in place).
pub const PREFIX: &str = "run-";
/// The start of the lock reason of a throwaway worktree in use.
const LOCK: &str = "spruce run (pid ";
/// The journal session of runs when neither `SPRUCE_SESSION` nor a session of the current task names one.
pub const SESSION: &str = "spruce-run";

/// One `--take REV:PATH`, resolved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Take {
    /// The revision as given.
    pub rev: String,
    pub commit: String,
    /// Relative to the root of the worktree.
    pub path: String,
}

/// A throwaway worktree, made and prepared.
#[derive(Debug, Serialize)]
pub struct Throwaway {
    pub dir: PathBuf,
    /// The revision as given (`HEAD` by default).
    pub rev: String,
    pub commit: String,
    pub takes: Vec<Take>,
    /// Where the command runs: the directory of the worktree that matches the caller's current directory, else
    /// its root.
    pub workdir: PathBuf,
    pub prepared: crate::prepare::Prepared,
}

/// A commit from a revision: `main` (and `main~N`) where main lives, any git revision, else the head of a task
/// that is only on the remote.
pub fn resolve(repo: &Repo, rev: &str) -> Result<String> {
    crate::marks::resolve(repo, rev).or_else(|e| repo.remote_head(rev).ok_or(e))
}

/// `REV:PATH` → (REV, PATH); the first `:` splits (a revision has none, a path may).
pub fn parse_take(spec: &str) -> Result<(String, String)> {
    match spec.split_once(':') {
        Some((r, p)) if !r.is_empty() && !p.trim_matches('/').is_empty() => {
            Ok((r.to_string(), p.trim_matches('/').to_string()))
        }
        _ => Err(Error::new(USAGE, "bad_take", format!("--take {spec}: give REV:PATH"))
            .next("spruce run --take main:tests/ -- <command>")),
    }
}

/// Make the throwaway worktree for `rev` (default `HEAD`) with `takes` (`REV:PATH`) applied and prepared. The
/// revisions are resolved first: a bad one makes nothing. A take that fails removes the worktree again.
pub fn create(repo: &Repo, rev: Option<&str>, takes: &[String]) -> Result<Throwaway> {
    let rev = rev.unwrap_or("HEAD").to_string();
    let commit = resolve(repo, &rev)?;
    let mut planned = vec![];
    for spec in takes {
        let (r, path) = parse_take(spec)?;
        let commit = resolve(repo, &r)?;
        planned.push(Take { rev: r, commit, path });
    }
    let dir = free_dir(repo, &commit)?;
    let d = dir.to_string_lossy();
    repo.git.run(&["worktree", "add", "-q", "--detach", &d, &commit])?;
    let reason = format!("{LOCK}{})", std::process::id());
    let made = (|| {
        repo.git.run(&["worktree", "lock", "--reason", &reason, &d])?;
        let wt = repo.git.at(&dir);
        for t in &planned {
            let spec = format!("--source={}", t.commit);
            let path = format!(":(top,literal){}", t.path);
            wt.run(&["restore", &spec, "--staged", "--worktree", "--", &path]).map_err(|e| {
                Error::new(USAGE, "bad_take", format!("--take {}:{}: {}", t.rev, t.path, e.message.trim()))
            })?;
        }
        Ok(())
    })();
    if let Err(e) = made {
        let _ = remove(repo, &dir);
        return Err(e);
    }
    let prepared = repo.prepare_worktree(&dir, None);
    let workdir = same_place(repo, &dir);
    Ok(Throwaway { dir, rev, commit, takes: planned, workdir, prepared })
}

/// A directory for a new throwaway worktree that does not exist yet (`worktree.dir` without `{branch}` names one
/// directory only).
fn free_dir(repo: &Repo, commit: &str) -> Result<PathBuf> {
    for _ in 0..8 {
        let dir = worktree::default_dir(repo, &format!("{PREFIX}{}-{}", short(commit), rand_hex(6)));
        if !dir.exists() {
            return Ok(dir);
        }
    }
    Err(Error::new(USAGE, "no_free_dir", "worktree.dir gives no free directory for a run: put {branch} in it"))
}

/// The directory of `dir` that matches the caller's current directory in this worktree, when it exists there.
fn same_place(repo: &Repo, dir: &Path) -> PathBuf {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let here = repo.opts.cwd.as_deref().map(canon);
    match here.as_deref().and_then(|h| h.strip_prefix(canon(&repo.root)).ok()) {
        Some(rel) if !rel.as_os_str().is_empty() && dir.join(rel).is_dir() => dir.join(rel),
        _ => dir.to_path_buf(),
    }
}

/// Remove a throwaway worktree, locked or not, with whatever is in it. When git cannot, the directory is deleted
/// and git forgets it.
pub fn remove(repo: &Repo, dir: &Path) -> Result<()> {
    let wt = repo.git.at(dir);
    if dir.exists() && crate::fsmonitor::is_on(&wt) {
        crate::fsmonitor::stop(&wt);
    }
    let main = repo.git.at(worktree::main_root(repo));
    let d = dir.to_string_lossy();
    if main.run(&["worktree", "remove", "-f", "-f", &d]).is_err() {
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        let _ = main.run(&["worktree", "unlock", &d]);
        main.run(&["worktree", "prune"])?;
    }
    Ok(())
}

/// `--keep`: the worktree stays as an ordinary detached worktree (unlocked).
pub fn keep(repo: &Repo, dir: &Path) -> Result<()> {
    repo.git.run(&["worktree", "unlock", &dir.to_string_lossy()])?;
    Ok(())
}

/// What one run did, for the journal and `--json`.
pub struct Ran<'a> {
    pub command: &'a [String],
    pub exit: i32,
    pub seconds: f64,
    pub kept: bool,
}

/// The `--json` shape of a run.
pub fn to_json(t: &Throwaway, r: &Ran) -> Value {
    json!({ "rev": t.commit, "rev_name": t.rev, "takes": t.takes, "dir": t.dir, "exit": r.exit,
            "seconds": (r.seconds * 1000.0).round() / 1000.0, "kept": r.kept, "command": r.command })
}

/// Record the run in the journal: one event `run`, in the active journal source. The session: `session` (from
/// `SPRUCE_SESSION`; one that belongs to another source is refused), else the newest one of the current task there,
/// else [`SESSION`].
pub fn record(repo: &Repo, session: Option<String>, t: &Throwaway, r: &Ran) -> Result<journal::Event> {
    let active = store::active(repo)?;
    let session = match session.filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => {
            let cur = repo.current_branch();
            let all = active.sessions(repo)?;
            all.into_iter().find(|(_, e)| cur.is_some() && e.branch == cur).map(|(s, _)| s).unwrap_or(SESSION.into())
        }
    };
    let words: Vec<String> = r.command.iter().map(|w| quote(w)).collect();
    let summary = format!("run `{}` at {} → exit {}", words.join(" "), short(&t.commit), r.exit);
    let agent = repo.opts.agent.as_deref().unwrap_or("user");
    journal::record(repo, &session, agent, Rec::new("run", &summary, to_json(t, r)))
}

/// A word of a command as a shell would need it, for the journal's summary.
pub(crate) fn quote(w: &str) -> String {
    let plain = !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c));
    if plain { w.to_string() } else { format!("'{}'", w.replace('\'', "'\\''")) }
}

/// A throwaway worktree some `spruce run` locked: the pid in the lock reason.
fn owner(reason: &str) -> Option<u32> {
    reason.strip_prefix(LOCK)?.strip_suffix(')')?.parse().ok()
}

/// The process is alive (`kill -0`). Best effort: when it cannot tell, it says alive.
pub(crate) fn alive(pid: u32) -> bool {
    let st = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    st.map(|s| s.success()).unwrap_or(true)
}

/// Worktrees locked by `spruce run`: (path, pid).
fn locked_runs(repo: &Repo) -> Vec<(PathBuf, u32)> {
    let out = repo.git.run(&["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut list = vec![];
    for block in out.split("\n\n") {
        let path = block.lines().find_map(|l| l.strip_prefix("worktree ")).map(PathBuf::from);
        let pid = block.lines().find_map(|l| l.strip_prefix("locked ")).and_then(owner);
        if let (Some(p), Some(pid)) = (path, pid) {
            list.push((p, pid));
        }
    }
    list
}

/// For `spruce worktree prune` (also `--auto`): throwaway worktrees of a `spruce run` still going are kept, those whose process is
/// gone are removed. Returns the paths it dealt with (the caller skips them) and adds rows to `removed` / `kept`.
pub fn prune(repo: &Repo, dry_run: bool, removed: &mut Vec<Value>, kept: &mut Vec<Value>) -> Vec<PathBuf> {
    let mut seen = vec![];
    for (path, pid) in locked_runs(repo) {
        if alive(pid) {
            kept.push(json!({ "path": path, "branch": null, "task": null, "kind": "running",
                              "reason": format!("spruce run {pid} is using it") }));
        } else if dry_run || remove(repo, &path).is_ok() {
            removed.push(json!({ "path": path, "branch": null, "task": null, "status": "left by spruce run" }));
        }
        seen.push(path);
    }
    seen
}

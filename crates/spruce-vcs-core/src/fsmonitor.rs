//! git's fsmonitor daemon: when spruce turns it on (`worktree.fsmonitor`), the deadline that catches a stuck one,
//! how a daemon is stopped, and daemons leaked by repositories that are gone (`spruce doctor`).
//!
//! A daemon can stay "watching" while FSEvents no longer reaches it (seen on macOS after days): every query then
//! waits on its socket for good, and `git fsmonitor--daemon stop` may not stop it.

use crate::error::{Error, GENERAL, Result};
use crate::git::Git;
use crate::output::Out;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// `worktree.fsmonitor = "auto"` turns the daemon on for repositories with at least this many tracked files.
pub const AUTO_FILES: u64 = 20_000;
/// How long `git fsmonitor--daemon stop` may take.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// `worktree.fsmonitor`: `auto` (default: on for big repositories), `true` or `false`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Auto,
    On,
    Off,
}

impl Serialize for Mode {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Mode::Auto => s.serialize_str("auto"),
            Mode::On => s.serialize_bool(true),
            Mode::Off => s.serialize_bool(false),
        }
    }
}

impl<'de> Deserialize<'de> for Mode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Mode, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Bool(bool),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Bool(true) => Ok(Mode::On),
            Raw::Bool(false) => Ok(Mode::Off),
            Raw::Text(t) => match t.as_str() {
                "auto" => Ok(Mode::Auto),
                "true" | "on" => Ok(Mode::On),
                "false" | "off" => Ok(Mode::Off),
                o => Err(serde::de::Error::custom(format!("fsmonitor = \"{o}\": use auto, true or false"))),
            },
        }
    }
}

/// Entries of a git index file (its header), `None` when it cannot be read.
pub fn index_entries(index: &Path) -> Option<u64> {
    use std::io::Read;
    let mut head = [0u8; 12];
    std::fs::File::open(index).ok()?.read_exact(&mut head).ok()?;
    (&head[..4] == b"DIRC").then(|| u32::from_be_bytes([head[8], head[9], head[10], head[11]]) as u64)
}

/// Whether `mode` turns fsmonitor on for the worktree of `git`.
pub fn wanted(mode: Mode, git: &Git) -> bool {
    match mode {
        Mode::On => true,
        Mode::Off => false,
        Mode::Auto => git
            .run(&["rev-parse", "--path-format=absolute", "--git-path", "index"])
            .ok()
            .and_then(|p| index_entries(Path::new(p.trim())))
            .is_some_and(|n| n >= AUTO_FILES),
    }
}

/// A `core.fsmonitor` value that turns it on: a boolean true, or a hook path.
pub fn truthy(v: &str) -> bool {
    let v = v.trim().to_ascii_lowercase();
    !(v.is_empty() || matches!(v.as_str(), "false" | "no" | "off" | "0"))
}

/// `core.fsmonitor` is on for this runner's repository.
pub fn is_on(git: &Git) -> bool {
    git.config_get("core.fsmonitor").is_some_and(|v| truthy(&v))
}

static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Warnings about stuck daemons since the last call (the CLI prints them on stderr; the library prints nothing).
pub fn take_warnings() -> Vec<String> {
    WARNINGS.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or_default()
}

fn warn(w: String) {
    if let Ok(mut l) = WARNINGS.lock() {
        l.push(w);
    }
}

/// How a git command meets fsmonitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    /// Talks to a remote: run without fsmonitor, no deadline (a big transfer may take long).
    Network,
    /// Reads the index and the work tree (status, diff, ls-files): safe to run again.
    Read,
    /// Writes only the index and objects before it commits anything (add, commit, update-index): safe to run
    /// again when the index and HEAD did not change.
    Stage,
    /// May change the work tree as it goes (checkout, merge, reset, ...): run again only when it left no trace.
    Write,
    /// Does not touch the index.
    Plain,
}

/// The subcommand of `args` (past `-c k=v`, `-C dir` and other leading options).
pub(crate) fn subcommand<'a>(args: &[&'a str]) -> &'a str {
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-c" | "-C" => i += 2,
            a if a.starts_with('-') => i += 1,
            a => return a,
        }
    }
    ""
}

pub(crate) fn watch_of(args: &[&str]) -> Watch {
    if args.iter().any(|a| a.starts_with("core.fsmonitor=")) {
        return Watch::Plain;
    }
    match subcommand(args) {
        "fetch" | "pull" | "push" | "clone" | "ls-remote" => Watch::Network,
        "status" | "diff" | "ls-files" => Watch::Read,
        "add" | "commit" | "update-index" => Watch::Stage,
        "checkout" | "switch" | "merge" | "worktree" | "stash" | "reset" | "restore" | "rm" | "mv" | "clean"
        | "read-tree" | "apply" | "cherry-pick" | "revert" | "rebase" => Watch::Write,
        _ => Watch::Plain,
    }
}

fn without_fsmonitor<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut a = vec!["-c", "core.fsmonitor=false"];
    a.extend_from_slice(args);
    a
}

/// [`Git::output`]: the deadline and what follows a stuck daemon.
pub(crate) fn guarded(git: &Git, args: &[&str], input: Option<&[u8]>) -> Result<Output> {
    let lost = || Error::new(GENERAL, "git", "git was stopped");
    let watch = watch_of(args);
    let deadline = git.timeout().filter(|_| matches!(watch, Watch::Read | Watch::Stage | Watch::Write));
    if watch == Watch::Network {
        return git.spawn_wait(&without_fsmonitor(args), input, None, &|| false)?.ok_or_else(lost);
    }
    let Some(limit) = deadline else {
        return git.spawn_wait(args, input, None, &|| false)?.ok_or_else(lost);
    };
    let start = SystemTime::now();
    // past the deadline only a stuck daemon is suspected: without fsmonitor the command just takes long
    if let Some(out) = git.spawn_wait(args, input, Some(limit), &|| is_on(git))? {
        return Ok(out);
    }
    let cmd = subcommand(args);
    let gd = git_dir(git);
    let lock = gd.as_ref().map(|d| d.join("index.lock")).filter(|l| changed_since(l, start));
    if let Some(l) = &lock {
        let _ = std::fs::remove_file(l); // the killed git's lock
    }
    let stopped = stop(git);
    let wrote = gd.as_ref().is_some_and(|d| wrote_since(d, start));
    let safe = match watch {
        Watch::Read => true,
        Watch::Stage => !wrote,
        _ => !wrote && lock.is_none(),
    };
    let where_ = git.dir.display();
    if !safe {
        warn(format!("git {cmd} in {where_} waited {}s on a stuck fsmonitor daemon; stopped it", limit.as_secs()));
        return Err(Error::new(
            GENERAL,
            "git_timeout",
            format!(
                "git {cmd} waited more than {}s on a stuck fsmonitor daemon and was stopped after it may have \
                 changed files; the daemon was stopped ({stopped}): check `git status` and run it again",
                limit.as_secs()
            ),
        )
        .next("git status"));
    }
    warn(format!(
        "git {cmd} in {where_} waited {}s on a stuck fsmonitor daemon: stopped it ({stopped}), ran it again without \
         fsmonitor",
        limit.as_secs()
    ));
    git.spawn_wait(&without_fsmonitor(args), input, None, &|| false)?.ok_or_else(lost)
}

fn git_dir(git: &Git) -> Option<PathBuf> {
    let out = git.spawn_wait(&["-c", "core.fsmonitor=false", "rev-parse", "--absolute-git-dir"], None, None, &|| false);
    let out = out.ok()??;
    out.status.success().then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

/// Modified at or after `start`, by the file system's clock: that clock is coarser than `start`'s (Linux stamps
/// files from a clock that lags by up to a tick, and some file systems keep whole seconds), so a file written just
/// after `start` may carry an earlier time. Within 20 ms of `start` counts (fine times), or 2 s (whole seconds):
/// taking a file written just before as changed costs a retry, missing a write would run a commit twice.
fn changed_since(p: &Path, start: SystemTime) -> bool {
    let Ok(t) = std::fs::metadata(p).and_then(|m| m.modified()) else { return false };
    let whole_seconds = t.duration_since(SystemTime::UNIX_EPOCH).is_ok_and(|d| d.subsec_nanos() == 0);
    let margin = Duration::from_millis(if whole_seconds { 2000 } else { 20 });
    t + margin >= start
}

/// The killed command left a trace in the git dir: the index, HEAD's reflog, a merge or a new worktree.
fn wrote_since(gd: &Path, start: SystemTime) -> bool {
    ["index", "logs/HEAD", "MERGE_HEAD", "ORIG_HEAD", "worktrees"].iter().any(|f| changed_since(&gd.join(f), start))
}

/// Kill a process (`hard`: SIGKILL, else SIGTERM). Best effort.
pub(crate) fn kill(pid: u32, hard: bool) {
    let pid = pid.to_string();
    let mut c = if cfg!(windows) {
        let mut c = Command::new("taskkill");
        c.args(["/F", "/PID", &pid]);
        c
    } else {
        let mut c = Command::new("kill");
        c.args([if hard { "-KILL" } else { "-TERM" }, &pid]);
        c
    };
    let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Stop the fsmonitor daemon of the worktree `git` runs in: `git fsmonitor--daemon stop` (at most a few seconds),
/// then, where `lsof` can name it (macOS), SIGTERM to a daemon still holding the worktree's socket. Says what it did.
pub fn stop(git: &Git) -> String {
    let asked = git.spawn_wait(&["fsmonitor--daemon", "stop"], None, Some(STOP_WAIT), &|| true);
    let mut did = match asked {
        Ok(Some(o)) if o.status.success() => "asked it to stop".to_string(),
        Ok(Some(_)) => "it was not running".to_string(),
        _ => "it did not answer".to_string(),
    };
    if cfg!(target_os = "macos")
        && let Some(ipc) = ipc_path(git)
    {
        for pid in daemons_on(&ipc) {
            kill(pid, false);
            did.push_str(&format!(", SIGTERM to {pid}"));
        }
    }
    did
}

/// Where the daemon of this worktree listens.
fn ipc_path(git: &Git) -> Option<PathBuf> {
    let args =
        ["-c", "core.fsmonitor=false", "rev-parse", "--path-format=absolute", "--git-path", "fsmonitor--daemon.ipc"];
    let out = git.spawn_wait(&args, None, None, &|| false).ok()??;
    out.status.success().then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

fn tool(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Daemons (by `lsof -F pc`: `p<pid>` and `c<command>` lines) that have `ipc` open.
fn daemons_on(ipc: &Path) -> Vec<u32> {
    if !ipc.exists() {
        return vec![];
    }
    parse_lsof_pc(&tool("lsof", &["-F", "pc", &ipc.to_string_lossy()]))
}

/// Pids of git processes in `lsof -F pc` output.
pub(crate) fn parse_lsof_pc(out: &str) -> Vec<u32> {
    let mut found = vec![];
    let mut pid = None;
    for l in out.lines() {
        if let Some(p) = l.strip_prefix('p') {
            pid = p.trim().parse::<u32>().ok();
        } else if let (Some(c), Some(p)) = (l.strip_prefix('c'), pid)
            && c.starts_with("git")
            && !found.contains(&p)
        {
            found.push(p);
        }
    }
    found
}

/// A running fsmonitor daemon.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Daemon {
    pub pid: u32,
    /// The socket it listens on (`<git dir>/fsmonitor--daemon.ipc`), when `lsof` names it.
    pub ipc: Option<PathBuf>,
    /// Its working directory (the worktree it watches).
    pub cwd: Option<PathBuf>,
    /// Its repository is gone: nobody will ever ask it again.
    pub leaked: bool,
}

/// `cwd` and the `*fsmonitor--daemon.ipc` socket of one process, from `lsof -p <pid> -F n` (`fcwd` before its `n`).
pub(crate) fn parse_lsof_files(out: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let (mut cwd, mut ipc, mut is_cwd) = (None, None, false);
    for l in out.lines() {
        if let Some(f) = l.strip_prefix('f') {
            is_cwd = f == "cwd";
        } else if let Some(n) = l.strip_prefix('n') {
            let n = n.split(" (").next().unwrap_or(n);
            if is_cwd && cwd.is_none() {
                cwd = Some(PathBuf::from(n));
            } else if n.ends_with("fsmonitor--daemon.ipc") && n.starts_with('/') && ipc.is_none() {
                // a relative socket name tells nothing about where the repository is
                ipc = Some(PathBuf::from(n));
            }
        }
    }
    (cwd, ipc)
}

/// Every fsmonitor daemon of this user (macOS: from `ps` and `lsof`; elsewhere none are listed).
pub fn daemons() -> Vec<Daemon> {
    if !cfg!(target_os = "macos") {
        return vec![];
    }
    let ps = tool("ps", &["-Ao", "pid=,command="]);
    let pids = ps
        .lines()
        .filter(|l| l.contains("fsmonitor--daemon run"))
        .filter_map(|l| l.split_whitespace().next()?.parse().ok());
    pids.map(|pid: u32| {
        let (cwd, ipc) = parse_lsof_files(&tool("lsof", &["-a", "-p", &pid.to_string(), "-F", "fn"]));
        let gone = |p: &Option<PathBuf>| p.as_ref().is_some_and(|p| !p.exists());
        let leaked = if ipc.is_some() { gone(&ipc) } else { gone(&cwd) };
        Daemon { pid, ipc, cwd, leaked }
    })
    .collect()
}

impl Daemon {
    /// The command with which a person stops it: it looks again whether the process is still a daemon, for its number
    /// may belong to another one by then.
    pub fn stop_command(&self) -> String {
        let pid = self.pid;
        format!("ps -p {pid} -o command= | grep -q 'fsmonitor--daemon run' && kill {pid}")
    }
}

/// What `spruce doctor` says of the fsmonitor daemons: `fsmonitor_daemons`, `leaked` and `fixed` (what was asked, `fix`).
/// Nothing is stopped: a leaked daemon (its repository is gone) comes with the command that does it.
pub fn doctor_out(list: &[Daemon], fix: bool) -> Out {
    let leaked: Vec<&Daemon> = list.iter().filter(|d| d.leaked).collect();
    let mut human = format!("{} fsmonitor daemon(s), {} leaked (repository gone)", list.len(), leaked.len());
    if !cfg!(target_os = "macos") && list.is_empty() {
        human = "fsmonitor daemons are listed on macOS only".into();
    }
    for d in &leaked {
        let at = d.ipc.as_ref().or(d.cwd.as_ref()).map(|p| p.display().to_string()).unwrap_or_default();
        human.push_str(&format!("\n  {} {at}", d.pid));
    }
    let mut out = Out::new(human, json!({ "fsmonitor_daemons": list, "leaked": leaked.len(), "fixed": fix }));
    out.next = leaked.iter().map(|d| d.stop_command()).collect();
    out
}

/// [`doctor_out`] of the daemons there are. It stops none, also with `fix`.
pub fn doctor_cmd(fix: bool) -> Result<Out> {
    Ok(doctor_out(&daemons(), fix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_their_watch() {
        assert_eq!(watch_of(&["status", "--porcelain"]), Watch::Read);
        assert_eq!(watch_of(&["-c", "x=y", "commit", "-q"]), Watch::Stage);
        assert_eq!(watch_of(&["switch", "-q", "main"]), Watch::Write);
        assert_eq!(watch_of(&["fetch", "--prune", "origin"]), Watch::Network);
        assert_eq!(watch_of(&["merge-tree", "--write-tree", "a", "b"]), Watch::Plain);
        assert_eq!(watch_of(&["-c", "core.fsmonitor=false", "status"]), Watch::Plain);
        assert!(truthy("true") && truthy("/usr/bin/hook") && !truthy("false") && !truthy("0"));
    }

    #[test]
    fn lsof_output() {
        assert_eq!(parse_lsof_pc("p12\ncgit\np13\nczsh\np14\ncgit\n"), vec![12, 14]);
        let (cwd, ipc) =
            parse_lsof_files("p12\nfcwd\nn/tmp/r\nftxt\nn/usr/bin/git\nf5\nn/tmp/r/.git/fsmonitor--daemon.ipc\n");
        assert_eq!(parse_lsof_files("fcwd\nn/home\nf4\nnfsmonitor--daemon.ipc\n").1, None, "relative: unknown");
        assert_eq!(cwd, Some(PathBuf::from("/tmp/r")));
        assert_eq!(ipc, Some(PathBuf::from("/tmp/r/.git/fsmonitor--daemon.ipc")));
    }

    #[test]
    fn a_leaked_daemon_comes_with_the_command_that_stops_it() {
        // a process of this test, which has to live on whatever is asked
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let of = |pid, leaked| Daemon { pid, ipc: Some("/gone/.git/fsmonitor--daemon.ipc".into()), cwd: None, leaked };
        for fix in [false, true] {
            let out = doctor_out(&[of(child.id(), true), of(1, false)], fix);
            assert_eq!(out.next.len(), 1);
            assert!(out.next[0].ends_with(&format!("&& kill {}", child.id())), "{:?}", out.next);
            assert!(!out.next[0].contains("--fix") && !out.human.contains("stopped"), "{}", out.human);
            assert_eq!((&out.data["leaked"], &out.data["fixed"]), (&json!(1), &json!(fix)));
            assert!(child.try_wait().unwrap().is_none(), "it was stopped");
            // the command itself leaves a process alone that is no daemon
            let ran = Command::new("sh").args(["-c", &out.next[0]]).status().unwrap();
            assert!(!ran.success() && child.try_wait().unwrap().is_none());
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn mode_from_config() {
        #[derive(Deserialize)]
        struct W {
            fsmonitor: Mode,
        }
        let m = |t: &str| toml::from_str::<W>(t).map(|w| w.fsmonitor).ok();
        assert_eq!(m("fsmonitor = true"), Some(Mode::On));
        assert_eq!(m("fsmonitor = false"), Some(Mode::Off));
        assert_eq!(m("fsmonitor = \"auto\""), Some(Mode::Auto));
        assert_eq!(m("fsmonitor = \"sometimes\""), None);
    }
}

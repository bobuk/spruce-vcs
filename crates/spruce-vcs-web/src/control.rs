//! Lifecycle of `spruce serve`: a pid file in `.git/spruce/serve.json`, plus a process scan so servers
//! started without one (older versions, other worktrees' shells) are found too.

use serde::{Deserialize, Serialize};
use serde_json::json;
use spruce_vcs_core::error::Result;
use spruce_vcs_core::output::Out;
use spruce_vcs_core::repo::Repo;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Info {
    pub pid: u32,
    pub port: u16,
    pub url: String,
    pub started: String,
}

pub struct Running {
    pub pid: u32,
    pub info: Option<Info>,
}

fn info_path(repo: &Repo) -> Result<PathBuf> {
    Ok(repo.spruce_dir()?.join("serve.json"))
}

pub fn write_info(repo: &Repo, info: &Info) -> Result<()> {
    std::fs::write(info_path(repo)?, serde_json::to_string_pretty(info)?)?;
    Ok(())
}

fn read_info(repo: &Repo) -> Option<Info> {
    let p = info_path(repo).ok()?;
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn quiet(cmd: &mut Command) -> Option<String> {
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn alive(pid: u32) -> bool {
    quiet(Command::new("kill").args(["-0", &pid.to_string()])).is_some()
}

/// `spruce … serve` without a subcommand. The program path may hold spaces (`ps` prints it unquoted), so
/// the program is the first word whose file name is exactly `spruce`; a path with spaces must be absolute.
fn is_server_command(cmd: &str) -> bool {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let Some(at) = words.iter().position(|w| Path::new(w).file_name().is_some_and(|n| n == "spruce")) else {
        return false;
    };
    if at > 0 && !(cmd.starts_with('/') && words[at].contains('/')) {
        return false;
    }
    let rest = &words[at + 1..];
    let Some(i) = rest.iter().position(|w| *w == "serve") else { return false };
    !matches!(rest.get(i + 1), Some(&"stop") | Some(&"status") | Some(&"relay"))
}

fn command_of(pid: u32) -> Option<String> {
    quiet(Command::new("ps").args(["-p", &pid.to_string(), "-o", "command="])).map(|s| s.trim().to_string())
}

fn cwd_of(pid: u32) -> Option<PathBuf> {
    if let Ok(p) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
        return Some(p);
    }
    let out = quiet(Command::new("lsof").args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"]))?;
    out.lines().find_map(|l| l.strip_prefix('n')).map(PathBuf::from)
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Servers of this repository that are running now.
pub fn running(repo: &Repo) -> Vec<Running> {
    let me = std::process::id();
    let root = canonical(&repo.root);
    let mut found: Vec<Running> = vec![];
    if let Some(info) = read_info(repo)
        && info.pid != me
        && alive(info.pid)
        && command_of(info.pid).is_some_and(|c| is_server_command(&c))
    {
        found.push(Running { pid: info.pid, info: Some(info) });
    }
    let ps = quiet(Command::new("ps").args(["-Ao", "pid=,command="])).unwrap_or_default();
    for line in ps.lines() {
        let line = line.trim_start();
        let Some((pid, cmd)) = line.split_once(char::is_whitespace) else { continue };
        let Ok(pid) = pid.parse::<u32>() else { continue };
        if pid == me || found.iter().any(|r| r.pid == pid) || !is_server_command(cmd.trim()) {
            continue;
        }
        if cwd_of(pid).is_some_and(|c| canonical(&c).starts_with(&root)) {
            found.push(Running { pid, info: None });
        }
    }
    found
}

fn describe(r: &Running) -> String {
    match &r.info {
        Some(i) => format!("pid {} at {}", r.pid, i.url),
        None => format!("pid {}", r.pid),
    }
}

pub fn status(repo: &Repo) -> Result<Out> {
    let list = running(repo);
    let rows: Vec<_> = list
        .iter()
        .map(|r| json!({ "pid": r.pid, "url": r.info.as_ref().map(|i| &i.url), "started": r.info.as_ref().map(|i| &i.started) }))
        .collect();
    let human = if list.is_empty() {
        "no viewer running for this repository".to_string()
    } else {
        list.iter().map(|r| format!("running: {}", describe(r))).collect::<Vec<_>>().join("\n")
    };
    let out = Out::new(human, json!({ "running": rows }));
    Ok(if list.is_empty() { out.next("spruce serve --open") } else { out.next("spruce serve stop") })
}

pub fn stop(repo: &Repo) -> Result<Out> {
    let list = running(repo);
    let mut stopped = vec![];
    for r in &list {
        let _ = quiet(Command::new("kill").args(["-TERM", &r.pid.to_string()]));
        let deadline = Instant::now() + Duration::from_secs(3);
        while alive(r.pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if alive(r.pid) {
            let _ = quiet(Command::new("kill").args(["-KILL", &r.pid.to_string()]));
        }
        stopped.push(r.pid);
    }
    if let Ok(p) = info_path(repo) {
        let _ = std::fs::remove_file(p);
    }
    let human = if list.is_empty() {
        "no viewer running for this repository".to_string()
    } else {
        format!("stopped {}", list.iter().map(describe).collect::<Vec<_>>().join(", "))
    };
    Ok(Out::new(human, json!({ "stopped": stopped })))
}

#[cfg(test)]
mod tests {
    use super::is_server_command as is;

    #[test]
    fn recognises_servers() {
        assert!(is("/Users/x/Library/Application Support/CM/deploy/r10/target/debug/spruce serve --port 0"));
        assert!(is("/usr/bin/spruce serve"));
        assert!(is("spruce --json serve --port 0"));
    }

    #[test]
    fn rejects_others() {
        assert!(!is("/Users/x/Library/Application Support/CM/target/debug/spruce serve status"));
        assert!(!is("spruce serve stop"));
        assert!(!is("spruce serve relay pair"));
        assert!(!is("vim spruce serve"));
        assert!(!is("/usr/bin/sprucex serve"));
        assert!(!is(""));
    }
}

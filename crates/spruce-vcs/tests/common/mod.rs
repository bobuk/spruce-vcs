#![allow(dead_code, unused_imports)]
//! Shared helpers for integration tests: `mod common; use common::*;`

pub use serde_json::{Value, json};
use std::io::Write;
pub use std::path::{Path, PathBuf};
pub use std::process::{Command, Stdio};

pub struct Env {
    _tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub gitconfig: PathBuf,
}

/// Git config that makes the bare repositories under `root` private ones on GitHub, as far as a push can tell: it goes to
/// `git@github.com:fixture/<path>`, which is that folder, and `gh` ([`path_with_gh`]) says that it is private. So full
/// records and journals are exchanged, which nothing else than a private destination gets.
pub fn private_remotes(root: &Path) -> String {
    let ssh = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/common/ssh.sh");
    format!(
        "[url \"git@github.com:fixture/\"]\n\tpushInsteadOf = {root}/\n[core]\n\tsshCommand = \"sh '{ssh}' '{root}'\"\n\
         [ssh]\n\tvariant = simple\n",
        root = root.display(),
        ssh = ssh.display()
    )
}

/// `PATH` with the `gh` of the tests first (`common/bin/gh`).
pub fn path_with_gh() -> String {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/common/bin");
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default())
}

impl Env {
    pub fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let gitconfig = root.join("gitconfig");
        std::fs::write(
            &gitconfig,
            // no fsmonitor daemon in test repositories: spruce turns it on for worktrees (macOS) unless it is set,
            // and parallel fetches block on a daemon's IPC socket
            format!(
                "[user]\n\tname = Tester\n\temail = t@example.com\n[init]\n\tdefaultBranch = main\n[core]\n\t\
                 fsmonitor = false\n{}",
                private_remotes(&root)
            ),
        )
        .unwrap();
        Env { _tmp: tmp, root, gitconfig }
    }

    pub fn cmd(&self, program: &str, dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", &self.gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", path_with_gh())
            .env("HOME", &self.root);
        c
    }

    /// Run spruce with --json; returns (exit code, parsed stdout).
    pub fn spruce(&self, dir: &Path, args: &[&str]) -> (i32, Value) {
        self.spruce_in(dir, args, None)
    }

    pub fn spruce_in(&self, dir: &Path, args: &[&str], stdin: Option<&str>) -> (i32, Value) {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let mut c = self.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.unwrap_or("").as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let v = serde_json::from_str(&stdout).unwrap_or(Value::Null);
        (out.status.code().unwrap_or(-1), v)
    }

    pub fn ok(&self, dir: &Path, args: &[&str]) -> Value {
        let (code, v) = self.spruce(dir, args);
        assert_eq!(code, 0, "spruce {args:?} failed: {v:#}");
        v
    }

    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let out = self.cmd("git", dir, args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// In this clone, commands that only read fetch every time: for a test of what another clone does meanwhile.
    pub fn always_fetch(&self, dir: &Path) {
        let config = dir.join(".git/spruce/config.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(config).unwrap();
        f.write_all(b"[git]\nfetch_fresh_secs = 0\n").unwrap();
    }

    pub fn hook(&self, dir: &Path, payload: Value) {
        let (code, _) = self.spruce_in(dir, &["agent", "hook", "claude"], Some(&payload.to_string()));
        assert_eq!(code, 0);
    }
}

/// A viewer started for a test (`serve --port 0 --json`); killed when dropped.
pub struct Viewer {
    child: std::process::Child,
    pub port: u16,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Env {
    /// Start the viewer in `dir` on a free port (`read_only`: no actions).
    pub fn viewer(&self, dir: &Path, read_only: bool) -> Viewer {
        use std::io::BufRead;
        let mut args = vec!["--json", "serve", "--port", "0", "--fetch-interval", "0"];
        if read_only {
            args.push("--read-only");
        }
        let mut child = self
            .cmd(env!("CARGO_BIN_EXE_spruce"), dir, &args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
        Viewer { child, port: v["port"].as_u64().unwrap() as u16 }
    }
}

impl Viewer {
    /// GET a page: (status, body).
    pub fn get(&self, path: &str) -> (u16, String) {
        use std::io::Read;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", self.port).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (status, out)
    }
}

impl Viewer {
    /// POST a form from one of the viewer's own pages (token taken from `page`): (status, Location).
    pub fn post(&self, path: &str, page: &str, fields: &[(&str, &str)]) -> (u16, String) {
        use std::io::Read;
        let token = page.split("name=\"token\" value=\"").nth(1).and_then(|t| t.split('"').next()).unwrap_or("");
        let enc = |s: &str| -> String {
            s.bytes()
                .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
                .collect()
        };
        let mut body = format!("token={}", enc(token));
        for (k, v) in fields {
            body.push_str(&format!("&{k}={}", enc(v)));
        }
        let host = format!("127.0.0.1:{}", self.port);
        let mut s = std::net::TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        write!(
            s,
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nContent-Type: application/x-www-form-urlencoded\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let location = out.lines().find_map(|l| l.strip_prefix("Location: ")).unwrap_or("").trim().to_string();
        (status, location)
    }
}

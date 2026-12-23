//! A machine of its own for each test: its home, its `PATH` with git and the shell's tools and nothing else, fake
//! programs, and a repository. No agent, no account and no network of the machine the tests run on is seen.
//!
//! [`World::doctor`] runs the command as text and as JSON, and checks of every run that both say the same and that the
//! word in [`SECRET`], which the tests put into files, keys, addresses, transcripts and what tools say, is nowhere.

#![allow(dead_code)]

pub use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
pub use std::path::{Path, PathBuf};
pub use std::process::{Command, Output, Stdio};

pub const SECRET: &str = "S3NT1NEL";
pub const SPRUCE: &str = env!("CARGO_BIN_EXE_spruce");
/// The instructions of spruce 0.1.0, which knew no `run`, `pr` and `sparse`.
pub const OLD: &str = include_str!("../fixtures/doctor/SKILL-0.1.0.md");
/// Time enough for every probe on a machine that is busy with other tests as well. The tests of what happens when there
/// is not enough set limits of their own.
pub const PATIENT: &str = "probe_ms=60000;round_ms=120000";

pub struct World {
    _tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
    pub bin: PathBuf,
    pub app: PathBuf,
    pub env: Vec<(String, String)>,
}

pub struct Report {
    pub code: i32,
    pub json: Value,
    pub text: String,
}

impl World {
    /// A home, git and spruce in `PATH`; no repository yet.
    pub fn empty() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (home, bin, app) = (root.join("home"), root.join("bin"), root.join("app"));
        for d in [&home, &bin, &root.join("tmp")] {
            std::fs::create_dir(d).unwrap();
        }
        let config = "[user]\n\tname = Tester\n\temail = t@example.com\n[init]\n\tdefaultBranch = main\n\
                      [core]\n\tfsmonitor = false\n";
        std::fs::write(root.join("gitconfig"), config).unwrap();
        let w = World { _tmp: tmp, root, home, bin, app, env: vec![] };
        for tool in ["git", "sh", "cat", "sleep", "touch", "mkdir", "mv", "cp", "ls", "df", "grep", "env", "rm"] {
            std::os::unix::fs::symlink(real(tool), w.bin.join(tool)).unwrap();
        }
        std::os::unix::fs::symlink(SPRUCE, w.bin.join("spruce")).unwrap();
        // (macOS: the fsmonitor daemons of the machine are not looked at)
        w.fake("ps", "exit 0");
        w
    }

    /// With a repository set up with spruce in `app`, its remote a folder.
    pub fn new() -> World {
        let w = World::empty();
        w.ok(&w.root, &["init", "--create-remote", "r.git", "app"]);
        w
    }

    pub fn set(&mut self, k: &str, v: impl Into<String>) {
        self.env.retain(|(n, _)| n != k);
        self.env.push((k.into(), v.into()));
    }

    pub fn cmd(&self, program: impl AsRef<std::ffi::OsStr>, dir: &Path) -> Command {
        let mut c = Command::new(program);
        c.current_dir(dir).env_clear().stdin(Stdio::null());
        c.env("HOME", &self.home).env("PATH", &self.bin).env("TMPDIR", self.root.join("tmp"));
        c.env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig")).env("GIT_CONFIG_NOSYSTEM", "1");
        c.env("SPRUCE_CACHE_DIR", self.root.join("cache")).env("SPRUCE_TEST_DOCTOR", PATIENT);
        c.envs(self.env.iter().map(|(k, v)| (k, v)));
        c
    }

    pub fn spruce(&self, dir: &Path, args: &[&str]) -> Output {
        self.cmd(SPRUCE, dir).args(args).output().unwrap()
    }

    pub fn ok(&self, dir: &Path, args: &[&str]) -> Value {
        let out = self.spruce(dir, &[&["--json"], args].concat());
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "spruce {args:?}: {said} {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_str(&said).unwrap()
    }

    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let out = self.cmd("git", dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A program in `PATH`, as a shell script.
    pub fn fake(&self, name: &str, script: &str) -> PathBuf {
        let p = self.bin.join(name);
        let _ = std::fs::remove_file(&p);
        write_program(&p, script);
        p
    }

    /// The four agents, none of which may ever be started.
    pub fn with_agents(self) -> World {
        for a in ["claude", "codex", "gemini", "cursor-agent"] {
            self.fake(a, &format!("touch '{}/started'", self.root.display()));
        }
        self
    }

    pub fn no_agent_was_started(&self) {
        assert!(!self.root.join("started").exists(), "doctor started an agent");
    }

    pub fn doctor(&self) -> Report {
        self.doctor_in(&self.app)
    }

    /// `doctor` as text and as JSON, checked against each other.
    pub fn doctor_in(&self, dir: &Path) -> Report {
        let r = self.report(dir, &["--json", "doctor"]);
        let text = self.spruce(dir, &["doctor"]);
        let said = String::from_utf8_lossy(&text.stdout).into_owned();
        clean(&said);
        clean(&String::from_utf8_lossy(&text.stderr));
        assert_eq!(text.status.code(), Some(r.code), "{said}");
        same(&said, &r.json);
        Report { text: said, ..r }
    }

    /// Only the JSON.
    pub fn report(&self, dir: &Path, args: &[&str]) -> Report {
        let out = self.spruce(dir, args);
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        clean(&said);
        clean(&String::from_utf8_lossy(&out.stderr));
        let json: Value = serde_json::from_str(&said).unwrap_or_else(|e| {
            panic!("{e}: {said}\n{}", String::from_utf8_lossy(&out.stderr));
        });
        well_formed(&json, out.status.code().unwrap());
        Report { code: out.status.code().unwrap(), json, text: String::new() }
    }

    pub fn fix(&self) -> Report {
        self.report(&self.app, &["--json", "doctor", "--fix"])
    }

    /// Run the commands a check gives, as a person would paste them.
    pub fn follow(&self, dir: &Path, check: &Value) {
        let all = check["commands"].as_array().unwrap();
        assert!(!all.is_empty(), "nothing to do is told: {check:#}");
        for c in all {
            let out = self.cmd("sh", dir).args(["-c", c.as_str().unwrap()]).output().unwrap();
            assert!(out.status.success(), "{c}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }
}

pub fn real(tool: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&path).map(|d| d.join(tool)).find(|p| p.is_file()).unwrap_or_else(|| panic!("no {tool}"))
}

pub fn write_program(p: &Path, script: &str) {
    std::fs::write(p, format!("#!/bin/sh\n{script}\n")).unwrap();
    mode(p, 0o755);
}

pub fn mode(p: &Path, mode: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Rights do not hold for root.
pub fn is_root() -> bool {
    let out = Command::new("id").arg("-u").output().unwrap();
    out.stdout.starts_with(b"0")
}

pub fn put(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

pub fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn clean(said: &str) {
    assert!(!said.contains(SECRET), "a secret is told: {said}");
}

/// What holds of every report by itself.
fn well_formed(v: &Value, code: i32) {
    let checks = v["checks"].as_array().unwrap_or_else(|| panic!("no checks: {v:#}"));
    let count = |f: &dyn Fn(&Value) -> bool| json!(checks.iter().filter(|c| f(c)).count());
    for s in ["ok", "warning", "blocker"] {
        assert_eq!(v["totals"][s], count(&|c| c["severity"] == s), "{s}: {:#}", v["totals"]);
    }
    for s in ["incomplete", "not_applicable"] {
        assert_eq!(v["totals"][s], count(&|c| c["status"] == s), "{s}: {:#}", v["totals"]);
    }
    let mut seen = vec![];
    let mut commands = vec![];
    for c in checks {
        let name = (c["id"].clone(), c["scope"].clone());
        assert!(!seen.contains(&name), "twice: {c:#}");
        seen.push(name);
        assert!(!c["reason"].as_str().unwrap().is_empty(), "{c:#}");
        match c["status"].as_str().unwrap() {
            "not_applicable" => assert!(c["severity"].is_null() && c["commands"] == json!([]), "{c:#}"),
            "incomplete" => assert_eq!(c["severity"], "warning", "{c:#}"),
            _ => {}
        }
        for x in c["commands"].as_array().unwrap() {
            // what a shell reads as it is meant
            let ok = Command::new("sh").args(["-n", "-c", x.as_str().unwrap()]).status().unwrap().success();
            assert!(ok && !x.as_str().unwrap().contains('<'), "no command: {x}");
            if !commands.contains(x) {
                commands.push(x.clone());
            }
        }
    }
    assert_eq!(v["recommended_next_commands"], json!(commands));
    let blockers: Vec<&Value> = checks.iter().filter(|c| c["severity"] == "blocker").collect();
    let want = match blockers.as_slice() {
        [] => 0,
        b if b.iter().all(|c| !c["cause"].is_null()) => 6,
        _ => 1,
    };
    assert_eq!((code, &v["ok"]), (want, &json!(want == 0)), "{:#}", v["totals"]);
    if want > 0 {
        assert_eq!(v["error"]["code"], want);
    }
}

/// The text has every check of the JSON, with its reason and commands, and none else.
fn same(text: &str, v: &Value) {
    let lines: Vec<&str> = text.lines().collect();
    let t = &v["totals"];
    let first = format!(
        "spruce doctor: {} blocker(s), {} warning(s) ({} incomplete), {} ok, {} not applicable",
        t["blocker"], t["warning"], t["incomplete"], t["ok"], t["not_applicable"]
    );
    assert_eq!(lines[0], first);
    let checks = v["checks"].as_array().unwrap();
    for c in checks {
        let s = |k: &str| c[k].as_str().unwrap_or("-").to_string();
        let head = format!("{:<8} {} [{}] {}", s("severity"), s("id"), s("scope"), s("outcome"));
        let at = lines.iter().position(|l| l.starts_with(&head)).unwrap_or_else(|| panic!("no {head:?} in {text}"));
        let end = lines[at + 1..].iter().position(|l| !l.starts_with(' ')).map_or(lines.len(), |n| at + 1 + n);
        let own = lines[at..end].join("\n");
        for part in s("reason").lines().map(String::from).chain(c["path"].as_str().map(String::from)) {
            // (how much room is left changes between the two runs)
            assert!(own.contains(&part) || part.ends_with(" left"), "{part:?} is not in {own}");
        }
        let commands: Vec<Value> =
            lines[at..end].iter().filter_map(|l| l.strip_prefix("    $ ")).map(|l| json!(l)).collect();
        assert_eq!(json!(commands), c["commands"], "{own}");
    }
    assert_eq!(lines[1..].iter().filter(|l| !l.starts_with(' ')).count(), checks.len(), "{text}");
}

impl Report {
    pub fn find(&self, id: &str, scope: &str) -> Option<&Value> {
        self.json["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id && (scope.is_empty() || c["scope"] == scope))
    }

    /// The one check with this id (and scope, when there may be several).
    pub fn check(&self, id: &str, scope: &str) -> &Value {
        self.find(id, scope).unwrap_or_else(|| panic!("no {id} [{scope}] in {:#}", self.json["checks"]))
    }

    /// `severity/status/outcome` of a check.
    pub fn is(&self, id: &str, scope: &str, want: &str) -> &Value {
        let c = self.check(id, scope);
        let got = format!(
            "{}/{}/{}",
            c["severity"].as_str().unwrap_or("-"),
            c["status"].as_str().unwrap(),
            c["outcome"].as_str().unwrap()
        );
        assert_eq!(got, want, "{c:#}");
        c
    }

    pub fn commands(&self, id: &str, scope: &str) -> Vec<String> {
        let c = self.check(id, scope);
        c["commands"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect()
    }

    pub fn repairs(&self) -> &Vec<Value> {
        self.json["repairs"].as_array().unwrap()
    }

    /// The repair of a check: `outcome`.
    pub fn repair(&self, id: &str, scope: &str) -> &Value {
        let r = self.repairs().iter().find(|r| r["check"] == id && r["scope"] == scope);
        r.unwrap_or_else(|| panic!("no repair of {id} [{scope}]: {:#}", self.json["repairs"]))
    }
}

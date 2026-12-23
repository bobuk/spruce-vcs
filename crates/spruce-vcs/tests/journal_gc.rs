//! Journals of finished tasks go away by themselves, and nothing that is still needed does. Time comes in through
//! `--now`; every server is a bare repository of the test's own.

#![cfg(unix)]

mod common;
use common::*;
use std::collections::BTreeSet;

const DAY: i64 = 86_400;
const OLD: &str = "2026-01-02T03:04:05Z";
/// Said in a step: it is in no summary, no log and no output of a prune.
const TALK: &str = "SPOKEN-WORDS";

const MODES: [&str; 3] = ["normal", "local", "remote"];

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn iso(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Text that does not get smaller in git, another one for each `seed`.
fn noise(seed: u64, len: usize) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"[(x >> 32) as usize % 64] as char
    };
    (0..len).map(|_| next()).collect()
}

struct World {
    env: Env,
    app: PathBuf,
    mode: String,
}

impl World {
    /// A project with a remote, whose journals go where `mode` says; `more`: other lines of `[journal]`.
    fn new(mode: &str, more: &str) -> World {
        let env = Env::new();
        let app = env.root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("README.md"), "hi\n").unwrap();
        env.ok(&app, &["init", "--create-remote", env.root.join("origin.git").to_str().unwrap()]);
        env.git(&env.root, &["init", "-q", "--bare", "journal.git"]);
        let w = World { env, app, mode: mode.into() };
        w.set(more);
        w
    }

    fn set(&self, more: &str) {
        self.set_in(&self.app, &self.mode, more);
    }

    fn set_in(&self, dir: &Path, mode: &str, more: &str) {
        let remote = match mode {
            "remote" => format!("remote = \"{}\"\n", self.env.root.join("journal.git").display()),
            _ => String::new(),
        };
        std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
        std::fs::write(dir.join(".git/spruce/config.toml"), format!("[journal]\nmode = \"{mode}\"\n{remote}{more}\n"))
            .unwrap();
    }

    fn cmd(&self, dir: &Path, args: &[&str]) -> Command {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a);
        c.env_remove("SPRUCE_SESSION").env_remove("CLAUDECODE").stdin(Stdio::null());
        c
    }

    fn run_in(&self, dir: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, Value) {
        let out = self.cmd(dir, args).envs(envs.iter().copied()).output().unwrap();
        (out.status.code().unwrap_or(-1), serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
    }

    fn ok(&self, args: &[&str]) -> Value {
        self.ok_in(&self.app, args)
    }

    fn ok_in(&self, dir: &Path, args: &[&str]) -> Value {
        let (code, v) = self.run_in(dir, &[], args);
        assert_eq!(code, 0, "spruce {args:?}: {v:#}");
        v
    }

    fn git(&self, args: &[&str]) -> String {
        self.env.git(&self.app, args)
    }

    /// A finished task without a commit.
    fn task(&self, name: &str) {
        self.open(name);
        self.ok(&["close", name]);
    }

    fn open(&self, name: &str) {
        self.ok(&["start", "--name", name, name]);
        self.git(&["checkout", "-q", "--detach"]);
    }

    /// When the record of a task was last written (unix seconds).
    fn written(&self, task: &str) -> i64 {
        self.git(&["log", "-1", "--format=%ct", &format!("refs/spruce/branches/{task}")]).parse().unwrap()
    }

    fn step_of(&self, faults: &str, session: &str, v: Value) -> (i32, Value) {
        let mut step = json!({ "kind": "message", "summary": "m", "data": { "text": TALK } });
        step.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        let mut c = self.cmd(&self.app, &["journal", "record", "--session", session, "-"]);
        c.env("SPRUCE_TEST_JOURNAL", faults).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), step.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (out.status.code().unwrap_or(-1), serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
    }

    /// A step of `session` for `task` at `time`.
    fn step(&self, session: &str, task: &str, time: &str) {
        let (code, v) = self.step_of("", session, json!({ "branch": task, "time": time }));
        assert_eq!(code, 0, "{v:#}");
    }

    /// The git database with the refs of the journals.
    fn store(&self) -> PathBuf {
        if self.mode != "remote" {
            return self.app.clone();
        }
        let all = std::fs::read_dir(self.app.join(".git/spruce/journal-remotes")).unwrap();
        all.flatten().map(|e| e.path()).next().unwrap()
    }

    /// The server of the journals.
    fn server(&self) -> PathBuf {
        self.env.root.join(if self.mode == "remote" { "journal.git" } else { "origin.git" })
    }

    /// Send the journals of these sessions, as a push of spruce does.
    fn send(&self, sessions: &[&str]) {
        if self.mode == "local" {
            return;
        }
        let remote = if self.mode == "remote" { "journal" } else { "origin" };
        for s in sessions {
            let name = format!("refs/spruce/journal/{s}");
            self.env.git(&self.store(), &["push", "-q", self.server().to_str().unwrap(), &format!("{name}:{name}")]);
            let tracking = format!("refs/spruce/remotes/{remote}/journal/{s}");
            self.env.git(&self.store(), &["update-ref", &tracking, &name]);
        }
    }

    fn auto_at(&self, at: &str, more: &[&str]) -> (i32, Value) {
        self.run_in(&self.app, &[], &[&["journal", "prune", "--auto", "--now", at], more].concat())
    }

    fn auto(&self, at: i64) -> Value {
        let (code, v) = self.auto_at(&at.to_string(), &[]);
        assert_eq!(code, 0, "{v:#}");
        v
    }

    fn preview(&self, at: i64) -> Value {
        let (code, v) = self.auto_at(&at.to_string(), &["--dry-run"]);
        assert_eq!(code, 0, "{v:#}");
        v
    }

    fn sessions_in(&self, dir: &Path) -> Vec<String> {
        let v = self.ok_in(dir, &["journal", "sessions"]);
        let mut all: Vec<String> =
            v["sessions"].as_array().unwrap().iter().map(|s| s["session"].as_str().unwrap().to_string()).collect();
        all.sort();
        all
    }

    fn sessions(&self) -> Vec<String> {
        self.sessions_in(&self.app)
    }

    fn on_server(&self) -> Vec<String> {
        let out = self.env.git(&self.server(), &["for-each-ref", "--format=%(refname)", "refs/spruce/journal/"]);
        out.lines().map(|l| l.rsplit('/').next().unwrap().to_string()).collect()
    }

    fn spruce_file(&self, name: &str) -> PathBuf {
        self.app.join(".git/spruce").join(name)
    }

    /// The names of what is in `.git/spruce`.
    fn files(&self) -> BTreeSet<String> {
        let all = std::fs::read_dir(self.spruce_file("")).unwrap().flatten();
        all.map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    }

    /// Whether a prune of this clone was begun and not finished.
    fn unfinished(&self) -> bool {
        self.files().iter().any(|f| f.starts_with("prune-unfinished-"))
    }

    fn log(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.spruce_file("journal-prune.log")).unwrap_or_default();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

fn named(v: &Value, key: &str) -> Vec<String> {
    let mut all: Vec<String> =
        v[key].as_array().unwrap().iter().map(|s| s["session"].as_str().unwrap().to_string()).collect();
    all.sort();
    all
}

fn kinds(v: &Value) -> Vec<(String, String)> {
    let of = |s: &Value, k: &str| s[k].as_str().unwrap().to_string();
    let mut all: Vec<_> = v["kept"].as_array().unwrap().iter().map(|s| (of(s, "session"), of(s, "kind"))).collect();
    all.sort();
    all
}

fn none() -> Vec<String> {
    vec![]
}

fn wait_for(path: &Path) {
    let start = std::time::Instant::now();
    while !path.exists() {
        assert!(start.elapsed().as_secs() < 30, "{} does not come", path.display());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn until(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(start.elapsed().as_secs() < 30, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

// ---- limits ----

#[test]
fn thirty_days_from_the_last_event_or_the_end_of_the_task() {
    for mode in MODES {
        let w = World::new(mode, "prune_local = true");
        w.task("t1");
        let ended = w.written("t1");
        w.step("by-task", "t1", OLD);
        w.step("by-event", "t1", &iso(ended + 5 * DAY));
        w.send(&["by-task", "by-event"]);
        let v = w.auto(ended + 30 * DAY - 1);
        assert_eq!(named(&v, "pruned"), none(), "{mode}: {v:#}");
        assert_eq!(kinds(&v), [("by-event".into(), "recent".into()), ("by-task".into(), "recent".into())], "{mode}");
        // to the second
        let v = w.auto(ended + 30 * DAY);
        assert_eq!(named(&v, "pruned"), ["by-task"], "{mode}: {v:#}");
        assert_eq!((&v["pruned"][0]["because"], &v["pruned"][0]["where"]), (&json!("age"), &json!("here")));
        assert_eq!(v["pruned"][0]["idle_since"], iso(ended), "{mode}");
        assert_eq!(named(&w.auto(ended + 35 * DAY - 1), "pruned"), none(), "{mode}");
        assert_eq!(named(&w.auto(ended + 35 * DAY), "pruned"), ["by-event"], "{mode}");
        assert_eq!(w.sessions(), none(), "{mode}");
    }
}

/// A record that changes after its task ended does not make the task end again; one that was opened again does.
#[test]
fn the_end_of_a_task_is_when_it_was_merged_or_closed() {
    let w = World::new("local", "prune_local = true");
    w.task("t1");
    let ended = w.written("t1");
    w.step("s1", "t1", OLD);
    let name = "refs/spruce/branches/t1";
    let next = |tree: &str, days: i64| {
        let when = format!("{} +0000", ended + days * DAY);
        let mut c = w.env.cmd("git", &w.app, &["commit-tree", tree, "-p", name, "-m", "later"]);
        let out = c.env("GIT_COMMITTER_DATE", &when).env("GIT_AUTHOR_DATE", &when).output().unwrap();
        w.git(&["update-ref", name, String::from_utf8_lossy(&out.stdout).trim()]);
    };
    let (closed, open) =
        (w.git(&["rev-parse", &format!("{name}^{{tree}}")]), w.git(&["rev-parse", &format!("{name}~1^{{tree}}")]));
    next(&closed, 10);
    assert_eq!(named(&w.preview(ended + 30 * DAY), "pruned"), ["s1"]);
    next(&open, 11);
    assert_eq!(kinds(&w.preview(ended + 60 * DAY)), [("s1".to_string(), "open".to_string())]);
    next(&closed, 12);
    assert_eq!(named(&w.preview(ended + 42 * DAY - 1), "pruned"), none());
    assert_eq!(named(&w.preview(ended + 42 * DAY), "pruned"), ["s1"]);
}

/// Four sessions of about the same size, `s1` idle for longest.
fn sized(mode: &str) -> (World, i64) {
    let w = World::new(mode, "prune_local = true");
    w.task("t1");
    let ended = w.written("t1");
    for i in 1..=4 {
        let data = json!({ "text": noise(i, 12_000) });
        let v = json!({ "branch": "t1", "time": iso(ended + i as i64 * 3600), "data": data });
        assert_eq!(w.step_of("", &format!("s{i}"), v).0, 0);
    }
    w.send(&["s1", "s2", "s3", "s4"]);
    (w, ended)
}

#[test]
fn each_limit_alone_and_both_together_oldest_first() {
    for mode in MODES {
        let (w, ended) = sized(mode);
        let size = w.ok(&["journal", "stats"])["size_bytes"].as_u64().unwrap();
        let soon = ended + DAY;
        let set = |more: String| w.set(&format!("prune_local = true\n{more}"));
        // no limit: nothing, however long ago
        set("prune_after = 0".into());
        assert_eq!(named(&w.preview(ended + 9999 * DAY), "pruned"), none(), "{mode}");
        // the size alone: as many as it takes, those idle for longest
        set(format!("prune_after = \"0\"\nprune_max_bytes = {}", size - 100));
        let v = w.preview(soon);
        assert_eq!(named(&v, "pruned"), ["s1"], "{mode}: {v:#}");
        assert_eq!((&v["pruned"][0]["because"], &v["here"]["size_bytes"]), (&json!("size"), &json!(size)), "{mode}");
        set(format!("prune_after = 0\nprune_max_bytes = {}", size / 2 + 2000));
        assert_eq!(named(&w.preview(soon), "pruned"), ["s1", "s2"], "{mode}");
        // as much as there is: not over it
        set(format!("prune_after = 0\nprune_max_bytes = {size}"));
        assert_eq!(named(&w.preview(soon), "pruned"), none(), "{mode}");
        // the age alone
        set("prune_after = \"22h\"".into());
        let v = w.preview(soon);
        assert_eq!(named(&v, "pruned"), ["s1", "s2"], "{mode}: {v:#}");
        // both: the age first, then the size as far as it is still needed
        set(format!("prune_after = \"22h\"\nprune_max_bytes = {}", size / 2 + 2000));
        assert_eq!(named(&w.preview(soon), "pruned"), ["s1", "s2"], "{mode}");
        set(format!("prune_after = \"22h\"\nprune_max_bytes = {}", size / 4 + 2000));
        let v = w.preview(soon);
        let why: Vec<&str> = v["pruned"].as_array().unwrap().iter().map(|s| s["because"].as_str().unwrap()).collect();
        assert_eq!((named(&v, "pruned").len(), why), (3, vec!["age", "age", "size"]), "{mode}: {v:#}");

        // what was announced is what is done, and what `stats` says after it
        let done = w.auto(soon);
        assert_eq!(named(&done, "pruned"), named(&v, "pruned"), "{mode}");
        assert_eq!(done["here"], v["here"], "{mode}");
        assert_eq!(w.sessions(), ["s4"], "{mode}");
        let after = w.ok(&["journal", "stats"])["size_bytes"].as_u64().unwrap();
        let said = v["here"]["size_after_bytes"].as_u64().unwrap();
        // (ordinary files: the store has some of its own)
        assert!(after <= said && said - after < 200, "{mode}: {after} {said}");
    }
}

#[test]
fn what_is_shared_with_the_code_or_another_session_gives_nothing_back() {
    let w = World::new("normal", "prune_after = 0\nprune_max_bytes = 1");
    let big = noise(7, 30_000);
    // a file of the code, and one that two sessions have
    std::fs::write(w.app.join("code.txt"), &big).unwrap();
    w.ok(&["start", "--name", "t0", "T"]);
    w.ok(&["commit"]);
    w.git(&["checkout", "-q", "--detach"]);
    w.ok(&["close", "t0"]);
    std::fs::write(w.app.join("both.txt"), noise(8, 30_000)).unwrap();
    w.task("t1");
    let ended = w.written("t1");
    for (i, s) in ["s1", "s2"].iter().enumerate() {
        let v = json!({ "branch": "t1", "time": iso(ended + i as i64), "worktree": "." });
        assert_eq!(w.step_of("", s, v).0, 0);
    }
    w.send(&["s1", "s2"]);
    let v = w.preview(ended + DAY);
    let bytes: Vec<u64> = v["pruned"].as_array().unwrap().iter().map(|s| s["bytes"].as_u64().unwrap()).collect();
    assert!(bytes[0] < 3_000 && bytes[1] > 20_000, "the last of them gives the shared file back: {v:#}");
    assert_eq!(v["here"]["estimated_bytes"], bytes.iter().sum::<u64>(), "{v:#}");
}

#[test]
fn settings_that_are_not_valid_delete_nothing() {
    let w = World::new("normal", "");
    w.task("t1");
    w.step("s1", "t1", OLD);
    w.send(&["s1"]);
    let later = (now() + 99 * DAY).to_string();
    for bad in [
        "prune_after = \"soon\"",
        "prune_after = -1",
        "prune_max_bytes = \"1GB\"",
        "prune_max_bytes = -1",
        "prune_local = \"yes\"",
        "prune_remote_after = true",
        "prune_remote_max_bytes = 1.5",
    ] {
        w.set(bad);
        let key = bad.split(' ').next().unwrap();
        for more in [&[][..], &["--dry-run"]] {
            let (code, v) = w.auto_at(&later, more);
            assert_eq!((code, &v["error"]["kind"]), (2, &json!("bad_journal_prune")), "{bad}: {v:#}");
            assert!(v["error"]["message"].as_str().unwrap().contains(key), "{v:#}");
        }
        // everything else goes on, and `doctor` says it
        std::fs::write(w.spruce_file("journal-prune"), "1\n").unwrap();
        w.ok(&["status"]);
        assert_eq!(std::fs::read_to_string(w.spruce_file("journal-prune")).unwrap(), "1\n", "nothing was launched");
        let v = w.ok(&["doctor"]);
        assert!(v["journal_space"]["settings_error"].as_str().unwrap().contains(key), "{v:#}");
    }
    assert_eq!((w.sessions(), w.on_server()), (vec!["s1".to_string()], vec!["s1".to_string()]));
    assert!(w.log().is_empty() && !w.spruce_file("journal-summaries").exists());
}

// ---- what stays ----

#[test]
fn what_keeps_a_session_even_over_the_limit() {
    for mode in MODES {
        // both limits are far exceeded
        let w = World::new(mode, "prune_local = true\nprune_max_bytes = 1");
        for t in ["done", "again"] {
            w.task(t);
        }
        w.open("open");
        w.step("goes", "done", OLD);
        w.step("open", "open", OLD);
        w.step("mixed", "done", OLD);
        w.step("mixed", "open", OLD);
        w.step("unknown", "nobody-knows", OLD);
        w.step("no-task", "main", OLD);
        let keep = json!({ "branch": "done", "time": OLD, "keep": true });
        assert_eq!(w.step_of("", "kept", keep).0, 0);
        w.step("pending", "done", OLD);
        w.step("damaged", "done", OLD);
        w.step("damaged", "done", OLD);
        w.step("damaged", "done", OLD);
        w.send(&["goes", "open", "mixed", "unknown", "no-task", "kept", "pending", "damaged"]);
        let mut want: Vec<(&str, &str)> = vec![
            ("kept", "keep"),
            ("mixed", "open"),
            ("no-task", "no_task"),
            ("open", "open"),
            ("pending", "pending"),
            ("unknown", "unknown"),
        ];
        match mode {
            "local" => {
                std::fs::write(w.spruce_file("journal-local/sessions/damaged/00000002/event.json"), "{").unwrap();
                want.push(("damaged", "unreadable"));
            }
            _ => {
                // the server has it without its last step
                w.step("damaged", "done", OLD);
                want.push(("damaged", "unsent"));
                w.step("never-sent", "done", OLD);
                want.push(("never-sent", "not_on_server"));
            }
        }
        want.sort();
        let want: Vec<(String, String)> = want.into_iter().map(|(a, b)| (a.into(), b.into())).collect();
        // (the last thing: every command that succeeds publishes what waits)
        let (code, v) = w.step_of("publish=enospc", "pending", json!({ "branch": "done", "time": OLD }));
        assert_eq!(code, 0, "{v:#}");
        let at = (now() + 99 * DAY).to_string();
        let run = |more: &[&str]| {
            w.run_in(
                &w.app,
                &[("SPRUCE_TEST_JOURNAL", "publish=enospc")],
                &[&["journal", "prune", "--auto", "--now", &at], more].concat(),
            )
        };
        let (code, v) = run(&["--dry-run"]);
        assert_eq!((code, kinds(&v)), (0, want.clone()), "{mode}: {v:#}");
        assert!(v["here"]["unavoidable_excess_bytes"].as_u64().unwrap() > 0, "{mode}: {v:#}");
        let (code, v) = run(&[]);
        if mode == "local" {
            // the contents of a journal that cannot be read are not swept: that is told
            assert_eq!((code, &v["error"]["kind"]), (1, &json!("prune_incomplete")), "{v:#}");
        } else {
            assert_eq!((code, kinds(&v), named(&v, "pruned")), (0, want.clone(), vec!["goes".into()]), "{mode}: {v:#}");
        }
        let stay: BTreeSet<String> = want.iter().map(|(s, _)| s.clone()).collect();
        assert_eq!(w.sessions().into_iter().collect::<BTreeSet<_>>(), stay, "{mode}");
        // what waited is there
        let v = w.ok(&["journal", "list", "--session", "pending"]);
        assert_eq!(v["events"].as_array().unwrap().len(), 2, "{mode}: {v:#}");
    }
}

#[test]
fn local_mode_needs_permission() {
    let w = World::new("local", "");
    w.task("t1");
    w.step("s1", "t1", OLD);
    let later = now() + 99 * DAY;
    assert_eq!(kinds(&w.preview(later)), [("s1".to_string(), "permission".to_string())]);
    w.auto(later);
    assert_eq!(w.sessions(), ["s1"]);
    // a person who asks for it gives it
    w.ok(&["journal", "prune", "--older-than", "0s"]);
    assert_eq!(w.sessions(), none());
}

#[test]
fn only_what_the_server_has_now_goes() {
    for mode in ["normal", "remote"] {
        let w = World::new(mode, "");
        w.task("t1");
        let later = now() + 99 * DAY;
        for s in ["gone-there", "older-there", "copy-there", "whole"] {
            w.step(s, "t1", OLD);
        }
        w.send(&["gone-there", "older-there", "copy-there", "whole"]);
        let (server, store) = (w.server(), w.store());
        // this clone believes that the server has all of them
        w.env.git(&server, &["update-ref", "-d", "refs/spruce/journal/gone-there"]);
        w.env.git(&server, &["update-ref", "refs/spruce/journal-meta/copy-there", "refs/spruce/journal/copy-there"]);
        w.env.git(&server, &["update-ref", "-d", "refs/spruce/journal/copy-there"]);
        let before = w.env.git(&server, &["rev-parse", "refs/spruce/journal/older-there"]);
        w.step("older-there", "t1", OLD);
        w.send(&["older-there"]);
        w.env.git(&server, &["update-ref", "refs/spruce/journal/older-there", &before]);
        let v = w.preview(later);
        assert_eq!(named(&v, "pruned"), ["whole"], "{mode}: {v:#}");
        let want = [("copy-there", "metadata_only"), ("gone-there", "not_on_server"), ("older-there", "not_on_server")];
        assert_eq!(kinds(&v), want.map(|(a, b)| (a.to_string(), b.to_string())), "{mode}");

        // it does not answer: nothing goes
        let away = server.with_extension("away");
        std::fs::rename(&server, &away).unwrap();
        let v = w.auto(later);
        assert_eq!((named(&v, "pruned"), &v["here"]["server_checked"]), (none(), &json!(false)), "{mode}: {v:#}");
        assert!(kinds(&v).contains(&("whole".into(), "server_unavailable".into())), "{mode}: {v:#}");
        assert_eq!(w.sessions().len(), 4, "{mode}");
        assert!(w.log().last().unwrap()["outcome"].as_str().unwrap().starts_with("failed"), "{mode}");
        std::fs::rename(&away, &server).unwrap();
        let refs = |d: &Path| w.env.git(d, &["for-each-ref"]);
        let there = refs(&server);
        assert_eq!(named(&w.auto(later), "pruned"), ["whole"], "{mode}");
        assert_eq!(refs(&server), there, "{mode}: nothing was sent or deleted there");
        assert!(refs(&store).contains("journal/gone-there"), "{mode}");
    }
}

#[test]
fn a_task_that_was_opened_again_on_the_server_keeps_the_session() {
    let w = World::new("normal", "");
    w.task("t1");
    w.step("s1", "t1", OLD);
    w.send(&["s1"]);
    let name = "refs/spruce/branches/t1";
    let open = w.git(&["commit-tree", &format!("{name}~1^{{tree}}"), "-p", name, "-m", "open"]);
    w.git(&["push", "-q", "origin", &format!("{open}:{name}")]);
    let v = w.auto(now() + 99 * DAY);
    assert_eq!(kinds(&v), [("s1".to_string(), "unknown".to_string())], "{v:#}");
}

// ---- writers ----

/// The prune is held right before `point`, and `f` does something meanwhile.
fn meanwhile(w: &World, point: &str, at: i64, f: impl FnOnce()) -> (i32, Value) {
    let go = w.env.root.join("go");
    let faults = format!("{point}=wait:{}", go.display());
    std::thread::scope(|s| {
        let args = ["journal", "prune", "--auto", "--now", &at.to_string()].map(String::from);
        let t = s.spawn(move || {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            w.run_in(&w.app, &[("SPRUCE_TEST_JOURNAL", &faults)], &args)
        });
        wait_for(&w.env.root.join("go.at"));
        f();
        std::fs::write(&go, "").unwrap();
        t.join().unwrap()
    })
}

#[test]
fn what_changes_while_it_is_judged_stays() {
    for mode in MODES {
        for case in ["published", "accepted", "opened"] {
            let w = World::new(mode, "prune_local = true");
            w.task("t1");
            w.step("s1", "t1", OLD);
            w.step("s2", "t1", OLD);
            w.send(&["s1", "s2"]);
            let (code, v) = meanwhile(&w, "summary", now() + 99 * DAY, || match case {
                "opened" => {
                    let name = "refs/spruce/branches/t1";
                    let open = w.git(&["commit-tree", &format!("{name}~1^{{tree}}"), "-p", name, "-m", "open"]);
                    w.git(&["update-ref", name, &open]);
                }
                _ => {
                    let faults = if case == "accepted" { "publish=enospc" } else { "" };
                    assert_eq!(w.step_of(faults, "s1", json!({ "branch": "t1" })).0, 0);
                }
            });
            assert_eq!(code, 0, "{mode} {case}: {v:#}");
            let stay: Vec<&str> = if case == "opened" { vec!["s1", "s2"] } else { vec!["s1"] };
            assert_eq!(w.sessions(), stay, "{mode} {case}: {v:#}");
            assert!(kinds(&v).iter().all(|(_, k)| k == "changed"), "{mode} {case}: {v:#}");
            if case != "opened" {
                let v = w.ok(&["journal", "list", "--session", "s1"]);
                assert_eq!(v["events"].as_array().unwrap().len(), 2, "{mode} {case}: {v:#}");
            }
            assert_eq!(w.log().last().unwrap()["outcome"], "partial", "{mode} {case}");
        }
    }
}

/// The deletion has begun: a step that comes now is accepted when it is over, and begins the session anew.
#[test]
fn a_step_during_the_deletion_is_not_lost() {
    for mode in MODES {
        let w = World::new(mode, "prune_local = true");
        w.task("t1");
        w.step("s1", "t1", OLD);
        w.send(&["s1"]);
        let mut writer = None;
        let (code, v) = meanwhile(&w, "prune-refs", now() + 99 * DAY, || {
            let args = ["journal", "record", "--type", "note", "--session", "s1", "--summary", "late", "--no-snapshot"];
            let child = w.cmd(&w.app, &args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            writer = Some(child);
        });
        assert_eq!((code, named(&v, "pruned")), (0, vec!["s1".to_string()]), "{mode}: {v:#}");
        assert!(writer.unwrap().wait().unwrap().success(), "{mode}");
        w.ok(&["status"]);
        let v = w.ok(&["journal", "list", "--session", "s1"]);
        assert_eq!(
            v["events"].as_array().unwrap().iter().map(|e| &e["summary"]).collect::<Vec<_>>(),
            ["late"],
            "{mode}"
        );
        assert_eq!(v["unrecorded"][0]["skipped"], 0, "{mode}: {v:#}");
    }
}

// ---- failures ----

#[test]
fn without_a_summary_the_journal_stays() {
    for mode in MODES {
        let w = World::new(mode, "prune_local = true");
        w.task("t1");
        w.step("s1", "t1", OLD);
        w.send(&["s1"]);
        let full = [("SPRUCE_TEST_JOURNAL", "summary=enospc")];
        let at = (now() + 99 * DAY).to_string();
        let (code, v) = w.run_in(&w.app, &full, &["journal", "prune", "--auto", "--now", &at]);
        assert_eq!((code, kinds(&v)), (0, vec![("s1".into(), "summary_failed".into())]), "{mode}: {v:#}");
        let (code, v) = w.run_in(&w.app, &full, &["journal", "prune", "--older-than", "0s"]);
        assert_eq!((code, &v["error"]["kind"]), (1, &json!("summary_failed")), "{mode}: {v:#}");
        assert_eq!(w.sessions(), ["s1"], "{mode}");
        assert_eq!(named(&w.auto(now() + 99 * DAY), "pruned"), ["s1"], "{mode}");
    }
}

#[test]
fn a_prune_that_is_stopped_or_fails_half_way_is_finished_by_the_next() {
    for mode in MODES {
        for faults in ["prune-files=enospc", "prune-files=exit", "prune-refs=exit"] {
            let w = World::new(mode, "prune_local = true");
            w.task("t1");
            let rows = json!([{ "model": "claude-sonnet-5", "input": 100, "requests": 1, "branch": "t1" }]);
            let v = json!({ "kind": "usage", "branch": "t1", "time": OLD, "data": { "rows": rows } });
            assert_eq!(w.step_of("", "s1", v).0, 0);
            w.send(&["s1"]);
            let at = (now() + 99 * DAY).to_string();
            let env = [("SPRUCE_TEST_JOURNAL", faults)];
            let (code, v) = w.run_in(&w.app, &env, &["journal", "prune", "--auto", "--now", &at]);
            match faults {
                "prune-files=enospc" => {
                    assert_eq!((code, &v["error"]["kind"]), (1, &json!("prune_incomplete")), "{mode}: {v:#}");
                    assert_eq!(w.log().last().unwrap()["outcome"], "incomplete", "{mode}");
                }
                _ => assert_eq!(code, 86, "{mode} {faults}: {v:#}"),
            }
            assert!(w.unfinished(), "{mode} {faults}");
            let tokens = |when: &str| {
                let v = w.ok(&["usage"]);
                assert_eq!(v["total"]["input"], 100, "{mode} {faults}, {when}: {v:#}");
            };
            tokens("half way");
            w.auto(now() + 99 * DAY);
            tokens("at the end");
            assert_eq!(w.sessions(), none(), "{mode} {faults}");
            assert!(!w.unfinished(), "{mode} {faults}");
        }
    }
}

// ---- history ----

/// A landed task with two sessions, of which `s1` wrote the lines of `f.txt`, and their tokens. Returns what `usage`
/// is asked and the answers.
fn history(w: &World) {
    let usage = |model: &str, input: u64, time: &str| {
        let rows = json!([{ "model": model, "input": input, "output": 7, "requests": 1, "branch": "t1" }]);
        json!({ "kind": "usage", "branch": "t1", "time": time, "data": { "rows": rows } })
    };
    w.ok(&["start", "--name", "t1", "Task one"]);
    let put = |s: &str, v: Value| assert_eq!(w.step_of("", s, v).0, 0);
    put("s1", json!({ "kind": "prompt", "branch": "t1", "time": "2026-01-01T00:00:00Z", "data": { "prompt": TALK } }));
    std::fs::write(w.app.join("f.txt"), "fn first() {\n    let value = 1;\n}\n").unwrap();
    put(
        "s1",
        json!({ "kind": "tool", "branch": "t1", "time": "2026-01-01T00:01:00Z", "worktree": ".",
                      "summary": TALK, "data": { "tool": "Edit", "input": TALK } }),
    );
    put("s1", usage("claude-sonnet-5", 1000, "2026-01-01T00:02:00Z"));
    std::fs::write(w.app.join("f.txt"), "fn first() {\n    let value = 1;\n}\nfn second() {}\n").unwrap();
    put(
        "s2",
        json!({ "kind": "tool", "branch": "t1", "time": "2026-02-01T00:01:00Z", "worktree": ".",
                      "summary": TALK, "data": { "tool": "Write", "input": TALK } }),
    );
    put("s2", usage("claude-opus-5", 500, "2026-02-01T00:02:00Z"));
    w.ok(&["commit"]);
    w.ok(&["finish", "--desc", "Adds functions"]);
    w.ok(&["merge", "t1"]);
    w.git(&["checkout", "-q", "--detach", "origin/main"]);
    w.send(&["s1", "s2"]);
}

/// The agent's transcript is read again after the prune: what it says was counted.
#[test]
fn a_transcript_that_is_read_again_counts_once() {
    for mode in MODES {
        let w = World::new(mode, "prune_local = true");
        w.task("t1");
        let reply = |id: &str, tokens: u64| {
            let usage = json!({ "input_tokens": tokens, "output_tokens": 1 });
            let message = json!({ "id": id, "model": "claude-sonnet-5", "content": [{ "type": "text", "text": id }],
                                  "usage": usage });
            json!({ "type": "assistant", "timestamp": OLD, "message": message }).to_string() + "\n"
        };
        let t = w.env.root.join("t.jsonl");
        std::fs::write(&t, reply("m1", 1000)).unwrap();
        w.step("s1", "t1", OLD);
        let resync = |w: &World| {
            w.run_in(&w.app, &[], &["journal", "resync", "--session", "s1", "--transcript", t.to_str().unwrap()])
        };
        let (code, v) = resync(&w);
        assert_eq!(code, 0, "{mode}: {v:#}");
        let tokens = || w.ok(&["usage"])["total"]["input"].clone();
        assert_eq!(tokens(), 1000, "{mode}");
        w.send(&["s1"]);
        assert_eq!(named(&w.auto(now() + 99 * DAY), "pruned"), ["s1"], "{mode}");
        assert_eq!(tokens(), 1000, "{mode}");
        resync(&w);
        assert_eq!(tokens(), 1000, "{mode}: read again");
        // the agent goes on
        std::fs::write(&t, reply("m1", 1000) + &reply("m2", 10)).unwrap();
        w.step("s1", "t1", &iso(now()));
        resync(&w);
        assert_eq!(tokens(), 1010, "{mode}: it went on");
    }
}

/// The machine went down during a prune: its lock holds nobody up.
#[test]
fn a_prune_that_was_killed_does_not_block_the_writers() {
    let w = World::new("local", "prune_local = true");
    w.task("t1");
    w.step("s1", "t1", OLD);
    w.step("s2", "t1", OLD);
    let at = (now() + 99 * DAY).to_string();
    let env = [("SPRUCE_TEST_JOURNAL", "prune-files=exit")];
    assert_eq!(w.run_in(&w.app, &env, &["journal", "prune", "--auto", "--now", &at]).0, 86);
    assert!(w.spruce_file("journal-local/prune.lock").exists());
    let start = std::time::Instant::now();
    std::thread::scope(|s| {
        for i in 0..6 {
            let w = &w;
            s.spawn(move || w.step(&format!("new{i}"), "t1", OLD));
        }
    });
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    assert_eq!(w.sessions().len(), 6);
    assert!(!w.spruce_file("journal-local/prune.lock").exists());
}

/// Everything the history says that a prune must not change.
fn told(w: &World, dir: &Path) -> Vec<Value> {
    let usage = |more: &[&str]| {
        let mut v = w.ok_in(dir, &[&["usage"], more].concat());
        v["recommended_next_commands"] = Value::Null;
        v
    };
    let mut all = vec![
        usage(&[]),
        usage(&["--branch", "t1"]),
        usage(&["--session", "s1"]),
        usage(&["--session", "s2"]),
        usage(&["--since", "2026-01-15"]),
        usage(&["--since", "2026-03-01"]),
    ];
    assert_eq!(all[0]["total"]["input"], 1500, "{:#}", all[0]);
    assert!(all[0]["total"]["cost_usd"].as_f64().unwrap() > 0.0);
    assert_eq!((&all[4]["total"]["input"], &all[5]["total"]["input"]), (&json!(500), &json!(0)), "{:#}", all[4]);
    all.push(w.ok_in(dir, &["log"])["commits"].clone());
    let mut list = w.ok_in(dir, &["branch", "list", "--all"]);
    list["fetched_secs_ago"] = Value::Null;
    all.push(list);
    for line in ["f.txt:1", "f.txt:2", "f.txt:3", "f.txt:4"] {
        let v = w.ok_in(dir, &["why", line]);
        let step = &v["step"];
        all.push(json!({ "commit": v["commit"], "title": v["title"], "branch": v["branch"], "from": v["branch_from"],
                         "session": step["session"], "source": step["source"], "seq": step["seq"],
                         "time": step["time"], "type": step["type"] }));
    }
    assert_eq!(all[9]["session"], "s1", "{:#}", all[9]);
    assert_eq!(all[11]["session"], "s2", "{:#}", all[11]);
    all
}

fn the_history_is_what_it_was(mode: &str) {
    let w = World::new(mode, "prune_local = true");
    history(&w);
    let before = told(&w, &w.app);
    let later = now() + 99 * DAY;
    assert_eq!(named(&w.auto(later), "pruned"), ["s1", "s2"], "{mode}");
    assert_eq!(w.sessions(), none(), "{mode}");
    assert_eq!(told(&w, &w.app), before, "{mode}");
    // it is said that there is no more
    let v = w.ok(&["why", "f.txt:2"]);
    assert_eq!((&v["step"]["details_removed"], &v["step"]["prompt"]), (&json!(true), &Value::Null), "{mode}: {v:#}");
    assert!(v["step"]["summary"].as_str().unwrap().contains("details removed by journal prune"), "{v:#}");
    assert_eq!(v["pruned_sessions"].as_array().unwrap().len(), 2, "{mode}: {v:#}");
    let text = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.app, &["why", "f.txt:2"]).output().unwrap().stdout;
    assert!(String::from_utf8_lossy(&text).contains("was pruned"), "{mode}");
    let v = w.ok(&["why", "f.txt"]);
    assert_eq!(v["tasks"][0]["pruned_sessions"].as_array().unwrap().len(), 2, "{mode}: {v:#}");
    let (code, v) = w.run_in(&w.app, &[], &["journal", "show", "1", "--session", "s1"]);
    assert!(code == 2 && v["error"]["message"].as_str().unwrap().contains("was pruned"), "{mode}: {v:#}");
    let mut kept = String::new();
    for f in std::fs::read_dir(w.spruce_file("journal-summaries")).unwrap().flatten() {
        for f in std::fs::read_dir(f.path()).unwrap().flatten() {
            kept += &std::fs::read_to_string(f.path()).unwrap();
        }
    }
    assert!(kept.contains("claude-opus-5") && !kept.contains(TALK) && !kept.contains("value"), "{mode}: {kept}");
    if mode == "local" {
        return;
    }

    // the full copies come back: nothing counts twice, and the details are there again
    let store = w.store();
    let from = w.server();
    w.env.git(&store, &["fetch", "-q", from.to_str().unwrap(), "refs/spruce/journal/*:refs/spruce/journal/*"]);
    assert_eq!((told(&w, &w.app), w.sessions().len()), (before.clone(), 2), "{mode}");
    assert_eq!(w.ok(&["why", "f.txt:2"])["step"]["details_removed"], false, "{mode}");
    // and go again
    assert_eq!(named(&w.auto(later), "pruned"), ["s1", "s2"], "{mode}");
    assert_eq!(told(&w, &w.app), before, "{mode}");
}

#[test]
fn the_history_is_what_it_was_normal() {
    the_history_is_what_it_was("normal");
}

#[test]
fn the_history_is_what_it_was_local() {
    the_history_is_what_it_was("local");
}

#[test]
fn the_history_is_what_it_was_remote() {
    the_history_is_what_it_was("remote");
}

#[test]
fn a_session_that_goes_on_after_a_prune_counts_once() {
    let w = World::new("local", "prune_local = true");
    history(&w);
    w.auto(now() + 99 * DAY);
    let rows = json!([{ "model": "claude-sonnet-5", "input": 30, "requests": 1, "branch": "t1" }]);
    let more = |data: Value| w.step_of("", "s1", json!({ "kind": "usage", "branch": "t1", "data": data }));
    assert_eq!(more(json!({ "rows": rows })).0, 0);
    assert_eq!(w.ok(&["usage"])["total"]["input"], 1530);
    assert_eq!(w.ok(&["usage", "--session", "s1"])["total"]["input"], 1030);
    // the whole transcript was counted once more
    let rows = json!([{ "model": "claude-sonnet-5", "input": 1030, "requests": 2, "branch": "t1" }]);
    assert_eq!(more(json!({ "rows": rows, "reset": true })).0, 0);
    assert_eq!(w.ok(&["usage"])["total"]["input"], 1530);
    w.auto(now() + 199 * DAY);
    assert_eq!((w.sessions(), &w.ok(&["usage"])["total"]["input"]), (none(), &json!(1530)));
}

// ---- the server ----

fn a_fresh_clone_has_the_history_of_a_pruned_server(mode: &str) {
    let w = World::new(mode, "prune_after = 0");
    history(&w);
    w.open("open");
    w.step("s3", "open", OLD);
    w.send(&["s3"]);
    let before = told(&w, &w.app);
    let later = now() + 99 * DAY;
    w.auto(later);
    assert_eq!(w.on_server(), ["s1", "s2", "s3"], "{mode}: only when it is asked for");
    w.set("prune_after = 0\nprune_remote_after = \"30d\"");
    let v = w.preview(later);
    assert_eq!((named(&v, "pruned"), w.on_server().len()), (vec!["s1".into(), "s2".into()], 3), "{mode}: {v:#}");
    assert_eq!((&v["pruned"][0]["where"], &v["server"]["enabled"]), (&json!("server"), &json!(true)), "{v:#}");
    let done = w.auto(later);
    assert_eq!((named(&done, "pruned"), &done["server"]), (named(&v, "pruned"), &v["server"]), "{mode}: {done:#}");
    assert_eq!((w.on_server(), w.sessions().len()), (vec!["s3".to_string()], 3), "{mode}: this clone keeps its own");
    assert_eq!(told(&w, &w.app), before, "{mode}");
    // what is there now says nothing of what was said
    let said = w.env.git(&w.server(), &["grep", "-a", "-h", "", "refs/spruce/summaries/journal"]);
    assert!(said.contains("claude-opus-5") && !said.contains(TALK), "{mode}: {said}");
    // and no push brings them back
    w.ok(&["start", "--name", "t9", "Next"]);
    w.ok(&["push"]);
    assert_eq!(w.on_server(), ["s3"], "{mode}");

    w.env.ok(&w.env.root, &["clone", w.env.root.join("origin.git").to_str().unwrap(), "fresh"]);
    let fresh = w.env.root.join("fresh");
    w.set_in(&fresh, mode, "");
    if mode == "remote" {
        // (it hears of the journal repository only now)
        w.env.always_fetch(&fresh);
        w.ok_in(&fresh, &["branch", "list"]);
    }
    assert_eq!(w.sessions_in(&fresh), ["s3"], "{mode}");
    let list = |v: &[Value]| -> Vec<Value> { v[..7].iter().chain(&v[8..]).cloned().collect() };
    assert_eq!(list(&told(&w, &fresh)), list(&before), "{mode}");
}

#[test]
fn a_fresh_clone_has_the_history_of_a_pruned_server_normal() {
    a_fresh_clone_has_the_history_of_a_pruned_server("normal");
}

#[test]
fn a_fresh_clone_has_the_history_of_a_pruned_server_remote() {
    a_fresh_clone_has_the_history_of_a_pruned_server("remote");
}

#[test]
fn a_size_limit_on_the_server() {
    let (w, ended) = sized("normal");
    let size = w.preview(ended)["here"]["size_bytes"].as_u64().unwrap();
    w.set(&format!("prune_after = 0\nprune_remote_max_bytes = {}", size / 2 + 2000));
    let v = w.auto(ended + DAY);
    assert_eq!((named(&v, "pruned"), w.on_server()), (vec!["s1".into(), "s2".into()], vec!["s3".into(), "s4".into()]));
    assert_eq!(v["server"]["unavoidable_excess_bytes"], 0, "{v:#}");
}

/// The server got another step after it was looked at: the push takes nothing, not even the others.
#[test]
fn a_server_that_moved_keeps_everything() {
    for case in ["moved", "refused"] {
        let w = World::new("normal", "prune_after = 0\nprune_remote_after = 1");
        w.task("t1");
        w.step("s1", "t1", OLD);
        w.step("s2", "t1", OLD);
        w.send(&["s1", "s2"]);
        let server = w.server();
        // (it refuses to delete any ref)
        let hook = server.join("hooks/update");
        let later = now() + 99 * DAY;
        let v = match case {
            "moved" => {
                let (code, v) = meanwhile(&w, "server-push", later, || {
                    let name = "refs/spruce/journal/s1";
                    let next = w.git(&["commit-tree", &format!("{name}^{{tree}}"), "-p", name, "-m", "x"]);
                    w.git(&["push", "-q", "origin", &format!("{next}:{name}")]);
                });
                assert_eq!(code, 0, "{v:#}");
                v
            }
            _ => {
                std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
                std::fs::write(&hook, "#!/bin/sh\ncase $3 in *[!0]*) ;; *) exit 1 ;; esac\n").unwrap();
                std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
                w.auto(later)
            }
        };
        assert_eq!((named(&v, "pruned"), w.on_server().len()), (none(), 2), "{case}: {v:#}");
        assert!(v["server"]["error"]["code"].is_string(), "{case}: {v:#}");
        assert_eq!(w.env.git(&server, &["for-each-ref", "refs/spruce/summaries"]), "", "{case}");
        assert!(w.log().last().unwrap()["outcome"].as_str().unwrap().starts_with("failed"), "{case}");
        let _ = std::fs::remove_file(&hook);
        assert_eq!(named(&w.auto(later), "pruned"), ["s1", "s2"], "{case}");
    }
}

#[test]
fn sources_that_are_not_active_are_left_alone() {
    let w = World::new("normal", "");
    w.task("t1");
    w.step("in-normal", "t1", OLD);
    w.send(&["in-normal"]);
    w.set_in(&w.app, "local", "");
    w.step("in-local", "t1", OLD);
    w.set_in(&w.app, "remote", "prune_after = 1\nprune_max_bytes = 1\nprune_remote_after = 1\nprune_local = true");
    let later = now() + 99 * DAY;
    let v = w.auto(later);
    assert_eq!((named(&v, "pruned"), named(&v, "kept")), (none(), none()), "{v:#}");
    assert_eq!((w.sessions(), w.on_server()), (vec!["in-local".into(), "in-normal".into()], vec!["in-normal".into()]));
    // by hand, each when it is named
    w.ok(&["journal", "prune", "--older-than", "0s", "--journal-source", "local"]);
    assert_eq!(w.sessions(), ["in-normal"]);
}

// ---- by hand, the preview, the record and doctor ----

#[test]
fn a_preview_changes_nothing() {
    for mode in MODES {
        let w = World::new(mode, "prune_local = true");
        w.task("t1");
        w.step("s1", "t1", OLD);
        w.send(&["s1"]);
        std::fs::write(w.spruce_file("journal-prune"), "17\n").unwrap();
        let state = || {
            let mut files = w.files();
            // (a cache may be written by whoever reads)
            files.remove("journal-cache");
            (files, w.sessions(), w.env.git(&w.store(), &["for-each-ref"]), w.env.git(&w.server(), &["for-each-ref"]))
        };
        let before = state();
        let v = w.preview(now() + 99 * DAY);
        assert_eq!(
            (named(&v, "pruned"), &v["pruned"][0]["outcome"]),
            (vec!["s1".into()], &json!("would_prune")),
            "{mode}"
        );
        assert!(v["pruned"][0]["bytes"].as_u64().unwrap() > 0, "{mode}: {v:#}");
        assert_eq!(state(), before, "{mode}");
        assert_eq!(std::fs::read_to_string(w.spruce_file("journal-prune")).unwrap(), "17\n", "{mode}");
    }
}

#[test]
fn the_record_and_doctor() {
    let w = World::new("normal", "prune_max_bytes = 5000000");
    w.task("t1");
    w.step("s1", "t1", OLD);
    w.step("s2", "t1", OLD);
    w.step("s3", "main", OLD);
    w.send(&["s1", "s3"]);
    let doctor = |w: &World| w.ok(&["doctor"])["journal_space"].clone();
    let space = doctor(&w);
    let stats = w.ok(&["journal", "stats"]);
    assert_eq!((&space["size_bytes"], &space["last_prune"]), (&stats["size_bytes"], &Value::Null), "{space:#}");
    assert_eq!(space["sources"][0]["size_bytes"], stats["sources"][0]["size_bytes"], "{space:#}");
    assert_eq!(space["settings"]["prune_after_secs"], 30 * DAY, "{space:#}");
    let later = now() + 99 * DAY;
    let v = w.auto(later);
    w.ok(&["journal", "prune", "--older-than", "0s"]);
    let log = w.log();
    assert_eq!(log.len(), 2, "{log:?}");
    let (auto, manual) = (&log[0], &log[1]);
    assert_eq!((&auto["date"], &auto["mode"], &auto["source"]), (&json!(iso(later)), &json!("auto"), &json!("normal")));
    assert_eq!((&auto["outcome"], &auto["bytes"]), (&json!("done"), &v["here"]["estimated_bytes"]), "{auto:#}");
    assert_eq!((&auto["sessions"][0]["session"], &auto["sessions"][0]["reason"]), (&json!("s1"), &json!("age")));
    assert_eq!(auto["kept"], json!({ "no_task": 1, "not_on_server": 1 }), "{auto:#}");
    assert_eq!((&manual["mode"], manual["sessions"].as_array().unwrap().len()), (&json!("manual"), 2), "{manual:#}");
    let text = std::fs::read_to_string(w.spruce_file("journal-prune.log")).unwrap();
    assert!(!text.contains(TALK), "{text}");
    let space = doctor(&w);
    assert_eq!(&space["last_prune"], manual);
    assert!(space["summary_bytes"].as_u64().unwrap() > 0, "{space:#}");
    let human = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.app, &["doctor"]).output().unwrap().stdout;
    let human = String::from_utf8_lossy(&human).into_owned();
    assert!(human.contains("journals: ") && human.contains("last journal prune: "), "{human}");
}

#[test]
fn by_hand_as_before() {
    let w = World::new("normal", "");
    w.task("t1");
    let ended = w.written("t1");
    w.step("s1", "t1", OLD);
    w.step("s2", "main", OLD);
    w.send(&["s1"]);
    let at = |t: i64, more: &[&str]| w.ok(&[&["journal", "prune", "--now", &t.to_string()], more].concat());
    // 30 days, from the end of the task too; a session without a task goes when a person says so
    assert_eq!(named(&at(ended + 30 * DAY - 1, &["--dry-run"]), "pruned"), ["s2"]);
    let v = at(ended + 30 * DAY, &["--dry-run"]);
    assert_eq!(named(&v, "pruned"), ["s1", "s2"]);
    for key in ["source", "dry_run", "remote", "older_than", "pruned", "kept", "state_files_removed", "still_on_remote"]
    {
        assert!(!v[key].is_null(), "{key}: {v:#}");
    }
    for key in ["session", "branches", "last", "events", "pending", "on_remote"] {
        assert!(!v["pruned"][0][key].is_null(), "{key}: {v:#}");
    }
    assert_eq!((&v["older_than"], &v["still_on_remote"]), (&json!("30d"), &json!(1)));
    for with in [&["--older-than", "1d"][..], &["--remote"], &["--journal-source", "normal"]] {
        let (code, _) = w.auto_at("1", with);
        assert_eq!(code, 2, "--auto {with:?}");
    }
    // here and on the server
    let v = at(ended + 40 * DAY, &["--older-than", "2w", "--remote"]);
    assert_eq!((named(&v, "pruned").len(), w.on_server(), w.sessions()), (2, none(), none()), "{v:#}");
    assert_eq!(
        w.env.git(&w.server(), &["for-each-ref", "--format=%(refname)", "refs/spruce/summaries"]),
        "refs/spruce/summaries/journal"
    );
}

fn safe_mode_prunes_too(mode: &str) {
    let w = World::new(mode, "prune_local = true\nprune_remote_after = 1");
    let config = w.spruce_file("config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("safe = true\n{text}")).unwrap();
    history(&w);
    let before = told(&w, &w.app);
    let v = w.auto(now() + 99 * DAY);
    assert_eq!((v["here"]["error"].clone(), v["server"]["error"].clone()), (Value::Null, Value::Null), "{v:#}");
    assert_eq!((w.sessions(), told(&w, &w.app)), (none(), before), "{mode}");
    if mode != "local" {
        assert_eq!(w.on_server(), none(), "{mode}: {v:#}");
    }
}

#[test]
fn safe_mode_prunes_too_normal() {
    safe_mode_prunes_too("normal");
}

#[test]
fn safe_mode_prunes_too_local() {
    safe_mode_prunes_too("local");
}

#[test]
fn safe_mode_prunes_too_remote() {
    safe_mode_prunes_too("remote");
}

// ---- in the background ----

/// The commands of a trace that git was run with.
fn git_calls(trace: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    let of = |l: &str| serde_json::from_str::<Value>(l).ok().filter(|v| v["event"] == "start");
    let argv = |v: Value| {
        v["argv"].as_array().unwrap()[1..].iter().map(|a| a.as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    text.lines().filter_map(of).map(argv).map(|a| a.join(" ")).collect()
}

/// [`git_calls`] when no more have come for a while.
fn quiet(trace: &Path) -> Vec<String> {
    let (mut calls, mut since) = (git_calls(trace), std::time::Instant::now());
    while since.elapsed().as_millis() < 700 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let more = git_calls(trace);
        if more.len() != calls.len() {
            (calls, since) = (more, std::time::Instant::now());
        }
    }
    calls
}

/// A stamp of long ago: the next command that looks hands a prune to the background.
fn make_due(w: &World) {
    std::fs::write(w.spruce_file("journal-prune"), "1\n").unwrap();
}

#[test]
fn commands_hand_it_over_and_do_not_wait() {
    let w = World::new("normal", "prune_after = \"1d\"");
    // (the first command of a clone starts the clock)
    let first: i64 = std::fs::read_to_string(w.spruce_file("journal-prune")).map_or(0, |s| s.trim().parse().unwrap());
    w.ok(&["status"]);
    let stamp = || std::fs::read_to_string(w.spruce_file("journal-prune")).unwrap().trim().parse::<i64>().unwrap();
    assert!(stamp() >= first && now() - stamp() < 60);
    w.task("t1");
    w.step("s1", "t1", OLD);
    w.send(&["s1"]);
    let (go, at) = (w.env.root.join("go"), w.env.root.join("go.at"));
    let faults = format!("gc=wait:{}", go.display());
    let trace = w.env.root.join("trace.json");
    // what the command does by itself: an hour has not passed
    let calls = |args: &[&str], due: bool| -> Vec<String> {
        let _ = (std::fs::remove_file(&trace), std::fs::remove_file(&at));
        let last = now() - if due { 3600 } else { 3000 };
        std::fs::write(w.spruce_file("journal-prune"), format!("{last}\n")).unwrap();
        let envs = [("SPRUCE_TEST_JOURNAL", faults.as_str()), ("GIT_TRACE2_EVENT", trace.to_str().unwrap())];
        let (code, v) = w.run_in(&w.app, &envs, args);
        assert_eq!(code, 0, "{args:?}: {v:#}");
        // the child is blocked: all there is by now is the command's own
        let calls = git_calls(&trace);
        if due {
            wait_for(&at);
            assert!(now() - stamp() < 60, "{args:?} took the hour");
        } else {
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!at.exists() && stamp() == last, "{args:?}");
        }
        calls
    };
    let count = |v: &[String]| {
        v.iter()
            .map(|c| c.split(' ').find(|a| !a.starts_with('-') && !a.contains('=')).unwrap_or("").to_string())
            .collect::<Vec<_>>()
    };
    for args in [&["status"][..], &["commit"]] {
        w.ok(&["start", "--name", &format!("for-{}", args[0]), "T"]);
        let (without, with) = (calls(args, false), calls(args, true));
        assert_eq!(count(&with), count(&without), "{args:?}: no git process more");
        assert!(!with.iter().any(|c| c.contains("ls-remote") || c.contains("rev-list --objects")), "{with:?}");
        w.git(&["checkout", "-q", "--detach"]);
    }
    // (`start` fetches by itself)
    let without = calls(&["start", "--name", "t3", "T"], false);
    w.git(&["checkout", "-q", "--detach"]);
    let with = calls(&["start", "--name", "t4", "T"], true);
    assert_eq!(count(&with), count(&without), "start: no git process more");
    // `serve` looks from a thread of its own. Whatever reads a journal or asks a server does it with git, and until
    // somebody asks for a page there is no git at all, due or not
    let serving = |due: bool| -> Viewer {
        let _ = (std::fs::remove_file(&trace), std::fs::remove_file(&at));
        let last = now() - if due { 3600 } else { 3000 };
        std::fs::write(w.spruce_file("journal-prune"), format!("{last}\n")).unwrap();
        let mut c = w.cmd(&w.app, &["serve", "--port", "0", "--fetch-interval", "0"]);
        c.env("SPRUCE_TEST_JOURNAL", &faults).env("GIT_TRACE2_EVENT", &trace);
        let serve = Viewer::start(c);
        if due {
            wait_for(&at);
            assert!(now() - stamp() < 60, "serve took the hour");
        }
        assert_eq!(quiet(&trace), none(), "serve, due: {due}");
        assert!(at.exists() == due && (due || stamp() == last), "serve");
        serve
    };
    drop(serving(false));
    let serve = serving(true);
    // it answers while the child is blocked; and the trace does show who looks at the journals: this page
    assert_eq!(serve.get("/").0, 200);
    let page = quiet(&trace);
    assert!(page.iter().any(|c| c.contains("refs/spruce/journal")), "{page:#?}");
    assert_eq!(w.sessions(), ["s1"], "nothing was done yet");
    // free: the task ended moments ago, so it stays; and with no age to speak of, it goes
    w.set("prune_after = \"1s\"");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(&go, "").unwrap();
    until("the background prunes it", || !w.log().is_empty() && w.sessions().is_empty());
    drop(serve);
}

#[test]
fn many_worktrees_launch_one_and_one_runs() {
    let w = World::new("normal", "");
    w.task("t1");
    w.step("s1", "t1", OLD);
    w.send(&["s1"]);
    let dirs: Vec<PathBuf> = (0..4)
        .map(|i| {
            let d = w.env.root.join(format!("wt{i}"));
            w.git(&["worktree", "add", "-q", "--detach", d.to_str().unwrap()]);
            d
        })
        .collect();
    // each child that begins makes a file of its own name wait: there is one
    let go = w.env.root.join("go");
    let faults = format!("gc=wait:{}", go.display());
    make_due(&w);
    let trace = w.env.root.join("children");
    std::fs::create_dir(&trace).unwrap();
    std::thread::scope(|s| {
        for d in &dirs {
            let (w, faults) = (&w, &faults);
            s.spawn(move || {
                for _ in 0..3 {
                    let (code, v) = w.run_in(d, &[("SPRUCE_TEST_JOURNAL", faults)], &["status"]);
                    assert_eq!(code, 0, "{v:#}");
                }
            });
        }
    });
    wait_for(&w.env.root.join("go.at"));
    let mine = format!("{}", w.env.root.display());
    let children = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter(|p| {
        let line = std::fs::read(p.path().join("cmdline")).unwrap_or_default();
        let at = std::fs::read_link(p.path().join("cwd")).unwrap_or_default();
        String::from_utf8_lossy(&line).contains("prune\0--auto") && at.starts_with(&mine)
    });
    if Path::new("/proc/self/cmdline").exists() {
        assert_eq!(children.count(), 1);
    }
    std::fs::write(&go, "").unwrap();

    // two at once: the second one leaves the work to the first
    let later = now() + 99 * DAY;
    let _ = (std::fs::remove_file(&go), std::fs::remove_file(w.env.root.join("go.at")));
    until("the background prune is over", || w.auto_at("1", &[]).1["busy"].is_null());
    let (code, v) = meanwhile(&w, "summary", later, || {
        let (code, v) = w.run_in(&dirs[0], &[], &["journal", "prune", "--auto", "--now", &later.to_string()]);
        assert_eq!((code, &v["busy"], named(&v, "pruned")), (0, &json!(true), none()), "{v:#}");
    });
    assert_eq!((code, named(&v, "pruned")), (0, vec!["s1".to_string()]), "{v:#}");
}

#[test]
fn what_is_off_is_not_launched() {
    let w = World::new("local", "");
    make_due(&w);
    let stamp = || std::fs::read_to_string(w.spruce_file("journal-prune")).unwrap();
    // `local` without the permission, and no limit at all
    w.ok(&["status"]);
    assert_eq!(stamp(), "1\n");
    w.set_in(&w.app, "normal", "prune_after = 0");
    w.ok(&["status"]);
    assert_eq!(stamp(), "1\n");
    w.set_in(&w.app, "normal", "prune_after = 0\nprune_remote_max_bytes = 9");
    w.ok(&["status"]);
    assert_ne!(stamp(), "1\n");
}

#[test]
fn the_documents_say_the_defaults() {
    let read = |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(f)).unwrap();
    let (readme, spec, json) = (read("README.md"), read("SPEC.md"), read("docs/json.md"));
    for (key, default) in [
        ("prune_after", "`\"30d\"`"),
        ("prune_max_bytes", "`0`"),
        ("prune_local", "`false`"),
        ("prune_remote_after", "`0`"),
        ("prune_remote_max_bytes", "`0`"),
    ] {
        let row = readme.lines().find(|l| l.starts_with(&format!("| `journal.{key}` |")));
        assert!(row.unwrap_or_else(|| panic!("README: {key}")).contains(default), "{row:?}");
        assert!(spec.contains(key), "SPEC: {key}");
    }
    for field in ["unavoidable_excess_bytes", "journal_space", "details_removed", "pruned_sessions", "server_checked"] {
        assert!(json.contains(field), "docs/json.md: {field}");
    }
}

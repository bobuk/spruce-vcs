//! Where journals go (`journal.mode`: normal, local, remote), through the CLI: every marker recorded in one mode is
//! looked for in every object (reachable or not, loose or packed) of the project's clone, the project's origin and the
//! journal repositories. Transports are local paths and mock ssh / https helpers: nothing leaves the machine.

mod common;
use common::*;
use std::collections::BTreeSet;

/// Where journals go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum M {
    Normal,
    Local,
    /// The first journal repository.
    A,
    /// The second one.
    B,
}

/// A project `app` with its origin, and two journal repositories.
struct World {
    env: Env,
    app: PathBuf,
    origin: PathBuf,
    ja: PathBuf,
    jb: PathBuf,
}

const OURS: [&str; 2] = [
    "+refs/spruce/journal/*:refs/spruce/remotes/origin/journal/*",
    "+refs/spruce/journal-meta/*:refs/spruce/remotes/origin/journal-meta/*",
];
const CUSTOM: &str = "+refs/notes/*:refs/notes/*";

impl World {
    fn new() -> World {
        let env = Env::new();
        let (app, origin) = (env.root.join("app"), env.root.join("origin.git"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("README.md"), "hi\n").unwrap();
        env.ok(&app, &["init", "--create-remote", origin.to_str().unwrap()]);
        let (ja, jb) = (env.root.join("journal-a.git"), env.root.join("journal-b.git"));
        for j in [&ja, &jb] {
            env.git(&env.root, &["init", "-q", "--bare", j.to_str().unwrap()]);
        }
        World { env, app, origin, ja, jb }
    }

    /// The personal `[journal]` of a clone.
    fn personal(&self, dir: &Path, journal: &str) {
        let f = dir.join(".git/spruce/config.toml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, format!("[journal]\n{journal}\n")).unwrap();
    }

    fn set(&self, dir: &Path, m: M) {
        self.personal(dir, &self.config(m));
    }

    fn config(&self, m: M) -> String {
        match m {
            M::Normal => "mode = \"normal\"".into(),
            M::Local => "mode = \"local\"".into(),
            M::A => format!("mode = \"remote\"\nremote = \"{}\"", self.ja.display()),
            M::B => format!("mode = \"remote\"\nremote = \"{}\"", self.jb.display()),
        }
    }

    /// spruce with `--json`: (exit code, the last line or the whole of stdout as JSON, stderr).
    fn run(&self, dir: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, Value, String) {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a);
        c.env_remove("SPRUCE_SESSION").env_remove("CLAUDECODE").envs(envs.iter().copied()).stdin(Stdio::null());
        let out = c.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let v = serde_json::from_str(&text)
            .or_else(|_| serde_json::from_str(text.lines().last().unwrap_or("")))
            .unwrap_or(Value::Null);
        (out.status.code().unwrap_or(-1), v, String::from_utf8_lossy(&out.stderr).into_owned())
    }

    fn ok(&self, dir: &Path, args: &[&str]) -> Value {
        let (code, v, err) = self.run(dir, &[], args);
        assert_eq!(code, 0, "spruce {args:?}: {v:#}\n{err}");
        v
    }

    fn fails(&self, dir: &Path, args: &[&str]) -> Value {
        let (code, v, err) = self.run(dir, &[], args);
        assert_ne!(code, 0, "spruce {args:?} should fail: {v:#}\n{err}");
        v["error"].clone()
    }

    fn active(&self, dir: &Path) -> String {
        let v = self.ok(dir, &["journal", "sources"]);
        let on: Vec<&Value> = v["sources"].as_array().unwrap().iter().filter(|s| s["active"] == true).collect();
        assert_eq!(on.len(), 1, "{v:#}");
        on[0]["id"].as_str().unwrap().to_string()
    }

    fn record(&self, dir: &Path, session: &str, text: &str) -> Value {
        let data = json!({ "text": text }).to_string();
        self.ok(
            dir,
            &["journal", "record", "--type", "message", "--session", session, "--summary", "m", "--data", &data],
        )
    }

    /// Every place a marker may be in now.
    fn places(&self) -> Places {
        let common = self.app.join(".git");
        let mut remotes = vec![];
        for e in std::fs::read_dir(common.join("spruce/journal-remotes")).into_iter().flatten().flatten() {
            remotes.push(e.path());
        }
        Places {
            project: self.objects(&common),
            origin: self.objects(&self.origin),
            local: files_under(&common.join("spruce/journal-local")),
            stores: remotes.iter().flat_map(|d| self.objects(d)).collect(),
            a: self.objects(&self.ja),
            b: self.objects(&self.jb),
        }
    }

    /// The bytes of every object of a git directory: unreachable and packed ones too, and the names of its refs.
    fn objects(&self, dir: &Path) -> Vec<u8> {
        let git = |args: &[&str]| self.env.cmd("git", dir, args).output().unwrap().stdout;
        let mut all = git(&["cat-file", "--batch-all-objects", "--batch", "--unordered"]);
        all.extend(git(&["for-each-ref"]));
        all
    }

    fn refs(&self, dir: &Path) -> Vec<String> {
        self.env.git(dir, &["for-each-ref", "--format=%(refname)"]).lines().map(String::from).collect()
    }

    /// Steps of a session in the first journal repository.
    fn sent(&self, session: &str) -> u64 {
        let tip = self.env.git(&self.ja, &["show", &format!("refs/spruce/journal/{session}:event.json")]);
        serde_json::from_str::<Value>(&tip).unwrap()["seq"].as_u64().unwrap()
    }

    fn refspecs(&self, dir: &Path) -> Vec<String> {
        self.env.git(dir, &["config", "--get-all", "remote.origin.fetch"]).lines().map(String::from).collect()
    }

    /// Nothing of any journal is in the project's clone or its origin.
    fn assert_clean(&self, dir: &Path, markers: &[&str], when: &str) {
        for d in [dir.join(".git"), self.origin.clone()] {
            let all = self.objects(&d);
            for m in markers {
                assert!(!contains(&all, m), "{when}: {m} is in the objects of {}", d.display());
            }
            let refs = self.refs(&d);
            // (the only thing kept of a remote besides journals: the records it has)
            let records = "refs/spruce/remotes/origin/records/";
            let of_remote = |r: &str| r.starts_with("refs/spruce/remotes/") && !r.starts_with(records);
            let bad: Vec<&String> = refs.iter().filter(|r| r.contains("journal") || of_remote(r)).collect();
            assert!(bad.is_empty(), "{when}: {bad:?} in {}", d.display());
            let log = self.env.git(&d, &["log", "--all", "--format=%B"]);
            assert!(!log.contains("Spruce-Journal"), "{when}: {log}");
        }
        let specs = self.refspecs(dir);
        assert!(!specs.iter().any(|s| s.contains("journal")), "{when}: {specs:?}");
    }
}

/// The bytes of each place.
struct Places {
    project: Vec<u8>,
    origin: Vec<u8>,
    local: Vec<u8>,
    stores: Vec<u8>,
    a: Vec<u8>,
    b: Vec<u8>,
}

impl Places {
    fn of(&self, marker: &str) -> BTreeSet<&'static str> {
        let all = [
            ("project", &self.project),
            ("origin", &self.origin),
            ("local", &self.local),
            ("store", &self.stores),
            ("a", &self.a),
            ("b", &self.b),
        ];
        all.iter().filter(|(_, d)| contains(d, marker)).map(|(n, _)| *n).collect()
    }
}

/// Where a marker recorded in mode `m` is after a push with `push = "all"`.
fn home(m: M) -> BTreeSet<&'static str> {
    match m {
        M::Normal => ["project", "origin"].into(),
        M::Local => ["local"].into(),
        M::A => ["store", "a"].into(),
        M::B => ["store", "b"].into(),
    }
}

fn contains(hay: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    let mut at = 0;
    while let Some(i) = hay[at..].iter().position(|b| *b == n[0]) {
        if hay[at + i..].starts_with(n) {
            return true;
        }
        at += i + 1;
    }
    false
}

fn files_under(d: &Path) -> Vec<u8> {
    let mut out = vec![];
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        out.extend(p.to_string_lossy().bytes());
        out.push(b'\n');
        if p.is_dir() { out.extend(files_under(&p)) } else { out.extend(std::fs::read(&p).unwrap_or_default()) }
    }
    out
}

fn events(v: &Value) -> &Vec<Value> {
    v["events"].as_array().unwrap()
}

// ---- spruce run ----

/// `spruce run` before and after a change of where journals go.
fn run_across(from: M, to: M) {
    let w = World::new();
    let app = &w.app;
    let tag = format!("{from:?}-{to:?}");
    let mark = |n: &str| format!("RUN-MARK-{tag}-{n}");
    let run = |envs: &[(&str, &str)], m: &str| {
        let (code, v, err) = w.run(app, envs, &["run", "--", "sh", "-c", "exit 7", m]);
        assert_eq!(code, 7, "{tag} {m}: {err}");
        assert_eq!(v["exit"], 7, "{tag} {m}: {v:#}");
        (v["journal"].clone(), err)
    };
    // one `run` event with this marker, and what it says
    let once = |session: &str, m: &str| {
        let v = w.ok(app, &["journal", "list", "--session", session]);
        let hits: Vec<&Value> =
            events(&v).iter().filter(|e| e["type"] == "run" && e["summary"].as_str().unwrap().contains(m)).collect();
        assert_eq!(hits.len(), 1, "{tag} {m} in {session}: {v:#}");
        let n = hits[0]["seq"].to_string();
        let show = w.ok(app, &["journal", "show", &n, "--session", session]);
        assert_eq!(show["event"]["data"]["exit"], 7, "{show:#}");
        assert_eq!(show["event"]["data"]["command"], json!(["sh", "-c", "exit 7", m]), "{show:#}");
    };

    w.set(app, from);
    let source = w.active(app);
    // no task: the session `spruce-run`
    let (j, _) = run(&[], &mark("fallback"));
    assert_eq!((&j["session"], &j["source"]), (&json!("spruce-run"), &json!(source)), "{tag}: {j}");
    w.ok(app, &["start", "--name", "t1", "T1"]);
    w.record(app, "s1", "hello");
    std::thread::sleep(std::time::Duration::from_millis(1100)); // events are told apart by the second
    let (j, _) = run(&[("SPRUCE_SESSION", "s2")], &mark("explicit"));
    assert_eq!(j["session"], "s2", "{tag}: {j}");
    // the newest session of the task
    let (j, _) = run(&[], &mark("task"));
    assert_eq!(j["session"], "s2", "{tag}: {j}");
    for (s, n) in [("spruce-run", "fallback"), ("s2", "explicit"), ("s2", "task")] {
        once(s, &mark(n));
    }
    w.ok(app, &["push"]);
    let p = w.places();
    for n in ["fallback", "explicit", "task"] {
        assert_eq!(p.of(&mark(n)), home(from), "{tag} {n}");
    }

    w.set(app, to);
    let now = w.active(app);
    assert_ne!(now, source);
    // the old session is not continued, and the command's result stays
    let (j, err) = run(&[("SPRUCE_SESSION", "s2")], &mark("refused"));
    assert!(j["session"].is_null() && j["error"].as_str().unwrap().contains("start a new session"), "{tag}: {j}");
    assert!(err.contains("the journal did not take the run"), "{tag}: {err}");
    // of the current task's sessions, only those of the active source count: there is none yet
    let (j, _) = run(&[], &mark("2-fallback"));
    assert_eq!((&j["session"], &j["source"]), (&json!("spruce-run"), &json!(now)), "{tag}: {j}");
    let (j, _) = run(&[("SPRUCE_SESSION", "s3")], &mark("2-explicit"));
    assert_eq!((&j["session"], &j["source"]), (&json!("s3"), &json!(now)), "{tag}: {j}");
    let (j, _) = run(&[], &mark("2-task"));
    assert_eq!((&j["session"], &j["source"]), (&json!("s3"), &json!(now)), "{tag}: {j}");
    w.ok(app, &["push"]);
    let p = w.places();
    assert_eq!(p.of(&mark("refused")), BTreeSet::new(), "{tag}");
    for n in ["2-fallback", "2-explicit", "2-task"] {
        assert_eq!(p.of(&mark(n)), home(to), "{tag} {n}");
    }
    // the old ones are where they were, and are read there, once
    for n in ["fallback", "explicit", "task"] {
        assert_eq!(p.of(&mark(n)), home(from), "{tag} {n} after the change");
    }
    once("s2", &mark("explicit"));
    once("s3", &mark("2-explicit"));
    // both sources have a `spruce-run`: it has to be named
    let e = w.fails(app, &["journal", "list", "--session", "spruce-run"]);
    assert_eq!(e["kind"], "ambiguous_session", "{tag}: {e}");
    once(&format!("{source}:spruce-run"), &mark("fallback"));
    once(&format!("{now}:spruce-run"), &mark("2-fallback"));
    let v = w.ok(app, &["journal", "list", "--session", "spruce-run", "--journal-source", &now]);
    assert_eq!((events(&v).len(), &v["source"]), (1, &json!(now)), "{tag}: {v:#}");
}

#[test]
fn runs_across_normal_and_local() {
    run_across(M::Normal, M::Local);
    run_across(M::Local, M::Normal);
}

#[test]
fn runs_across_normal_and_remote() {
    run_across(M::Normal, M::A);
    run_across(M::A, M::Normal);
}

#[test]
fn runs_across_local_and_remote() {
    run_across(M::Local, M::A);
    run_across(M::A, M::Local);
}

#[test]
fn runs_across_two_destinations() {
    run_across(M::A, M::B);
}

#[test]
fn a_run_with_an_invalid_configuration_is_recorded_nowhere() {
    let w = World::new();
    w.env.plain_remotes();
    let app = &w.app;
    w.ok(app, &["start", "--name", "t1", "T1"]);
    let bad = [
        ("mode = \"remote\"".to_string(), "no journal repository is configured"),
        ("mode = \"elsewhere\"".to_string(), "use \"normal\", \"local\" or \"remote\""),
        (format!("mode = \"remote\"\nremote = \"{}\"", w.origin.display()), "the project's own repository"),
        ("mode = \"remote\"\nremote = \"https://me:hunter2hunter2@example.com/j.git\"".to_string(), "credentials"),
    ];
    for (i, (config, says)) in bad.iter().enumerate() {
        w.personal(app, config);
        for envs in [vec![], vec![("SPRUCE_SESSION", "s1")]] {
            let m = format!("INVALID-MARK-{i}-{}", envs.len());
            let (code, v, err) = w.run(app, &envs, &["run", "--", "sh", "-c", "echo out; exit 5", &m]);
            assert_eq!((code, &v["exit"]), (5, &json!(5)), "{v:#}");
            assert!(v["journal"]["error"].as_str().unwrap().contains(says), "{v:#}");
            assert!(err.contains(says) && !err.contains("hunter2"), "{err}");
            assert_eq!(w.places().of(&m), BTreeSet::new());
        }
        // nor is anything else, and reading still works
        let e = w.fails(app, &["journal", "record", "--type", "message", "--session", "s1"]);
        assert!(e["message"].as_str().unwrap().contains(says) && !e.to_string().contains("hunter2"), "{e}");
        w.ok(app, &["journal", "sessions"]);
        let v = w.ok(app, &["journal", "sources"]);
        assert!(v["error"].as_str().unwrap().contains(says) && !v.to_string().contains("hunter2"), "{v:#}");
        // the code is published as ever; the journal says why it is not
        std::fs::write(app.join(format!("f{i}.txt")), "x\n").unwrap();
        w.ok(app, &["commit"]);
        let (code, v, err) = w.run(app, &[], &["push"]);
        assert_eq!(code, 0, "{v:#}");
        assert!(err.contains("journals were not pushed"), "{err}");
        assert_eq!(w.env.git(&w.origin, &["rev-parse", "refs/heads/t1"]), w.env.git(app, &["rev-parse", "t1"]));
    }
    assert!(!w.app.join(".git/spruce/journal-local").exists());
    assert!(!w.app.join(".git/spruce/journal-remotes").exists());
}

// ---- a whole task ----

/// The start of a prompt names the task it starts, which is published with the code: more than that is not.
const TASK: &str = "Write a file that says hello and nothing else, in the root folder of this repository";
const PROMPT: &str = "PROMPT-MARK-1";
const OUTPUT: &str = "OUTPUT-MARK-2";
const SNAP: &str = "SNAPSHOT-MARK-3";
const TRANSCRIPT: &str = "TRANSCRIPT-MARK-4";
const LATE: &str = "LATE-MARK-5";
const MARKS: [&str; 5] = [PROMPT, OUTPUT, SNAP, TRANSCRIPT, LATE];

/// An agent's task from the first prompt to the prune, in one mode. Private modes are checked after every step.
fn whole_task(m: M) {
    let w = World::new();
    let (env, app) = (&w.env, &w.app);
    env.git(app, &["config", "--add", "remote.origin.fetch", CUSTOM]);
    // `spruce init` wrote the journal refspecs of the normal mode
    assert!(OURS.iter().all(|s| w.refspecs(app).iter().any(|x| x == s)), "{:?}", w.refspecs(app));
    w.set(app, m);
    let clean = |when: &str| {
        if m != M::Normal {
            w.assert_clean(app, &MARKS, when);
        }
    };
    let t = env.root.join("t.jsonl");
    let line = |text: &str| {
        json!({ "type": "assistant", "timestamp": "2026-12-20T10:00:00Z",
                "message": { "id": text, "model": "claude-x", "content": [{ "type": "text", "text": text }] } })
        .to_string()
            + "\n"
    };
    std::fs::write(&t, line(TRANSCRIPT)).unwrap();
    let hook = |extra: Value| {
        let mut v = json!({ "session_id": "s1", "cwd": app, "transcript_path": t });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        env.hook(app, v);
    };
    let wrote = |file: &str| {
        hook(json!({ "hook_event_name": "PostToolUse", "tool_name": "Write", "tool_input": { "file_path": file },
                     "tool_response": { "text": OUTPUT } }))
    };
    hook(json!({ "hook_event_name": "SessionStart", "source": "startup" }));
    hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": format!("{TASK} {PROMPT}") }));
    // a file that is there for one step only, never committed
    std::fs::write(app.join("scratch.txt"), format!("{SNAP}\n")).unwrap();
    wrote("scratch.txt");
    std::fs::remove_file(app.join("scratch.txt")).unwrap();
    std::fs::write(app.join("hello.txt"), "hello\n").unwrap();
    wrote("hello.txt");
    clean("recorded");
    hook(json!({ "hook_event_name": "Stop" }));
    clean("the end of the turn");
    hook(json!({ "hook_event_name": "SessionEnd", "reason": "exit" }));
    clean("the end of the session");

    // the reply that reached the transcript after the hook, and everything read again
    std::fs::write(&t, line(TRANSCRIPT) + &line(LATE)).unwrap();
    let late = ["agent", "flush", "--session", "s1", "--transcript", t.to_str().unwrap()];
    assert_eq!(w.env.cmd(env!("CARGO_BIN_EXE_spruce"), app, &late).status().unwrap().code(), Some(0));
    let v = w.ok(app, &["journal", "list", "--session", "s1"]);
    assert!(events(&v).iter().any(|e| e["summary"] == LATE), "{v:#}");
    w.ok(app, &["journal", "resync", "--all"]);
    clean("resync");
    let p = w.places();
    for mark in MARKS {
        assert_eq!(p.of(mark), home(m), "{m:?} {mark}");
    }

    let source = w.active(app);
    let v = w.ok(app, &["journal", "list", "--session", "s1"]);
    assert_eq!(v["source"], source);
    let step = events(&v).iter().find(|e| e["type"] == "tool").unwrap()["seq"].to_string();
    let branch = w.ok(app, &["status"])["branch"].as_str().unwrap().to_string();
    assert_ne!(branch, "main");

    // reads
    let v = w.ok(app, &["journal", "diff", &step, "--session", "s1"]);
    assert!(v["diff"].as_str().unwrap().contains(&format!("+{SNAP}")), "{v:#}");
    let v = w.ok(app, &["search", PROMPT]);
    assert_eq!((&v["results"][0]["session"], &v["results"][0]["source"]), (&json!("s1"), &json!(source)), "{v:#}");
    w.ok(app, &["search", "--deep", OUTPUT]);
    let v = w.ok(app, &["why", "hello.txt:1"]);
    assert_eq!((&v["step"]["session"], &v["step"]["source"]), (&json!("s1"), &json!(source)), "{v:#}");
    let v = w.ok(app, &["journal", "stats"]);
    assert_eq!(v["sessions"], 1, "{v:#}");
    assert!(v["size_bytes"].as_u64().unwrap() > 0, "{v:#}");

    // one path back, then the whole tree, then the restore undone
    let v = w.ok(app, &["restore", "--step", &step, "--session", "s1", "scratch.txt"]);
    assert_eq!((&v["source"], &v["undo_session"]), (&json!(source), &json!("s1")), "{v:#}");
    assert_eq!(std::fs::read_to_string(app.join("scratch.txt")).unwrap(), format!("{SNAP}\n"));
    assert!(app.join("hello.txt").exists());
    let undo = v["undo_step"].to_string();
    w.ok(app, &["restore", "--step", &undo, "--session", "s1"]);
    assert!(!app.join("scratch.txt").exists());
    w.ok(app, &["restore", "--step", &step, "--session", "s1"]);
    assert!(app.join("scratch.txt").exists() && !app.join("hello.txt").exists());
    w.ok(app, &["undo", "--step", &step, "--session", "s1"]);
    assert!(!app.join("scratch.txt").exists());
    w.ok(app, &["restore", "--step", &undo, "--session", "s1"]);
    assert_eq!(env.git(app, &["status", "--porcelain"]), "");
    clean("restore and undo");

    // the task lands; plain git and spruce fetch
    w.ok(app, &["finish", "--desc", "Hello"]);
    w.ok(app, &["merge", &branch]);
    env.git(app, &["fetch", "-q", "origin"]);
    env.git(app, &["gc", "-q"]);
    clean("merge");
    let log = env.git(&w.origin, &["log", "main", "--format=%B"]);
    assert_eq!(log.contains("Spruce-Journal: s1"), m == M::Normal, "{log}");
    assert!(log.contains(&format!("Spruce-Branch: {branch}")), "{log}");
    let specs = w.refspecs(app);
    assert!(specs.iter().any(|s| s == CUSTOM), "{specs:?}");
    let records = |s: &String| s.contains("refs/spruce/branches") || s.contains("marks") || s.contains("locks");
    assert!(!specs.iter().any(records), "a plain fetch does not touch records: {specs:?}");
    assert_eq!(OURS.iter().all(|s| specs.iter().any(|x| x == s)), m == M::Normal, "{specs:?}");

    // a clone gets the code and the task; the journal only in the normal mode
    let b = env.root.join("b");
    w.ok(&env.root, &["clone", w.origin.to_str().unwrap(), "b"]);
    assert!(b.join("hello.txt").exists());
    let n = w.ok(&b, &["journal", "sessions"])["sessions"].as_array().unwrap().len();
    assert_eq!(n, usize::from(m == M::Normal));
    w.set(&b, m);
    w.ok(&b, &["init"]);
    if m != M::Normal {
        w.assert_clean(&b, &MARKS, "a second clone");
    }

    // gone when pruned: here, and with --remote where it was sent
    let e = w.run(app, &[], &["journal", "prune", "--older-than", "0s", "--remote"]);
    match m {
        M::Local => {
            assert_eq!(e.1["error"]["kind"], "no_journal_remote", "{:#}", e.1);
            w.ok(app, &["journal", "prune", "--older-than", "0s"]);
        }
        _ => assert_eq!(e.0, 0, "{:#}", e.1),
    }
    let v = w.ok(app, &["journal", "sessions"]);
    assert_eq!(v["sessions"], json!([]), "{v:#}");
    clean("prune");
    let p = w.places();
    if m == M::Local || m == M::A {
        for mark in MARKS {
            let left = p.of(mark);
            assert!(!left.contains("local") && !left.contains("store"), "{mark} {left:?}");
        }
    }
    let on = |d: &Path| w.refs(d).iter().filter(|r| r.contains("refs/spruce/journal")).count();
    assert_eq!((on(&w.origin), on(&w.ja)), (0, 0));
    // the store takes new sessions after a prune
    std::fs::write(app.join("scratch.txt"), "again\n").unwrap();
    w.record(app, "s9", "again");
    let v = w.ok(app, &["journal", "diff", "1", "--session", "s9"]);
    assert!(v["diff"].as_str().unwrap().contains("+again"), "{v:#}");
}

#[test]
fn a_task_in_normal_mode() {
    whole_task(M::Normal);
}

#[test]
fn a_task_in_local_mode() {
    whole_task(M::Local);
}

#[test]
fn a_task_in_remote_mode() {
    whole_task(M::A);
}

// ---- the journal repository ----

/// A clone of the project whose journals go where `app`'s go.
fn second(w: &World, m: M) -> PathBuf {
    let b = w.env.root.join("b");
    w.ok(&w.env.root, &["clone", w.origin.to_str().unwrap(), "b"]);
    w.set(&b, m);
    b
}

/// The argv of every git process of `spruce args`.
fn git_calls(w: &World, dir: &Path, args: &[&str]) -> Vec<Vec<String>> {
    let trace = w.env.root.join("trace.json");
    let _ = std::fs::remove_file(&trace);
    let (code, v, err) = w.run(dir, &[("GIT_TRACE2_EVENT", trace.to_str().unwrap())], args);
    assert_eq!(code, 0, "{v:#} {err}");
    let text = std::fs::read_to_string(&trace).unwrap();
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["event"] == "start")
        .map(|v| v["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect())
        .collect()
}

#[test]
fn another_clone_reads_and_restores_without_the_first() {
    let w = World::new();
    let app = &w.app;
    w.set(app, M::A);
    w.ok(app, &["start", "--name", "t1", "T1"]);
    std::fs::write(app.join("scratch.txt"), format!("{SNAP}\n")).unwrap();
    w.record(app, "s1", "one");
    std::fs::write(app.join("scratch.txt"), format!("{SNAP}\nmore\n")).unwrap();
    std::fs::write(app.join("README.md"), "changed\n").unwrap();
    w.record(app, "s1", "two");
    std::fs::remove_file(app.join("scratch.txt")).unwrap();
    // only journal refs are there, and no commit of the project
    let calls = git_calls(&w, app, &["push"]);
    let net = |c: &&Vec<String>| c.iter().any(|a| a == "push" || a == "fetch");
    let (journal, project): (Vec<_>, Vec<_>) =
        calls.iter().filter(net).partition(|c| c.iter().any(|a| *a == w.ja.to_string_lossy()));
    assert!(!journal.is_empty() && !project.is_empty(), "{calls:?}");
    for c in &journal {
        let refs: Vec<&String> = c.iter().filter(|a| a.contains("refs/")).collect();
        let ours = |a: &str| a.contains("refs/spruce/journal") || a.contains("refs/spruce/summaries/");
        assert!(!refs.is_empty() && refs.iter().all(|a| ours(a)), "{c:?}");
    }
    assert!(project.iter().all(|c| !c.iter().any(|a| a.contains("journal"))), "{project:?}");
    assert_eq!(w.refs(&w.ja), ["refs/spruce/journal/s1"]);
    let theirs = w.env.git(app, &["log", "--all", "--format=%H"]);
    for c in theirs.lines() {
        let has = w.env.cmd("git", &w.ja, &["cat-file", "-e", c]).stderr(Stdio::null()).status().unwrap();
        assert!(!has.success(), "the project commit {c} is in the journal repository");
    }

    let b = second(&w, M::A);
    std::fs::rename(app, w.env.root.join("gone")).unwrap();
    w.ok(&b, &["start", "--name", "t2", "T2"]); // fetches
    let v = w.ok(&b, &["journal", "list", "--session", "s1"]);
    assert_eq!((events(&v).len(), &v["source"]), (2, &json!(w.active(&b))), "{v:#}");
    let v = w.ok(&b, &["journal", "diff", "1", "--session", "s1"]);
    assert!(v["diff"].as_str().unwrap().contains(&format!("+{SNAP}")), "{v:#}");
    let v = w.ok(&b, &["journal", "diff", "2", "--session", "s1"]);
    let d = v["diff"].as_str().unwrap();
    assert!(d.contains("+more") && d.contains("+changed") && !d.contains(&format!("+{SNAP}")), "{d}");
    w.ok(&b, &["restore", "--step", "2", "--session", "s1"]);
    assert_eq!(std::fs::read_to_string(b.join("scratch.txt")).unwrap(), format!("{SNAP}\nmore\n"));
    assert_eq!(std::fs::read_to_string(b.join("README.md")).unwrap(), "changed\n");
    w.assert_clean(&b, &[SNAP], "restored in another clone");
    // and undone
    w.ok(&b, &["restore", "--step", "3", "--session", "s1"]);
    assert!(!b.join("scratch.txt").exists());
    assert_eq!(w.env.git(&b, &["status", "--porcelain"]), "");
    // a task started from a step takes its files along: that is what was asked for
    let v = w.ok(&b, &["start", "--name", "t3", "--from-step", "2", "--session", "s1", "T3"]);
    assert_eq!(v["branch"], "t3", "{v:#}");
    assert!(b.join("scratch.txt").exists());
}

#[test]
fn offline_work_is_kept_and_sent_once() {
    let w = World::new();
    let app = &w.app;
    w.set(app, M::A);
    w.ok(app, &["start", "--name", "t1", "T1"]);
    let away = w.env.root.join("away.git");
    std::fs::rename(&w.ja, &away).unwrap();
    w.record(app, "s1", "OFFLINE-MARK-1");
    std::fs::write(app.join("f.txt"), "f\n").unwrap();
    w.ok(app, &["commit"]);
    w.record(app, "s1", "OFFLINE-MARK-2");
    let (code, v, err) = w.run(app, &[], &["push"]);
    // the code is out, the journal waits and says so
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(v["journal"]["pushed"], false, "{v:#}");
    assert!(v["journal"]["error"].is_string() && err.contains("journals were not pushed"), "{v:#} {err}");
    assert_eq!(w.env.git(&w.origin, &["rev-parse", "t1"]), w.env.git(app, &["rev-parse", "t1"]));
    let source = |v: &Value| v["sources"].as_array().unwrap().iter().find(|s| s["active"] == true).unwrap().clone();
    let s = source(&w.ok(app, &["journal", "sources"]));
    assert_eq!(s["pending"], 1, "{s:#}");
    assert!(s["sync_error"].is_string(), "{s:#}");

    std::fs::rename(&away, &w.ja).unwrap();
    let v = w.ok(app, &["push"]);
    assert_eq!(v["journal"]["pushed"], true, "{v:#}");
    let s = source(&w.ok(app, &["journal", "sources"]));
    assert_eq!((&s["pending"], &s["sync_error"]), (&json!(0), &Value::Null), "{s:#}");
    assert_eq!(w.sent("s1"), 2);
    // nothing new: nothing is sent again
    let calls = git_calls(&w, app, &["push"]);
    assert!(!calls.iter().any(|c| c.iter().any(|a| a == "push") && c.iter().any(|a| a.contains("journal"))));
    assert_eq!(w.refs(&w.ja), ["refs/spruce/journal/s1"]);
}

#[test]
fn commit_push_reports_the_journal_exchange() {
    let w = World::new();
    let app = &w.app;
    w.set(app, M::A);
    w.ok(app, &["start", "--name", "t1", "T1"]);
    let away = w.env.root.join("away.git");
    std::fs::rename(&w.ja, &away).unwrap();
    w.record(app, "s1", "OFFLINE-MARK-1");
    std::fs::write(app.join("f.txt"), "f\n").unwrap();
    let (code, v, err) = w.run(app, &[], &["commit", "--push"]);
    // the code is out, the journal waits and says so
    assert_eq!(code, 0, "{v:#}\n{err}");
    assert_eq!((&v["committed"], &v["pushed"]), (&json!(true), &json!(true)), "{v:#}");
    assert_eq!(v["journal"]["pushed"], false, "{v:#}");
    assert!(v["journal"]["error"].is_string() && err.contains("journals were not pushed"), "{v:#} {err}");
    assert_eq!(v["journal"]["pending"], true, "{v:#}");
    assert_eq!(w.env.git(&w.origin, &["rev-parse", "t1"]), w.env.git(app, &["rev-parse", "t1"]));
    // the same report as `spruce push`
    assert_eq!(v["journal"], w.ok(app, &["push"])["journal"]);

    // no commit or no push: no exchange to report
    let v = w.ok(app, &["commit", "--push"]);
    assert_eq!((&v["committed"], v.get("journal")), (&json!(false), None), "{v:#}");
    std::fs::write(app.join("f.txt"), "g\n").unwrap();
    let v = w.ok(app, &["commit"]);
    assert_eq!((&v["pushed"], v.get("journal")), (&json!(false), None), "{v:#}");

    std::fs::rename(&away, &w.ja).unwrap();
    std::fs::write(app.join("f.txt"), "h\n").unwrap();
    let v = w.ok(app, &["commit", "--push"]);
    assert_eq!(v["journal"]["pushed"], true, "{v:#}");
    assert!(v["journal"]["mode"].is_string() && v["journal"]["source"].is_string(), "{v:#}");
    assert_eq!(w.sent("s1"), 1);
}

#[test]
fn a_diverged_session_is_not_forced() {
    let w = World::new();
    let app = &w.app;
    w.set(app, M::A);
    let b = second(&w, M::A);
    w.ok(app, &["start", "--name", "t1", "T1"]);
    w.ok(&b, &["start", "--name", "t2", "T2"]);
    w.record(app, "s1", "from app");
    w.record(&b, "s1", "from b");
    w.ok(app, &["push"]);
    let theirs = w.env.git(&w.ja, &["rev-parse", "refs/spruce/journal/s1"]);
    let (code, v, err) = w.run(&b, &[], &["push"]);
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(w.env.git(&w.ja, &["rev-parse", "refs/spruce/journal/s1"]), theirs, "{v:#} {err}");
    assert!(v["journal"]["error"].is_string() || v["journal"]["rejected"].is_array(), "{v:#}");
    let v = w.ok(&b, &["journal", "show", "1", "--session", "s1"]);
    assert_eq!(v["event"]["data"]["text"], "from b", "what was recorded here stays: {v:#}");
    let v = w.ok(&b, &["journal", "sources"]);
    assert!(v["sources"].as_array().unwrap().iter().any(|s| s["pending"] == 1), "{v:#}");
}

/// The ref of a public copy: it does not name the session.
fn is_copy(r: &str) -> bool {
    r.strip_prefix("refs/spruce/journal-meta/session-").is_some_and(|id| id.len() == 32)
}

#[test]
fn push_and_fetch_policies_of_the_journal_repository() {
    for push in ["none", "metadata", "all"] {
        let w = World::new();
        let app = &w.app;
        let config = w.config(M::A);
        w.personal(app, &format!("{config}\npush = \"{push}\""));
        w.ok(app, &["start", "--name", "t1", "T1"]);
        std::fs::write(app.join("scratch.txt"), format!("{SNAP}\n")).unwrap();
        let data = json!({ "tool": "Bash", "input": {}, "output": OUTPUT }).to_string();
        let rec = ["journal", "record", "--type", "tool", "--session", "s1", "--summary", "m", "--data", &data];
        w.ok(app, &rec);
        std::fs::remove_file(app.join("scratch.txt")).unwrap();
        w.ok(app, &["push"]);
        w.assert_clean(app, &[SNAP, OUTPUT], push);
        let refs = w.refs(&w.ja);
        let p = w.places();
        match push {
            "none" => assert_eq!(refs, Vec::<String>::new()),
            "metadata" => assert!(refs.len() == 1 && is_copy(&refs[0]), "{refs:?}"),
            _ => assert_eq!(refs, ["refs/spruce/journal/s1"]),
        }
        assert_eq!(p.of(SNAP).contains("a"), push == "all");
        assert_eq!(p.of(OUTPUT).contains("a"), push == "all");

        let b = second(&w, M::A);
        let sessions = || w.ok(&b, &["journal", "sessions"])["sessions"].as_array().unwrap().len();
        w.personal(&b, &format!("{config}\nfetch = \"none\""));
        w.ok(&b, &["start", "--name", "t2", "T2"]);
        assert_eq!(sessions(), 0, "fetch = none ({push})");
        w.personal(&b, &format!("{config}\nfetch = \"all\""));
        w.ok(&b, &["start", "--name", "t3", "T3"]);
        assert_eq!(sessions(), usize::from(push != "none"), "fetch = all ({push})");
        if push == "metadata" {
            let id = refs[0].rsplit('/').next().unwrap();
            let e = w.fails(&b, &["restore", "--step", "1", "--session", id]);
            assert_eq!(e["kind"], "no_snapshot", "{e}");
            assert!(e["message"].as_str().unwrap().contains("metadata"), "{e}");
        }
    }
}

#[test]
fn normal_mode_is_what_it_was_with_and_without_the_setting() {
    for (config, push) in [("", "all"), ("mode = \"normal\"", "all"), ("", "metadata"), ("", "none")] {
        let w = World::new();
        let app = &w.app;
        w.personal(app, &format!("{config}\npush = \"{push}\""));
        w.ok(app, &["start", "--name", "t1", "T1"]);
        w.record(app, "s1", "x");
        assert!(w.refs(app).contains(&"refs/spruce/journal/s1".to_string()));
        w.ok(app, &["push"]);
        let at: Vec<String> = w.refs(&w.origin).into_iter().filter(|r| r.contains("journal")).collect();
        match push {
            "all" => assert_eq!(at, ["refs/spruce/journal/s1"]),
            "metadata" => assert!(at.len() == 1 && is_copy(&at[0]), "{at:?}"),
            _ => assert_eq!(at, Vec::<String>::new()),
        }
        assert!(OURS.iter().all(|s| w.refspecs(app).iter().any(|x| x == s)));
        for d in ["journal-local", "journal-remotes"] {
            assert!(!app.join(".git/spruce").join(d).exists());
        }
        assert_eq!(w.active(app), "normal");
    }
}

#[test]
fn local_mode_makes_no_network_call_for_journals() {
    let w = World::new();
    let app = &w.app;
    w.set(app, M::Local);
    w.ok(app, &["start", "--name", "t1", "T1"]);
    w.record(app, "s1", "x");
    std::fs::write(app.join("f.txt"), "f\n").unwrap();
    for args in [&["commit", "--push"][..], &["push"], &["pull"], &["journal", "prune", "--dry-run"]] {
        for c in git_calls(&w, app, args) {
            let net = c.iter().any(|a| ["push", "fetch", "ls-remote", "clone"].contains(&a.as_str()));
            assert!(!net || !c.iter().any(|a| a.contains("journal")), "{args:?}: {c:?}");
        }
    }
    let v = w.ok(app, &["push"]);
    assert_eq!((&v["journal"]["pushed"], &v["journal"]["source"]), (&json!(false), &json!("local")), "{v:#}");
    assert!(v["journal"]["error"].is_null());
}

// ---- ssh and https ----

/// `git` with a mock ssh and a mock `git-remote-https`, which lead `me/private-journal(.git)` on any host to the first
/// journal repository. With `MOCK_DENY` they refuse, and are careless about what they print.
fn mock_transports(w: &World) -> Vec<(String, String)> {
    use std::os::unix::fs::PermissionsExt;
    let dir = w.env.root.join("mock");
    std::fs::create_dir_all(dir.join("exec")).unwrap();
    let real = w.env.git(&w.env.root, &["--exec-path"]);
    for e in std::fs::read_dir(&real).unwrap().flatten() {
        if e.file_name() != "git-remote-https" {
            std::os::unix::fs::symlink(e.path(), dir.join("exec").join(e.file_name())).unwrap();
        }
    }
    let deny = "if [ -n \"$MOCK_DENY\" ]; then\n\
         echo \"remote: Invalid credentials ghp_0123456789abcdefghijABCDEFGHIJ012345\" >&2\n\
         echo \"Authorization: Basic c2VjcmV0LWluLWhlYWRlcg==\" >&2\n\
         echo \"fatal: Authentication failed for 'https://me:s3cr3t-pass@github.com/me/private-journal.git/'\" >&2\n\
         exit 128\nfi\n";
    let ja = w.ja.display();
    let ssh = format!(
        "#!/bin/sh\necho \"$@\" >> '{log}'\n{deny}for last; do :; done\n\
         case \"$last\" in\n*me/private-journal*) ;;\n*) echo 'no such repository' >&2; exit 1;;\nesac\n\
         case \"$last\" in\ngit-upload-pack*) exec git upload-pack '{ja}';;\n\
         git-receive-pack*) exec git receive-pack '{ja}';;\nesac\n",
        log = dir.join("ssh.log").display()
    );
    let https = format!(
        "#!/bin/sh\necho \"$@\" >> '{log}'\n{deny}while read -r l; do\ncase \"$l\" in\n\
         capabilities) echo connect; echo;;\n\
         'connect git-upload-pack') echo; exec git upload-pack '{ja}';;\n\
         'connect git-receive-pack') echo; exec git receive-pack '{ja}';;\n'') exit 0;;\nesac\ndone\n",
        log = dir.join("https.log").display()
    );
    for (f, text) in [(dir.join("ssh"), ssh), (dir.join("exec/git-remote-https"), https)] {
        std::fs::write(&f, text).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    vec![
        ("GIT_SSH_COMMAND".into(), dir.join("ssh").to_string_lossy().into_owned()),
        ("GIT_SSH_VARIANT".into(), "ssh".into()),
        ("GIT_EXEC_PATH".into(), dir.join("exec").to_string_lossy().into_owned()),
    ]
}

#[test]
fn ssh_and_https_destinations() {
    let w = World::new();
    let app = &w.app;
    let envs = mock_transports(&w);
    let mut envs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let ssh = "mode = \"remote\"\nremote = \"git@github.com:me/private-journal.git\"";
    let https = "mode = \"remote\"\nremote = \"https://github.com/me/private-journal\"";
    w.personal(app, ssh);
    w.ok(app, &["start", "--name", "t1", "T1"]);
    let source = w.active(app);
    w.record(app, "s1", "over ssh");
    let (code, v, err) = w.run(app, &envs, &["push"]);
    assert_eq!((code, &v["journal"]["pushed"]), (0, &json!(true)), "{v:#} {err}");
    assert_eq!(w.refs(&w.ja), ["refs/spruce/journal/s1"]);
    let log = std::fs::read_to_string(w.env.root.join("mock/ssh.log")).unwrap();
    assert!(log.contains("git@github.com"), "{log}");
    // the same repository over https is the same source: the session goes on
    w.personal(app, https);
    assert_eq!(w.active(app), source);
    w.record(app, "s1", "over https");
    let (code, v, err) = w.run(app, &envs, &["push"]);
    assert_eq!((code, &v["journal"]["pushed"]), (0, &json!(true)), "{v:#} {err}");
    let log = std::fs::read_to_string(w.env.root.join("mock/https.log")).unwrap();
    assert!(log.contains("https://github.com/me/private-journal"), "{log}");
    assert_eq!(w.sent("s1"), 2);
    // another clone gets it
    let b = w.env.root.join("b");
    w.ok(&w.env.root, &["clone", w.origin.to_str().unwrap(), "b"]);
    w.personal(&b, https);
    let (code, v, err) = w.run(&b, &envs, &["start", "--name", "t2", "T2"]);
    assert_eq!(code, 0, "{v:#} {err}");
    assert_eq!(events(&w.ok(&b, &["journal", "list", "--session", "s1"])).len(), 2);

    // no access: the code goes out, the journal waits, and nobody is told a secret
    envs.push(("MOCK_DENY", "1"));
    let secrets = ["ghp_0123", "s3cr3t", "c2VjcmV0"];
    for config in [ssh, https] {
        w.personal(app, config);
        w.record(app, "s1", "denied");
        let (code, v, err) = w.run(app, &envs, &["push"]);
        assert_eq!((code, &v["journal"]["pushed"]), (0, &json!(false)), "{v:#}");
        assert!(v["journal"]["error"].as_str().unwrap().contains("Authentication failed"), "{v:#}");
        let sources = w.ok(app, &["journal", "sources"]);
        let kept = String::from_utf8_lossy(&files_under(&app.join(".git/spruce"))).into_owned();
        for s in secrets {
            assert!(!v.to_string().contains(s) && !err.contains(s), "{v:#} {err}");
            assert!(!sources.to_string().contains(s), "{sources:#}");
            assert!(!kept.contains(s), "{s} is in a file of .git/spruce");
        }
    }
    envs.pop();
    let (_, v, err) = w.run(app, &envs, &["push"]);
    assert_eq!(v["journal"]["pushed"], true, "{v:#} {err}");
    assert_eq!(w.sent("s1"), 4);
    // git's config holds no address or secret of the journal
    assert!(!std::fs::read_to_string(app.join(".git/config")).unwrap().contains("private-journal"));
}

#[test]
fn the_projects_repository_is_no_destination_under_any_name() {
    let w = World::new();
    w.env.plain_remotes();
    let app = &w.app;
    let kind = |remote: &str| {
        w.personal(app, &format!("mode = \"remote\"\nremote = \"{remote}\""));
        let e = w.fails(app, &["journal", "record", "--type", "message", "--session", "s1"]);
        e["kind"].as_str().unwrap().to_string()
    };
    let origin = w.origin.to_str().unwrap();
    let link = w.env.root.join("link");
    std::os::unix::fs::symlink(&w.origin, &link).unwrap();
    for same in [
        origin.to_string(),
        format!("file://{origin}"),
        format!("{origin}/"),
        format!("{}/../origin.git", app.display()),
        link.display().to_string(),
        "~/origin.git".into(),
        app.display().to_string(),
        format!("{}/.git", app.display()),
    ] {
        assert_eq!(kind(&same), "journal_remote_is_project", "{same}");
    }
    w.env.git(app, &["remote", "add", "gh", "git@github.com:Me/App.git"]);
    for same in [
        "https://github.com/me/app",
        "https://github.com/me/app.git",
        "ssh://git@github.com/me/app.git",
        "ssh://git@ssh.github.com:443/me/app.git",
        "git@github.com:me/app",
        "https://www.github.com/ME/APP/",
    ] {
        assert_eq!(kind(same), "journal_remote_is_project", "{same}");
    }
    for bad in ["../j.git", "http://github.com/me/j", "git://github.com/me/j", "ext::sh -c x", "-oProxyCommand=x", ""] {
        assert_eq!(kind(bad), "journal_remote", "{bad}");
    }
    // git would lead the address somewhere else
    w.env.git(app, &["config", &format!("url.{origin}.insteadOf"), "https://github.com/me/journal"]);
    assert_eq!(kind("https://github.com/me/journal"), "journal_remote_substituted");
    assert!(!app.join(".git/spruce/journal-remotes").exists());
}

// ---- which configuration, which session ----

#[test]
fn the_personal_configuration_decides() {
    let w = World::new();
    let app = &w.app;
    let shared = |text: &str| std::fs::write(app.join(".spruce/config.toml"), text).unwrap();
    shared("[journal]\nmode = \"local\"\n");
    assert_eq!(w.active(app), "local");
    w.personal(app, "mode = \"normal\"");
    assert_eq!(w.active(app), "normal");
    w.personal(app, "push = \"none\"");
    assert_eq!(w.active(app), "local");
    // who can change the project's files does not choose where a person's journals go
    shared(&format!("[journal]\nmode = \"remote\"\nremote = \"{}\"\n", w.jb.display()));
    let e = w.fails(app, &["journal", "record", "--type", "message", "--session", "s1"]);
    assert_eq!(e["kind"], "journal_remote", "{e}");
    assert!(
        e["message"].as_str().unwrap().contains("personal") || e["message"].as_str().unwrap().contains("own"),
        "{e}"
    );
    w.set(app, M::A);
    assert!(w.active(app).starts_with("remote-"));
    w.record(app, "s1", "x");
    w.ok(app, &["start", "--name", "t1", "T1"]);
    w.ok(app, &["push"]);
    assert_eq!((w.refs(&w.ja).len(), w.refs(&w.jb).len()), (1, 0));
}

#[test]
fn one_id_in_two_sources_has_to_be_told_apart() {
    let w = World::new();
    let (app, root) = (&w.app, &w.env.root);
    // `dup` is recorded here in the project's journal, and in another clone in local files
    w.ok(app, &["start", "--name", "t1", "T1"]);
    std::fs::write(app.join("n.txt"), "NORMAL-SIDE\n").unwrap();
    w.record(app, "dup", "NORMAL-WORDS");
    let b = root.join("b");
    w.ok(root, &["clone", w.origin.to_str().unwrap(), "b"]);
    w.set(&b, M::Local);
    std::fs::write(b.join("l.txt"), "LOCAL-SIDE\n").unwrap();
    w.record(&b, "dup", "LOCAL-WORDS");
    std::fs::remove_file(b.join("l.txt")).unwrap();
    w.ok(app, &["push"]);
    w.set(&b, M::Normal);
    w.ok(&b, &["start", "--name", "t2", "T2"]);

    for args in [
        &["journal", "list", "--session", "dup"][..],
        &["journal", "show", "1", "--session", "dup"],
        &["journal", "diff", "1", "--session", "dup"],
        &["restore", "--step", "1", "--session", "dup"],
        &["undo", "--step", "1", "--session", "dup"],
        &["usage", "--session", "dup"],
        &["start", "--name", "t3", "--from-step", "1", "--session", "dup", "T3"],
    ] {
        let e = w.fails(&b, args);
        assert_eq!(e["kind"], "ambiguous_session", "{args:?}: {e}");
        assert!(e["message"].as_str().unwrap().contains("local:dup"), "{e}");
    }
    let v = w.ok(&b, &["journal", "sessions"]);
    let mut names: Vec<(&str, &str)> = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["session"].as_str().unwrap(), s["source"].as_str().unwrap()))
        .collect();
    names.sort();
    assert_eq!(names, [("local:dup", "local"), ("normal:dup", "normal")]);
    let v = w.ok(&b, &["search", "LOCAL-WORDS"]);
    assert_eq!(v["results"][0]["session"], "local:dup", "{v:#}");

    for (source, words, side) in [("normal", "NORMAL-WORDS", "NORMAL-SIDE"), ("local", "LOCAL-WORDS", "LOCAL-SIDE")] {
        let named = format!("{source}:dup");
        for how in [&["--session", "dup", "--journal-source", source][..], &["--session", &named]] {
            let with = |args: &[&str]| w.ok(&b, &[args, how].concat());
            let v = with(&["journal", "show", "1"]);
            assert_eq!((&v["source"], &v["event"]["data"]["text"]), (&json!(source), &json!(words)), "{v:#}");
            let v = with(&["journal", "diff", "1"]);
            assert!(v["diff"].as_str().unwrap().contains(side), "{v:#}");
            assert_eq!(events(&with(&["journal", "list"])).len(), 1);
            with(&["usage"]);
            assert_eq!(with(&["search", words])["results"].as_array().unwrap().len(), 1);
            assert_eq!(with(&["search", words])["results"][0]["source"], source);
        }
    }
    // restored where it is; what was there before goes to a session of the active source
    let v = w.ok(&b, &["restore", "--step", "1", "--session", "local:dup"]);
    assert_eq!(v["source"], "local", "{v:#}");
    assert!(b.join("l.txt").exists());
    let undo = v["undo_session"].as_str().unwrap();
    assert!(undo.starts_with("restore-"), "{v:#}");
    assert_eq!(events(&w.ok(&b, &["journal", "list", "--session", "local:dup"])).len(), 1);
    let step = v["undo_step"].to_string();
    w.ok(&b, &["restore", "--step", &step, "--session", undo]);
    assert!(!b.join("l.txt").exists());
    let e = w.fails(&b, &["journal", "list", "--session", "dup", "--journal-source", "remote-nowhere"]);
    assert_eq!(e["kind"], "unknown_source", "{e}");
    // the viewer shows both
    let view = w.env.viewer(&b, true);
    let (code, page) = view.get("/journal/local:dup/1");
    assert!(code == 200 && page.contains("LOCAL-SIDE"), "{code} {page}");
    let snap = w.ok(&b, &["journal", "show", "1", "--session", "local:dup"])["event"]["snapshot"].clone();
    let (code, page) = view.get(&format!("/tree/{}/l.txt", snap.as_str().unwrap()));
    assert!(code == 200 && page.contains("LOCAL-SIDE"), "{code} {page}");
}

#[test]
fn a_transcript_stays_with_the_source_of_its_session() {
    let w = World::new();
    let (env, app) = (&w.env, &w.app);
    let t = env.root.join("t.jsonl");
    let line = |text: &str| {
        json!({ "type": "assistant", "timestamp": "2026-12-20T10:00:00Z",
                "message": { "id": text, "model": "claude-x", "content": [{ "type": "text", "text": text }] } })
        .to_string()
            + "\n"
    };
    std::fs::write(&t, line("before")).unwrap();
    let hook = |extra: Value| {
        let mut v = json!({ "session_id": "s1", "cwd": app, "transcript_path": t });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let out = {
            let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), app, &["agent", "hook", "claude"]);
            let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            std::io::Write::write_all(&mut child.stdin.take().unwrap(), v.to_string().as_bytes()).unwrap();
            child.wait_with_output().unwrap()
        };
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    w.set(app, M::Local);
    hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Start" }));
    let n = events(&w.ok(app, &["journal", "list", "--session", "s1"])).len();
    w.ok(app, &["start", "--name", "t1", "T1"]);

    // the journal goes elsewhere now: neither the late flush nor a resync nor a hook moves the session along
    std::fs::write(&t, line("before") + &line(LATE)).unwrap();
    for m in [M::Normal, M::A] {
        w.set(app, m);
        for id in ["s1", "local:s1"] {
            let flush = ["agent", "flush", "--session", id, "--transcript", t.to_str().unwrap()];
            env.cmd(env!("CARGO_BIN_EXE_spruce"), app, &flush).status().unwrap();
        }
        let v = w.ok(app, &["journal", "resync", "--all"]);
        assert_eq!((&v["added"], &v["sessions"][0]["skipped"]), (&json!(0), &json!(true)), "{v:#}");
        assert_eq!(w.fails(app, &["journal", "resync", "--session", "s1"])["kind"], "session_source");
        // the agent is told once, with its next prompt; the code of the task is saved as ever
        let said = hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Go on" }));
        assert!(said.contains("start a new session"), "{said}");
        let said = hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "And on" }));
        assert!(!said.contains("start a new session"), "{said}");
        std::fs::write(app.join("f.txt"), format!("{m:?}\n")).unwrap();
        hook(json!({ "hook_event_name": "Stop" }));
        assert_eq!(env.git(&w.origin, &["show", "t1:f.txt"]), format!("{m:?}"));
        assert_eq!(w.places().of(LATE), BTreeSet::new());
        assert_eq!(events(&w.ok(app, &["journal", "list", "--session", "s1"])).len(), n);
    }
    // back where it began, it goes on
    w.set(app, M::Local);
    let flush = ["agent", "flush", "--session", "local:s1", "--transcript", t.to_str().unwrap()];
    env.cmd(env!("CARGO_BIN_EXE_spruce"), app, &flush).status().unwrap();
    assert_eq!(w.places().of(LATE), ["local"].into());
}

#[test]
fn a_prune_touches_the_chosen_source_only() {
    let w = World::new();
    let app = &w.app;
    let sources = [M::Normal, M::Local, M::A, M::B];
    let mut ids = vec![];
    for (i, m) in sources.iter().enumerate() {
        w.set(app, *m);
        w.record(app, &format!("s{i}"), "x");
        ids.push(w.active(app));
        w.ok(app, &["start", "--name", &format!("t{i}"), "T"]);
        w.ok(app, &["push"]);
        w.ok(app, &["switch", "--detach"]);
    }
    let left = |app: &Path| -> Vec<String> {
        let v = w.ok(app, &["journal", "sessions"]);
        let mut s: Vec<String> =
            v["sessions"].as_array().unwrap().iter().map(|s| s["session"].as_str().unwrap().to_string()).collect();
        s.sort();
        s
    };
    assert_eq!(left(app), ["s0", "s1", "s2", "s3"]);
    let v = w.ok(app, &["journal", "stats"]);
    assert_eq!((&v["sessions"], v["sources"].as_array().unwrap().len()), (&json!(4), 4), "{v:#}");
    // B is active: --remote is for it alone
    let e = w.fails(app, &["journal", "prune", "--older-than", "0s", "--remote", "--journal-source", &ids[2]]);
    assert_eq!(e["kind"], "source_not_active", "{e}");
    let v = w.ok(app, &["journal", "prune", "--older-than", "0s", "--remote"]);
    assert_eq!((&v["source"], &v["pruned"][0]["session"]), (&json!(ids[3]), &json!("s3")), "{v:#}");
    assert_eq!(left(app), ["s0", "s1", "s2"]);
    // (what stays of it is there)
    assert_eq!((w.refs(&w.ja).len(), w.refs(&w.jb)), (1, vec!["refs/spruce/summaries/journal".to_string()]));
    // another source, here only
    w.ok(app, &["journal", "prune", "--older-than", "0s", "--journal-source", &ids[2]]);
    assert_eq!((left(app), w.refs(&w.ja).len()), (vec!["s0".to_string(), "s1".into()], 1));
    w.ok(app, &["journal", "prune", "--older-than", "0s", "--journal-source", "local"]);
    assert_eq!(left(app), ["s0"]);
    assert!(w.refs(&w.origin).contains(&"refs/spruce/journal/s0".to_string()));
}

// ---- the project's own publication, and the viewer ----

/// GitHub's answers for the pull request 7 of o/n, and a log of what was asked.
fn fake_gh(root: &Path, sha: &str) -> PathBuf {
    let dir = root.join("fake-gh");
    std::fs::create_dir_all(&dir).unwrap();
    let pr = json!({ "number": 7, "title": "Add greeting", "state": "open", "html_url": "https://github.com/o/n/pull/7",
        "user": { "login": "contrib", "id": 11 }, "created_at": "2026-12-01T10:00:00Z", "body": "Says hello.",
        "head": { "ref": "greet", "sha": sha, "repo": { "full_name": "contrib/n" } }, "base": { "ref": "main" } });
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}/calls.log'\ncase \"$*\" in\n\
         'repo view '*) echo '{{\"nameWithOwner\":\"o/n\",\"url\":\"https://github.com/o/n\"}}';;\n\
         'api repos/o/n/pulls/7') echo '{pr}';;\n\
         *check-runs*) echo '{{\"check_runs\":[]}}';;\n\
         */status) echo '{{\"statuses\":[]}}';;\n\
         *) echo '[]';;\nesac\n",
        dir.display()
    );
    let gh = dir.join("gh");
    std::fs::write(&gh, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    gh
}

/// What one adopted pull request and one task publish to the project: every `git push` to it in order (ids masked), the
/// calls to GitHub, and the refs of the origin afterwards.
fn publication(journal: &str, marker: &str) -> (Vec<String>, String, Vec<String>) {
    let w = World::new();
    let app = &w.app;
    w.env.git(app, &["switch", "-q", "-c", "contrib", "origin/main"]);
    std::fs::write(app.join("greet.txt"), "hello\n").unwrap();
    w.env.git(app, &["add", "-A"]);
    w.env.git(app, &["commit", "-q", "-m", "greet"]);
    let sha = w.env.git(app, &["rev-parse", "HEAD"]).trim().to_string();
    w.env.git(app, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    w.env.git(app, &["switch", "-q", "--detach", "origin/main"]);
    w.env.git(app, &["branch", "-q", "-D", "contrib"]);
    w.personal(app, &journal.replace("JA", w.ja.to_str().unwrap()));
    let gh = fake_gh(&w.env.root, &sha);
    let trace = w.env.root.join("publication.json");
    let envs = [("SPRUCE_GH", gh.to_str().unwrap()), ("GIT_TRACE2_EVENT", trace.to_str().unwrap())];
    let ok = |args: &[&str]| {
        let (code, v, err) = w.run(app, &envs, args);
        assert_eq!(code, 0, "spruce {args:?}: {v:#}\n{err}");
    };
    ok(&["pr", "adopt", "7"]);
    ok(&["switch", "pr-7"]);
    ok(&["ready"]);
    ok(&["merge", "pr-7"]);
    ok(&["start", "--name", "t1", "T1"]);
    std::fs::write(app.join("code.txt"), "code\n").unwrap();
    w.record(app, "s1", marker);
    ok(&["commit", "--push"]);
    ok(&["finish", "--desc", "T1"]);
    ok(&["merge", "t1"]);
    assert!(!contains(&w.objects(&w.origin), marker), "{journal}");
    let mut pushes = vec![];
    for l in std::fs::read_to_string(&trace).unwrap().lines() {
        let v: Value = serde_json::from_str(l).unwrap();
        let argv: Vec<&str> = v["argv"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect();
        if v["event"] != "start" || !argv.contains(&"push") {
            continue;
        }
        if argv.iter().any(|a| a.contains("journal-a.git")) {
            assert!(!argv.iter().any(|a| a.contains("refs/heads") || a.contains("spruce/meta")), "{argv:?}");
            continue;
        }
        let words = argv.join(" ").replace(w.env.root.to_str().unwrap(), "ROOT");
        // object ids differ from one repository to the next
        let mut masked = String::new();
        for word in words.split_inclusive([' ', ':', '=', '+']) {
            let hex = word.trim_end_matches([' ', ':', '=', '+']);
            let id = hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit());
            masked.push_str(&if id { word.replace(hex, "ID") } else { word.to_string() });
        }
        pushes.push(masked);
    }
    let calls = std::fs::read_to_string(gh.with_file_name("calls.log")).unwrap().replace(&sha, "ID");
    (pushes, calls, w.refs(&w.origin))
}

#[test]
fn code_tasks_and_prs_are_published_as_without_journals() {
    let configs = [
        ("push = \"none\"", "PUB-NORMAL"),
        ("mode = \"local\"\npush = \"all\"", "PUB-LOCAL"),
        ("mode = \"remote\"\nremote = \"JA\"\npush = \"all\"", "PUB-REMOTE"),
    ];
    let mut all: Vec<_> = std::thread::scope(|s| {
        let runs: Vec<_> = configs.iter().map(|(c, m)| s.spawn(|| publication(c, m))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    let normal = all.remove(0);
    assert!(normal.0.len() >= 3 && normal.1.contains("api repos/o/n/pulls/7"), "{normal:#?}");
    for (other, (config, _)) in all.iter().zip(&configs[1..]) {
        assert_eq!(other, &normal, "{config}");
    }
}

struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_viewer_shows_private_sessions() {
    use std::io::{BufRead, BufReader, Read, Write};
    let w = World::new();
    let app = &w.app;
    for (m, s) in [(M::Local, "s-local"), (M::A, "s-remote")] {
        w.set(app, m);
        std::fs::write(app.join("scratch.txt"), format!("SNAP-{s}\n")).unwrap();
        w.record(app, s, &format!("TEXT-{s}"));
        std::fs::remove_file(app.join("scratch.txt")).unwrap();
    }
    let mut child = w
        .env
        .cmd(
            env!("CARGO_BIN_EXE_spruce"),
            app,
            &["--json", "serve", "--port", "0", "--read-only", "--fetch-interval", "0"],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let _server = Server(child);
    let mut line = String::new();
    BufReader::new(out).read_line(&mut line).unwrap();
    let port = serde_json::from_str::<Value>(&line).unwrap()["port"].as_u64().unwrap() as u16;
    let get = |path: &str| {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200"), "{path}: {out}");
        out
    };
    for s in ["s-local", "s-remote"] {
        assert!(get(&format!("/journal/{s}")).contains(&format!("TEXT-{s}")), "{s}");
        assert!(get(&format!("/journal/{s}/1")).contains(&format!("SNAP-{s}")), "{s}");
    }
    let project = w.objects(&app.join(".git"));
    assert!(!contains(&project, "SNAP-s-") && !contains(&project, "TEXT-s-"));
}

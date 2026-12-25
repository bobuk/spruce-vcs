//! Safe mode through the `spruce` binary: what turns it on, `spruce safe check`, agents and the processes started for
//! them, pull requests, and that nothing printed or logged gives away what was found. The rules themselves are tested
//! in the core (`crates/spruce-vcs-core/tests/safe.rs`). Every credential is made up, and put together at run time.

mod common;
use common::*;
use std::collections::BTreeSet;

/// `~` left out: a credential that is not written in this file as one.
fn s(text: &str) -> String {
    text.replace('~', "")
}

fn token() -> String {
    s("gh~p_Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4")
}

struct Ran {
    code: i32,
    out: String,
    err: String,
}

impl Ran {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {} {}", self.out, self.err))
    }

    /// Neither stream holds the token, or a good part of it.
    fn silent(self) -> Ran {
        let t = token();
        for text in [&self.out, &self.err] {
            assert!(!text.contains(&t[4..t.len() - 4]), "{text}");
        }
        self
    }
}

struct World {
    env: Env,
    a: PathBuf,
    remote: PathBuf,
}

impl World {
    /// A repository with a remote, on task `t1`.
    fn new() -> World {
        let env = Env::new();
        let (a, remote) = (env.root.join("a"), env.root.join("remote.git"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("a.txt"), "a\n").unwrap();
        env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
        env.ok(&a, &["start", "--name", "t1", "Do things"]);
        World { env, a, remote }
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let p = self.a.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn personal(&self, text: &str) {
        self.write(".git/spruce/config.toml", text);
    }

    fn git(&self, args: &[&str]) -> String {
        self.env.git(&self.a, args)
    }

    fn with(&self, args: &[&str], stdin: &str, envs: &[(&str, &str)]) -> Ran {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.a, args);
        c.env_remove("SPRUCE_SAFE").envs(envs.iter().copied());
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        // (one that ends without reading it closes the pipe)
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        let o = child.wait_with_output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        Ran { code: o.status.code().unwrap_or(-1), out: text(&o.stdout), err: text(&o.stderr) }
    }

    fn run(&self, args: &[&str]) -> Ran {
        self.with(args, "", &[])
    }

    fn ok(&self, args: &[&str]) -> Ran {
        let r = self.run(args);
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        r
    }

    /// As docs/privacy.md says to get it.
    fn sha256(&self, text: &str) -> String {
        let sum = "printf %s \"$0\" | (shasum -a 256 2>/dev/null || sha256sum)";
        let out = self.env.cmd("sh", &self.a, &["-c", sum, text]).output().unwrap().stdout;
        String::from_utf8(out).unwrap().split(' ').next().unwrap().to_string()
    }

    /// Every object (unreachable ones too) and ref of the repository and its remote, the index and HEAD.
    fn state(&self) -> Vec<BTreeSet<String>> {
        let lines =
            |d: &Path, args: &[&str]| -> BTreeSet<String> { self.env.git(d, args).lines().map(String::from).collect() };
        let objects = ["cat-file", "--batch-all-objects", "--unordered", "--batch-check"];
        let refs = ["for-each-ref", "--format=%(refname) %(objectname)"];
        let asked: [(&Path, &[&str]); 5] = [
            (&self.a, &objects),
            (&self.a, &refs),
            (&self.a, &["ls-files", "-s"]),
            (&self.remote, &objects),
            (&self.remote, &refs),
        ];
        let head = std::fs::read_to_string(self.a.join(".git/HEAD")).unwrap();
        std::thread::scope(|t| {
            let parts = asked.map(|(d, args)| t.spawn(move || lines(d, args)));
            parts.into_iter().map(|p| p.join().unwrap()).chain([BTreeSet::from([head])]).collect()
        })
    }

    /// Refused as text and as JSON: nothing is stored or published, nothing printed gives the token away.
    fn refused(&self, args: &[&str]) -> Value {
        let before = self.state();
        let text = self.run(args).silent();
        assert_eq!(text.code, 1, "{args:?}: {}{}", text.out, text.err);
        assert!(text.err.contains("safe mode"), "{}", text.err);
        let json = self.run(&[&["--json"], args].concat()).silent();
        assert_eq!(json.code, 1);
        let v = json.json();
        assert_eq!((v["ok"].as_bool(), v["error"]["kind"].as_str()), (Some(false), Some("safe_blocked")), "{v:#}");
        assert_eq!(v["safe"]["status"], "findings");
        assert!(self.state() == before, "{args:?} left something behind");
        v
    }

    /// No file of the git directories holds the token: no log, no cache, no state.
    fn nowhere(&self) {
        for (p, b, _) in [self.a.join(".git"), self.remote.clone()].iter().flat_map(|d| files(d)) {
            assert!(!holds(&b, &token()), "{}", p.display());
        }
    }

    /// The journal repository of `journal.mode = "remote"`.
    fn journals(&self) -> PathBuf {
        self.env.root.join("journals.git")
    }

    /// Personal settings `safe`, and journals kept beside the project's git database.
    fn journals_in(&self, mode: &str, safe: &str) {
        if !self.journals().exists() {
            self.env.git(&self.env.root, &["init", "-q", "--bare", "journals.git"]);
        }
        let to = if mode == "remote" { format!("remote = \"{}\"\n", self.journals().display()) } else { String::new() };
        self.personal(&format!("{safe}[journal]\nmode = \"{mode}\"\n{to}push = \"all\"\n"));
    }

    /// Every object, ref, step (a waiting one too) and snapshot index of those journals. Not the marks of who writes
    /// or why a push failed, nor the read cache: any reader makes that anew from the journal, and the flush a finished
    /// turn leaves behind is one, whenever it runs. What may not be in the cache is for [`World::not_cached`].
    fn kept(&self) -> Files {
        let base = self.a.join(".git/spruce");
        let passing = ["writers", "push-error", "fetch-error", "FETCH_HEAD", "journal-cache"];
        let mut all = files(&base);
        all.retain(|(p, _, _)| {
            let of = p.strip_prefix(&base).unwrap();
            let kinds = ["journal-local/", "journal-remotes/", "journal-spool/", "snapshot-"];
            kinds.iter().any(|d| of.to_str().unwrap().starts_with(d))
                && !of.iter().any(|c| passing.contains(&c.to_str().unwrap()))
        });
        all.extend(files(&self.journals()));
        all
    }

    /// Those journals are as they were.
    fn same(&self, had: &Files, what: &str) {
        let now = self.kept();
        let changed: Vec<&PathBuf> = now.symmetric_difference(had).map(|(p, _, _)| p).collect();
        assert!(changed.is_empty(), "{what}: {changed:?}");
    }

    /// The read caches of all journals.
    fn caches(&self) -> Files {
        let mut all = files(&self.a.join(".git/spruce"));
        all.extend(files(&self.journals()));
        all.retain(|(p, _, _)| p.iter().any(|c| c == "journal-cache"));
        all
    }

    fn not_cached(&self, text: &str) {
        for (p, b, _) in self.caches() {
            assert!(!holds(&b, text), "{}", p.display());
        }
    }

    fn hook(&self, payload: Value) -> Ran {
        let mut v = json!({ "session_id": "s1", "cwd": self.a });
        v.as_object_mut().unwrap().extend(payload.as_object().unwrap().clone());
        self.with(&["agent", "hook", "claude"], &v.to_string(), &[])
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.a.join(".git/spruce/hook.log")).unwrap_or_default()
    }
}

// ---- what turns it on -------------------------------------------------------------------------------------------

#[test]
fn the_flag_the_variable_and_both_configs() {
    let w = World::new();
    w.write("bad.txt", token());
    let t = |v: &Value| (v["safe"]["findings"][0]["path"].clone(), v["safe"]["findings"][0]["rule"].clone());
    // a `false` somewhere never turns off what another place turned on, nor does --no-verify
    let project = std::fs::read_to_string(w.a.join(".spruce/config.toml")).unwrap();
    w.write(".spruce/config.toml", format!("safe = false\n{project}"));
    w.personal("safe = false\n");
    for args in [&["--safe", "commit"][..], &["commit", "--safe"], &["commit", "--no-verify", "--safe"]] {
        assert_eq!(t(&w.refused(args)), (json!("bad.txt"), json!("secret/github-token")));
    }
    let before = w.state();
    assert_eq!(w.with(&["commit"], "", &[("SPRUCE_SAFE", "1")]).silent().code, 1);
    w.personal("safe = true\n");
    w.refused(&["commit", "--no-verify"]);
    w.personal("");
    w.write(".spruce/config.toml", format!("safe = true\n{project}"));
    w.refused(&["commit", "--no-verify"]);
    // a broken policy stops the command, and is not quoted
    w.personal(&format!("safe = {}\n", token()));
    let e = w.run(&["--json", "commit"]).silent();
    assert_ne!(e.code, 0);
    assert!(["config", "bad_safe_policy"].contains(&e.json()["error"]["kind"].as_str().unwrap()), "{}", e.out);
    assert!(w.state() == before);
    // off: as ever
    w.personal("");
    w.write(".spruce/config.toml", &project);
    for off in ["", "0", "false"] {
        w.write("bad.txt", format!("{}{off}", token()));
        assert_eq!(w.with(&["commit"], "", &[("SPRUCE_SAFE", off)]).code, 0, "{off:?}");
    }
    assert!(w.git(&["show", "HEAD:bad.txt"]).contains(&token()));
}

#[test]
fn commands_that_take_a_text() {
    let w = World::new();
    let say = format!("about {}", token());
    w.write("c.txt", "clean\n");
    for args in [
        &["--safe", "desc", &say][..],
        &["--safe", "start", "--name", "t2", &say],
        &["--safe", "finish", "--desc", &say],
        &["--safe", "close", "t1", "--reason", &say],
        &["--safe", "lock", "c.txt", "--reason", &say],
        &["--safe", "review", "t1", "--comment", &say],
        &["--safe", "journal", "record", "--type", "note", "--session", "s1", "--summary", &say],
        &[
            "--safe",
            "journal",
            "record",
            "--type",
            "note",
            "--session",
            "s1",
            "--data",
            &json!({ "x": say }).to_string(),
        ],
    ] {
        w.refused(args);
    }
    w.nowhere();
}

/// The exceptions a refusal names are enough for the step that made it: nobody goes round in circles.
#[test]
fn a_command_with_a_text_that_is_excepted() {
    let w = World::new();
    let say = format!("about {}", token());
    w.write("m.txt", "m\n");
    // the content of each record, as whoever writes the exception knows it
    let through = |args: &[&str], records: &[(&str, &str)]| {
        let (mut config, mut left) = (String::new(), std::collections::BTreeMap::from_iter(records.iter().copied()));
        while !left.is_empty() {
            let r = w.run(args).silent();
            let v = r.json();
            assert_eq!(r.code, 1, "{args:?}, with {left:?} not asked for: {}", r.out);
            for f in v["safe"]["findings"].as_array().unwrap() {
                let (record, rule) = (f["record"].as_str().unwrap(), f["rule"].as_str().unwrap());
                let text = left.remove(record).unwrap_or_else(|| panic!("{record} is asked for (again): {v:#}"));
                let sha = w.sha256(text);
                config += &format!(
                    "[[safe_exceptions]]\nrecord = \"{record}\"\nrule = \"{rule}\"\nsha256 = \"{sha}\"\nreason = \"x\"\n"
                );
            }
            w.personal(&config);
        }
        let r = w.run(args);
        assert_eq!(r.code, 0, "{args:?}: {}", r.out);
    };
    let args = ["--json", "--safe", "lock", "m.txt", "--reason", &say];
    let line = args.join(" ");
    through(&args, &[("op.json#args", &line), ("op.json#args[5]", &say), ("locks.toml#lock[0].reason", &say)]);
    let args = ["--json", "--safe", "review", "t1", "--comment", &say];
    let line = args.join(" ");
    through(&args, &[("op.json#args", &line), ("op.json#args[5]", &say), ("review.toml#comment[0].text", &say)]);
}

#[test]
fn commands_that_publish() {
    let w = World::new();
    // committed by someone without safe mode, removed again: the clean tip does not make it publishable
    w.write("old.txt", token());
    w.ok(&["commit"]);
    std::fs::remove_file(w.a.join("old.txt")).unwrap();
    w.ok(&["--safe", "commit"]);
    let v = w.refused(&["--safe", "push"]);
    assert_eq!(v["safe"]["findings"][0]["path"], "old.txt");
    assert!(v["safe"]["findings"][0]["revision"].is_string(), "{v:#}");
    w.refused(&["--safe", "finish", "--desc", "Do things"]);
    w.ok(&["finish", "--desc", "Do things"]);
    w.refused(&["--safe", "merge", "t1"]);
    // the same work without it goes all the way
    w.ok(&["start", "--name", "t3", "More"]);
    w.write("d.txt", "clean\n");
    w.ok(&["--safe", "finish", "--desc", "More things"]);
    w.ok(&["--safe", "merge", "t3"]);
    assert_eq!(w.env.git(&w.remote, &["show", "main:d.txt"]), "clean");
}

// ---- spruce safe check ------------------------------------------------------------------------------------------

/// Files with their bytes and times.
type Files = BTreeSet<(PathBuf, Vec<u8>, std::time::SystemTime)>;

/// Every file of a folder. Another process may be at work there: its locks and half-written files that go away
/// meanwhile are none.
fn files(dir: &Path) -> Files {
    fn there<T>(r: std::io::Result<T>) -> Option<T> {
        match r {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            r => Some(r.unwrap()),
        }
    }
    fn walk(dir: &Path, all: &mut Files) {
        for e in there(std::fs::read_dir(dir)).into_iter().flatten().flatten() {
            let p = e.path();
            if there(e.file_type()).is_some_and(|t| t.is_dir()) {
                walk(&p, all);
            } else {
                let bytes = std::fs::read(&p).unwrap_or_default();
                all.extend(there(e.metadata()).map(|m| (p, bytes, m.modified().unwrap())));
            }
        }
    }
    assert!(dir.is_dir(), "{}", dir.display());
    let mut all = Files::new();
    walk(dir, &mut all);
    all
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

#[test]
fn a_check_says_clean_found_or_not_inspected() {
    let w = World::new();
    // (exit code, status, findings) as text and as JSON; nothing changes
    let check = |args: &[&str]| -> (i32, String, Value) {
        let before = files(&w.a);
        let args = [&["safe", "check"], args].concat();
        let text = w.run(&args).silent();
        let json = w.run(&[&["--json"], &args[..]].concat()).silent();
        assert!(files(&w.a) == before, "{args:?} changed a file");
        assert_eq!(text.code, json.code);
        let v = json.json();
        assert_eq!(v["ok"].as_bool(), Some(text.code == 0));
        for f in v["safe"]["findings"].as_array().unwrap() {
            let said = format!("{}{}", text.out, text.err);
            for k in ["path", "record", "rule"] {
                assert!(f[k].as_str().is_none_or(|x| said.contains(x)), "{k} of {f} in {said}");
            }
            assert!(f["remediation"].as_str().is_some_and(|r| !r.is_empty()), "{f}");
        }
        (text.code, v["safe"]["status"].as_str().unwrap().into(), v["safe"].clone())
    };
    let is =
        |r: &(i32, String, Value), code: i32, status: &str| assert_eq!((r.0, r.1.as_str()), (code, status), "{r:?}");
    for args in [&[][..], &["--history"]] {
        let r = check(args);
        is(&r, 0, "clean");
        assert_eq!(
            (r.2["history"].as_bool(), r.2["refs"].as_u64().unwrap() > 0),
            (Some(!args.is_empty()), !args.is_empty())
        );
    }
    // in the worktree, on a line
    w.write("sub/x.yml", format!("a: 1\nb: {}\n", token()));
    let r = check(&[]);
    is(&r, 1, "findings");
    let f = &r.2["findings"][0];
    assert_eq!((f["path"].as_str(), f["line"].as_u64()), (Some("sub/x.yml"), Some(2)));
    is(&check(&["--history"]), 0, "clean");
    // in the history only
    w.ok(&["commit"]);
    let c = w.git(&["rev-parse", "HEAD"]);
    std::fs::remove_file(w.a.join("sub/x.yml")).unwrap();
    w.ok(&["commit"]);
    is(&check(&[]), 0, "clean");
    let r = check(&["--history"]);
    is(&r, 1, "findings");
    assert!(c.starts_with(r.2["findings"][0]["revision"].as_str().unwrap()), "{}", r.2);
    // an object that is not there: not clean, and not the same as a finding
    let id = w.git(&["rev-parse", &format!("{c}:sub/x.yml")]);
    std::fs::remove_file(w.a.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
    let r = check(&["--history"]);
    is(&r, 8, "inspection_failed");
    assert!(!r.2["failures"].as_array().unwrap().is_empty());
    // a policy that cannot be read
    w.personal(&format!("safe_rules = \"{}\"", token()));
    let r = check(&[]);
    assert_eq!((r.0 != 0, r.1.as_str()), (true, "inspection_failed"));
    // no repository at all
    let o = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.env.root, &["--json", "safe", "check"]).output().unwrap();
    assert!(!o.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&o.stdout).unwrap()["safe"]["status"], "inspection_failed");
}

// ---- nothing says what was found --------------------------------------------------------------------------------

#[test]
fn names_urls_and_arguments_are_masked() {
    let w = World::new();
    let t = token();
    // file, folder and branch names
    w.write(&format!("{t}.txt"), "x\n");
    w.write(&format!("{t}/y.txt"), "x\n");
    w.refused(&["--safe", "commit"]);
    let r = w.run(&["safe", "check"]).silent();
    assert_eq!(r.code, 1);
    assert_eq!(w.run(&["--safe", "status"]).silent().code, 0);
    std::fs::remove_dir_all(w.a.join(&t)).unwrap();
    std::fs::remove_file(w.a.join(format!("{t}.txt"))).unwrap();
    w.refused(&["--safe", "start", "--name", &t, "x"]);
    // arguments that lead nowhere, and command lines clap does not take
    for args in [
        &["--safe", "switch", &t][..],
        &["--safe", "commit", &t],
        &["--safe", "cat", &format!("{t}:{t}")],
        &["--safe", "journal", "record", "--session", "s1", "--data", &format!("{{{t}")],
        &["--safe", &t],
        &["--safe", "commit", &format!("--{t}")],
        &["--safe", "finish", "--color", &t],
    ] {
        for json in [&[][..], &["--json"]] {
            assert_ne!(w.run(&[json, args].concat()).silent().code, 0, "{args:?}");
        }
    }
    // the config alone is enough for that
    w.personal("safe = true\n");
    assert_eq!(w.run(&[&t]).silent().code, 2);
    // a remote with a password in its address, which git quotes when it cannot reach it
    w.write("c.txt", "clean\n");
    w.ok(&["commit"]);
    let url = format!("http://user:{t}@127.0.0.1:1/x.git");
    w.git(&["remote", "set-url", "origin", &url]);
    for args in [&["push"][..], &["--json", "push"], &["pull"], &["finish", "--desc", "x"]] {
        w.run(args).silent();
    }
    assert_ne!(w.run(&["clone", &url, "elsewhere", "--safe"]).silent().code, 0);
    assert_eq!(w.run(&["op", "log", "--json"]).silent().code, 0);
}

// ---- agents -----------------------------------------------------------------------------------------------------

#[test]
fn an_agent_is_told_what_was_refused() {
    let w = World::new();
    let t = token();
    w.personal("safe = true\n");
    let tool = |out: &str| {
        json!({ "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_use_id": "c1",
                "tool_input": { "command": "cat x" }, "tool_response": { "stdout": out } })
    };
    let stop = json!({ "hook_event_name": "Stop" });
    // clean turns go as ever
    assert_eq!(w.hook(json!({ "hook_event_name": "SessionStart", "source": "startup" })).code, 0);
    assert_eq!(w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Add a file" })).code, 0);
    w.write("one.txt", "1\n");
    assert_eq!(w.hook(tool("fine")).code, 0);
    let r = w.hook(stop.clone());
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(w.env.git(&w.remote, &["show", "t1:one.txt"]), "1", "the checkpoint is pushed");
    // the command an agent ran printed a secret: masking it is not enough
    let before = w.state();
    for payload in [tool(&t), json!({ "hook_event_name": "UserPromptSubmit", "prompt": format!("use {t}") })] {
        let r = w.hook(payload).silent();
        assert!(![0, 2].contains(&r.code) && r.err.contains("safe mode"), "{} {}", r.code, r.err);
        assert!(w.state() == before);
    }
    // the end of a turn that made a file nobody may store: no snapshot, no checkpoint, no push
    w.write("bad.txt", &t);
    let r = w.hook(stop.clone()).silent();
    assert!(![0, 2].contains(&r.code) && r.err.contains("bad.txt"), "{} {}", r.code, r.err);
    assert!(w.state() == before);
    assert!(w.log().contains("safe_blocked") && !w.log().contains(&t), "{}", w.log());
    w.nowhere();
    std::fs::remove_file(w.a.join("bad.txt")).unwrap();
    // a transcript: the refused line is left out for good, the rest is kept, and the agent hears of it
    let transcript = w.env.root.join("t.jsonl");
    let reply = |text: &str, id: &str| {
        json!({ "type": "assistant", "uuid": id, "timestamp": "2026-12-22T10:00:00Z",
                "message": { "id": id, "content": [{ "type": "text", "text": text }] } })
        .to_string()
    };
    std::fs::write(&transcript, format!("{}\n{}\n", reply(&format!("it is {t}"), "m1"), reply("all done", "m2")))
        .unwrap();
    let flush = ["agent", "flush", "--session", "s1", "--delay", "0", "--transcript", transcript.to_str().unwrap()];
    let r = w.run(&flush).silent();
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(w.ok(&["journal", "list", "--session", "s1"]).out.contains("all done"));
    let r = w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Go on" })).silent();
    assert!(r.code == 0 && r.out.contains("journal was not completed"), "{} {}", r.out, r.err);
    assert_eq!(w.run(&flush).code, 0, "not tried again");
    // what is refused of the talk is told when the step is done: the prompt is recorded, the turn's code is saved (in a
    // session no turn of which has ended: a late look at the transcript would find the line first, and leave a note)
    let transcript = w.env.root.join("s3.jsonl");
    let mut talk = String::new();
    let mut says_it_again = |id: &str| {
        talk += &format!("{}\n", reply(&format!("{id}: {t}"), id));
        std::fs::write(&transcript, &talk).unwrap();
    };
    let told = |mut payload: Value| {
        payload["session_id"] = json!("s3");
        let r = w.hook(payload).silent();
        assert!(![0, 2].contains(&r.code) && r.err.contains("safe mode"), "{} {}", r.code, r.err);
    };
    says_it_again("m3");
    told(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "And more", "transcript_path": transcript }));
    assert!(w.ok(&["journal", "list", "--session", "s3"]).out.contains("And more"));
    says_it_again("m4");
    w.write("two.txt", "2\n");
    told(json!({ "hook_event_name": "Stop", "transcript_path": transcript }));
    assert_eq!(w.env.git(&w.remote, &["show", "t1:two.txt"]), "2", "a line of the transcript");
    w.write("three.txt", "3\n");
    told(json!({ "hook_event_name": "Stop", "last_assistant_message": format!("it is {t}") }));
    assert_eq!(w.env.git(&w.remote, &["show", "t1:three.txt"]), "3", "the last reply");
    w.nowhere();
    // the last reply reaches the transcript after the turn's end, also of one that was refused
    let late = w.env.root.join("late.jsonl");
    std::fs::write(&late, "").unwrap();
    w.write("bad.txt", &t);
    let r = w.hook(json!({ "hook_event_name": "Stop", "session_id": "s2", "transcript_path": late })).silent();
    assert!(![0, 2].contains(&r.code) && r.err.contains("bad.txt"), "{} {}", r.code, r.err);
    std::fs::write(&late, format!("{}\n", reply("the last word", "m9"))).unwrap();
    let recorded = || w.run(&["journal", "list", "--session", "s2"]).out.contains("the last word");
    assert!((0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        recorded()
    }));
    // a policy that cannot be read is not silence either
    w.personal(&format!("safe = {t}\n"));
    assert_ne!(w.hook(tool("fine")).silent().code, 0);
    // off: a hook never fails, whatever happens
    w.personal("");
    w.write("bad.txt", &t);
    assert_eq!((w.hook(tool(&t)).code, w.hook(stop).code), (0, 0));
    assert_eq!(w.env.git(&w.remote, &["show", "t1:bad.txt"]), t);
}

/// Main brought into the task at the end of a turn is a merge and a push: neither is made when the push would be
/// refused, and one refused all the same is not kept quiet.
#[cfg(unix)]
#[test]
fn an_agent_is_told_what_a_pull_of_main_was_refused_for() {
    let w = World::new();
    let t = token();
    let other = w.env.root.join("other");
    w.env.git(&w.env.root, &["clone", "-q", w.remote.to_str().unwrap(), "other"]);
    let main = |file: &str| {
        std::fs::write(other.join(file), "x\n").unwrap();
        for args in [&["add", "-A"][..], &["commit", "-q", "-m", "Theirs"], &["push", "-q", "origin", "HEAD:main"]] {
            w.env.git(&other, args);
        }
        w.env.git(&other, &["rev-parse", "HEAD"])
    };
    let refused = |what: &str| {
        let r = w.hook(json!({ "hook_event_name": "Stop" })).silent();
        assert!(![0, 2].contains(&r.code) && r.err.contains(what), "{} {}", r.code, r.err);
    };
    let next = || w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Go on" })).silent().out;
    // a ready task takes its record along, and that is from before safe mode
    w.write("one.txt", "1\n");
    w.ok(&["finish", "--desc", &format!("see {t}")]);
    w.personal("safe = true\n");
    main("two.txt");
    let head = w.git(&["rev-parse", "HEAD"]);
    refused("description.md");
    assert_eq!((w.git(&["rev-parse", "HEAD"]), next().as_str()), (head, ""), "nothing was merged");
    w.ok(&["desc", "Adds one"]);
    assert_eq!(w.hook(json!({ "hook_event_name": "Stop" })).code, 0);
    assert!(w.a.join("two.txt").exists() && next().contains("was merged into this task"));

    // the remote loses the branch once main is in: a commit on the way to its tip is looked at then
    w.personal("");
    w.write("n.txt", &t);
    w.ok(&["commit"]);
    std::fs::remove_file(w.a.join("n.txt")).unwrap();
    w.ok(&["commit", "--push"]);
    w.personal("safe = true\n");
    let (theirs, script) = (main("three.txt"), w.env.root.join("upload-pack.sh"));
    let git = "env -i PATH=\"$PATH\" git --git-dir";
    let text = format!(
        "{git}='{}' merge-base --is-ancestor {theirs} t1 && {git}='{}' update-ref -d refs/heads/t1\n\
         exec git upload-pack \"$@\"\n",
        w.a.join(".git").display(),
        w.remote.display()
    );
    std::fs::write(&script, text).unwrap();
    w.git(&["config", "remote.origin.uploadpack", &format!("sh '{}'", script.display())]);
    refused("n.txt");
    assert!(w.a.join("three.txt").exists() && next().contains("was merged into this task"), "both are told");
    assert!(!w.env.git(&w.remote, &["for-each-ref"]).contains("refs/heads/t1"));
}

/// The same where journals are kept beside the project's git database (`journal.mode`), and what goes to the journal
/// repository.
#[test]
fn journals_beside_the_project_are_guarded_too() {
    let t = token();
    let old = "about zebra-7 now";
    let rule = "safe = true\n[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n";
    for mode in ["local", "remote"] {
        let w = World::new();
        let refused = |r: Ran, what: &str| {
            let r = r.silent();
            assert!(![0, 2].contains(&r.code) && r.err.contains(what), "{mode}: {} {}", r.code, r.err);
        };
        let hook = |name: &str, more: Value| {
            let mut v = json!({ "hook_event_name": name });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            w.hook(v)
        };
        let tool = |out: &str| {
            hook(
                "PostToolUse",
                json!({ "tool_name": "Bash", "tool_use_id": "c1", "tool_input": { "command": "cat x" },
                        "tool_response": { "stdout": out } }),
            )
        };
        w.journals_in(mode, "safe = true\n");
        // clean turns go as ever: the code to the project's remote, the journal where it belongs
        assert_eq!(hook("SessionStart", json!({ "source": "startup" })).code, 0);
        assert_eq!(hook("UserPromptSubmit", json!({ "prompt": "Add a file" })).code, 0);
        w.write("one.txt", "1\n");
        assert_eq!(tool("fine").code, 0);
        let r = hook("Stop", json!({}));
        assert_eq!(r.code, 0, "{}", r.err);
        assert_eq!(w.env.git(&w.remote, &["show", "t1:one.txt"]), "1", "the checkpoint is pushed");
        assert_eq!(w.env.git(&w.journals(), &["for-each-ref"]).contains("journal/s1"), mode == "remote");
        // what is refused leaves nothing in any of them
        let (before, had) = (w.state(), w.kept());
        refused(tool(&t), "safe mode");
        refused(hook("UserPromptSubmit", json!({ "prompt": format!("use {t}") })), "safe mode");
        w.write("bad.txt", &t);
        refused(hook("Stop", json!({})), "bad.txt");
        std::fs::remove_file(w.a.join("bad.txt")).unwrap();
        refused(w.run(&["run", "--", "true", &t]), "safe mode");
        assert!(w.state() == before, "{mode}");
        w.same(&had, mode);
        assert!(w.log().contains("safe_blocked"), "{}", w.log());
        w.nowhere();
        // a command that may be recorded is, and says where
        let v = w.ok(&["--json", "run", "--", "true"]).out;
        let v: Value = serde_json::from_str(v.lines().last().unwrap()).unwrap();
        assert_eq!((v["journal"]["error"].is_null(), v["journal"]["step"].is_u64()), (true, true), "{v:#}");

        // recorded before the project had the rule: the audit finds it and names the place
        w.journals_in(mode, "");
        w.ok(&["journal", "record", "--type", "note", "--session", "old", "--summary", old]);
        w.personal(rule);
        let r = w.run(&["safe", "check", "--history"]);
        assert!(r.code == 1 && !r.err.contains(old), "{} {}", r.code, r.err);
        let v = w.run(&["--json", "safe", "check", "--history"]).json();
        let f = &v["safe"]["findings"][0];
        let (source, revision) = (f["source"].as_str().unwrap(), f["revision"].as_str().unwrap());
        assert!(source.starts_with(mode) && (mode == "remote" || revision == "old:1"), "{f:#}");
        assert!(r.err.contains(&format!("event.json#summary:1 in {source}:")), "{}", r.err);
        // it does not go to the journal repository, and the code waits; files go nowhere and stop nothing
        w.journals_in(mode, rule);
        w.write("two.txt", "2\n");
        w.ok(&["commit"]);
        let (before, had) = (w.state(), w.kept());
        let r = w.run(&["push"]);
        let sources = w.ok(&["journal", "sources"]).out;
        assert!(!format!("{} {} {sources}", r.out, r.err).contains(old), "{} {}", r.out, r.err);
        if mode == "remote" {
            assert!(r.code == 1 && r.err.contains("custom/codename"), "{} {}", r.code, r.err);
            assert!(w.state() == before);
            w.same(&had, mode);
        } else {
            assert_eq!((r.code, w.env.git(&w.remote, &["show", "t1:two.txt"]).as_str()), (0, "2"), "{}", r.err);
        }
        w.not_cached(old);
        w.nowhere();
    }
}

/// The flush a finished turn leaves behind reads the journal at any time, also between the two looks at the journals
/// that say a refused step left nothing: what it caches is not taken for that, anything else still is.
#[test]
fn a_late_flush_between_two_looks_at_the_journals() {
    let t = token();
    for mode in ["local", "remote"] {
        let w = World::new();
        w.journals_in(mode, "safe = true\n");
        assert_eq!(w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Add a file" })).code, 0);
        assert_eq!(w.hook(json!({ "hook_event_name": "Stop" })).code, 0);
        // the flush of that turn, in the worst moment: it finds no cache and writes one
        let late_flush = || {
            for (p, _, _) in w.caches() {
                let _ = std::fs::remove_file(p);
            }
            w.ok(&["agent", "flush", "--session", "s1", "--delay", "0"]);
            let read = w.caches().iter().any(|(p, b, _)| p.ends_with("s1.full") && holds(b, "Add a file"));
            assert_eq!(read, mode == "remote", "only a git database of journals has a cache");
        };

        let had = w.kept();
        late_flush();
        let prompt = json!({ "hook_event_name": "UserPromptSubmit", "prompt": format!("use {t}") });
        assert!(![0, 2].contains(&w.hook(prompt).silent().code));
        w.same(&had, mode);
        w.not_cached(&t);
        w.nowhere();

        // the same around a push that is refused for a journal
        let old = "about zebra-7 now";
        w.journals_in(mode, "");
        w.ok(&["journal", "record", "--type", "note", "--session", "old", "--summary", old]);
        w.journals_in(mode, "safe = true\n[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n");
        w.write("two.txt", "2\n");
        w.ok(&["commit"]);
        let had = w.kept();
        late_flush();
        assert_eq!(w.run(&["push"]).code, i32::from(mode == "remote"));
        w.same(&had, mode);
        w.not_cached(old);

        // whatever else is left there is noticed: an object, a ref, a waiting step, a snapshot index
        let spruce = w.a.join(".git/spruce");
        let store = match mode {
            "local" => spruce.join("journal-local"),
            _ => std::fs::read_dir(spruce.join("journal-remotes")).unwrap().next().unwrap().unwrap().path(),
        };
        let mut left = vec![spruce.join("snapshot-x.index")];
        left.extend(["objects/ab/cd", "refs/spruce/x", "spool/pending/x"].map(|f| store.join(f)));
        left.extend(["objects/ab/cd", "refs/spruce/x"].map(|f| w.journals().join(f)));
        for p in left {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
            let new: Vec<PathBuf> = w.kept().difference(&had).map(|(p, _, _)| p.clone()).collect();
            assert_eq!(new, std::slice::from_ref(&p), "{mode}");
            std::fs::remove_file(p).unwrap();
        }
        // and a step that is recorded
        w.ok(&["journal", "record", "--type", "note", "--session", "s1", "--summary", "fine"]);
        assert!(w.kept() != had, "{mode}");
    }
}

fn wait_for(p: &Path) -> String {
    for _ in 0..400 {
        if let Ok(t) = std::fs::read_to_string(p)
            && t.ends_with("end\n")
        {
            return t;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("no {}", p.display());
}

/// The agent and the commands spruce starts run spruce themselves: it is in safe mode there, though only the
/// worktree they were started from has the config that asks for it.
#[test]
fn processes_it_starts_are_in_safe_mode() {
    let w = World::new();
    let bin = env!("CARGO_BIN_EXE_spruce");
    let said = w.env.root.join("said");
    // a mock agent: it writes a secret and commits, or gives one to another command
    let script = |cmd: &str| {
        let (t, o) = (token(), said.display());
        format!(
            "echo {t} > bad.txt; '{bin}' --json {cmd} > '{o}.json'; {{ echo \"$SPRUCE_SAFE $?\"; echo end; }} > '{o}'"
        )
    };
    let project = std::fs::read_to_string(w.a.join(".spruce/config.toml")).unwrap();
    let quoted = format!("[\"sh\", \"-c\", {}]", json!(script("commit")));
    let result = |how: &str| {
        assert!(wait_for(&said).starts_with("1 "), "{how}");
        let v: Value = serde_json::from_slice(&std::fs::read(format!("{}.json", said.display())).unwrap()).unwrap();
        assert_eq!(v["error"]["kind"], "safe_blocked", "{how}: {v:#}");
        let _ = std::fs::remove_file(&said);
    };
    w.write(".spruce/config.toml", format!("safe = true\n{project}"));
    w.personal(&format!("[agent]\ncommand = {quoted}\nheadless = {quoted}\n"));
    w.run(&["agent", "run", "--name", "t5", "Do it"]).silent();
    result("agent run");
    w.ok(&["agent", "run", "--detach", "--name", "t6", "Do it"]);
    result("agent run --detach");
    let r = w.run(&[
        "run",
        "--",
        "sh",
        "-c",
        &format!("k={}; {}; exit 3", &token()[4..], script("start --name t9 gh\"\"p_$k")),
    ]);
    assert_eq!(r.code, 3, "{}", r.err);
    result("run");
    // what a run was given goes to the journal: refused there, it does not pass for success
    let r = w.run(&["run", "--", "true", &token()]).silent();
    assert_eq!(r.code, 1, "{}", r.err);
    // a new worktree is prepared by a command
    w.write(".spruce/config.toml", format!("safe = true\n{project}"));
    w.personal(&format!(
        "[worktree]\nprepare = {}\n",
        json!(format!("{{ echo \"$SPRUCE_SAFE \"; echo end; }} > '{}'", said.display()))
    ));
    w.ok(&["start", "--worktree", "--name", "t7", "Prepared"]);
    assert!(wait_for(&said).starts_with("1 "));
}

#[test]
fn commands_of_a_mark_are_in_safe_mode() {
    let w = World::new();
    w.write("one.txt", "1\n");
    w.ok(&["finish", "--desc", "One"]);
    w.ok(&["mark", "create", "prod"]);
    w.ok(&["merge", "t1"]);
    w.personal("safe = true\n");
    let said = w.env.root.join("said");
    let run = format!("{{ echo \"$SPRUCE_SAFE \"; echo end; }} > '{}'", said.display());
    w.ok(&["mark", "follow", "--once", "prod", "--run", &run]);
    assert!(wait_for(&said).starts_with("1 "));
}

// ---- pull requests ----------------------------------------------------------------------------------------------

/// Answers by the first line of each file of `routes`; every call is logged.
const GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
args="$*"
printf '%s' "$args" | tr '\n' '~' >> "$d/calls.log"; echo >> "$d/calls.log"
for f in "$d"/routes/*; do
  pat=$(head -n 1 "$f")
  case "$args" in
    $pat) tail -n +2 "$f"; exit 0;;
  esac
done
echo "fake gh: no route for: $args" >&2
exit 1
"#;

struct Gh {
    dir: PathBuf,
}

impl Gh {
    fn new(w: &World) -> Gh {
        let dir = w.env.root.join("fake-gh");
        std::fs::create_dir_all(dir.join("routes")).unwrap();
        std::fs::write(dir.join("gh"), GH).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let gh = Gh { dir };
        let repo = json!({ "nameWithOwner": "o/n", "url": "https://github.com/o/n" });
        gh.json("10-repo", "repo view --json nameWithOwner,url", repo);
        gh
    }

    fn route(&self, name: &str, pattern: &str, body: &[u8]) {
        std::fs::write(self.dir.join("routes").join(name), [format!("{pattern}\n").as_bytes(), body].concat()).unwrap();
    }

    fn json(&self, name: &str, pattern: &str, v: Value) {
        self.route(name, pattern, v.to_string().as_bytes());
    }

    /// PR 7 with its head at `sha`, and what people said there.
    fn pr(&self, sha: &str, title: &str, comment: &str, image: &[u8]) {
        let who = |login: &str| json!({ "login": login, "id": 1 });
        self.json(
            "11-pr",
            "api repos/o/n/pulls/7",
            json!({ "number": 7, "title": title, "state": "open", "html_url": "https://github.com/o/n/pull/7",
                    "user": who("contrib"), "created_at": "2026-12-01T10:00:00Z",
                    "body": "Says hello.\n\n![shot](https://github.com/user-attachments/assets/img1)",
                    "head": { "ref": "greet", "sha": sha, "repo": { "full_name": "contrib/n" } },
                    "base": { "ref": "main" } }),
        );
        self.json(
            "12-comments",
            "api --paginate repos/o/n/issues/7/comments?per_page=100",
            json!([{ "id": 101, "user": who("lead"), "created_at": "2026-12-01T11:00:00Z", "body": comment }]),
        );
        for (i, list) in
            ["pulls/7/reviews", "pulls/7/comments", "issues/7/timeline", "pulls/7/commits"].iter().enumerate()
        {
            self.json(&format!("13-{i}"), &format!("api --paginate repos/o/n/{list}?per_page=100"), json!([]));
        }
        let checks = "api --paginate repos/o/n/commits/*/check-runs?per_page=100";
        self.json("17-checks", checks, json!({ "check_runs": [] }));
        self.json("18-status", "api repos/o/n/commits/*/status", json!({ "statuses": [] }));
        self.route("20-img", "*user-attachments/assets/img1", image);
    }

    fn calls(&self, what: &str) -> usize {
        let log = std::fs::read_to_string(self.dir.join("calls.log")).unwrap_or_default();
        log.lines().filter(|l| l.contains(what)).count()
    }

    fn run(&self, w: &World, args: &[&str]) -> Ran {
        let (gh, dir) = (self.dir.join("gh"), self.dir.to_str().unwrap());
        w.with(args, "", &[("SPRUCE_GH", gh.to_str().unwrap()), ("FAKE_GH_DIR", dir)])
    }

    fn refused(&self, w: &World, args: &[&str]) {
        let before = w.state();
        let r = self.run(w, &[&["--json", "--safe"], args].concat()).silent();
        assert_eq!((r.code, r.json()["error"]["kind"].as_str()), (1, Some("safe_blocked")), "{args:?}: {}", r.out);
        let after = w.state();
        for (b, a) in before.iter().zip(&after) {
            assert_eq!(b.symmetric_difference(a).collect::<Vec<_>>(), Vec::<&String>::new(), "{args:?}");
        }
    }

    fn ok(&self, w: &World, args: &[&str]) -> Value {
        let r = self.run(w, &[&["--json", "--safe"], args].concat());
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        r.json()
    }
}

/// A PNG that opens: one white pixel, with `text` in a text chunk.
fn png(text: &str) -> Vec<u8> {
    let crc = |b: &[u8]| {
        !b.iter().fold(!0u32, |c, x| {
            (0..8).fold(c ^ *x as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 })
        })
    };
    let chunk = |kind: &[u8], data: &[u8]| {
        let body = [kind, data].concat();
        [&(data.len() as u32).to_be_bytes()[..], &body, &crc(&body).to_be_bytes()].concat()
    };
    let pixel = [0x78, 0x01, 0x01, 0x02, 0x00, 0xfd, 0xff, 0x00, 0xff, 0x01, 0x01, 0x01, 0x00];
    [
        b"\x89PNG\r\n\x1a\n".to_vec(),
        chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]),
        chunk(b"tEXt", &[b"Comment\0", text.as_bytes()].concat()),
        chunk(b"IDAT", &pixel),
        chunk(b"IEND", b""),
    ]
    .concat()
}

#[test]
fn a_pull_request_is_looked_at_as_github_has_it() {
    let w = World::new();
    let gh = Gh::new(&w);
    let head = |files: &[(&str, &str)], from: &str| {
        w.git(&["switch", "-q", "--detach", from]);
        for (p, text) in files {
            w.write(p, text);
        }
        w.git(&["add", "-A"]);
        w.git(&["commit", "-q", "-m", "greet"]);
        let sha = w.git(&["rev-parse", "HEAD"]);
        w.git(&["push", "-q", "-f", "origin", "HEAD:refs/pull/7/head"]);
        w.git(&["switch", "-q", "t1"]);
        sha
    };
    let t = token();
    let say = format!("the key is {t}");
    let bad = head(&[("greet.txt", &t)], "origin/main");
    gh.pr(&bad, "Add greeting", "Fine", &png("hi"));
    // its code (objects someone else published are fetched, but not named by a branch or published)
    gh.refused(&w, &["pr", "adopt", "7"]);
    let good = head(&[("greet.txt", "hello\n")], "origin/main");
    gh.pr(&good, &say, "Fine", &png("hi"));
    gh.refused(&w, &["pr", "adopt", "7"]);
    // what is said there comes last, and is looked at before the task is made
    gh.pr(&good, "Add greeting", &say, &png("hi"));
    gh.refused(&w, &["pr", "adopt", "7"]);
    gh.refused(&w, &["pr", "attach", "origin/main", "7"]);
    gh.pr(&good, "Add greeting", "Fine", &png("hi"));
    let v = gh.ok(&w, &["pr", "adopt", "7"]);
    assert_eq!(v["branch"], "pr-7", "{v:#}");
    // the discussion, though the journal's redaction would mask it, and an attachment
    gh.pr(&good, "Add greeting", &say, &png("hi"));
    gh.refused(&w, &["pr", "sync", "pr-7"]);
    gh.pr(&good, "Add greeting", "Fine", &png(&t));
    let (url, other) = ("*user-attachments/assets/img2", "![x](https://github.com/user-attachments/assets/img2)");
    gh.route("21-img", url, &png(&t));
    gh.json(
        "12-comments",
        "api --paginate repos/o/n/issues/7/comments?per_page=100",
        json!([{ "id": 102, "user": { "login": "lead", "id": 1 }, "created_at": "2026-12-01T12:00:00Z", "body": other }]),
    );
    gh.refused(&w, &["pr", "sync", "pr-7"]);
    gh.route("21-img", url, &png("hi"));
    gh.ok(&w, &["pr", "sync", "pr-7"]);
    // a reply is not sent, nor one that could not be recorded
    gh.refused(&w, &["pr", "reply", "pr-7", "--body", &say]);
    gh.pr(&good, "Add greeting", &say, &png("hi"));
    gh.refused(&w, &["pr", "reply", "pr-7", "--body", "Fine"]);
    assert_eq!(gh.calls("POST"), 0);
    w.nowhere_but(&bad);
    // the news of the PR go into the record first when it lands: not for a landing that is refused, for a journal
    // that goes with it
    gh.pr(&good, "Add greeting", "Go", &png("hi"));
    w.git(&["switch", "-q", "pr-7"]);
    w.personal("[journal]\npush = \"all\"\n");
    w.ok(&["journal", "record", "--type", "note", "--session", "old", "--summary", "about zebra-7 now"]);
    let rule = "[[safe_rules.contents]]\nid = \"codename\"\npattern = \"zebra-\\\\d\"\n";
    w.personal(&format!("{rule}[journal]\npush = \"all\"\n"));
    gh.refused(&w, &["merge", "pr-7"]);
    w.personal("");
    // for what someone else has pushed to the task since the last fetch (which brings it here: the remote counts)
    let at = w.git(&["rev-parse", "origin/pr-7"]);
    let theirs = w.env.root.join("theirs");
    w.env.git(&w.env.root, &["clone", "-q", "-b", "pr-7", w.remote.to_str().unwrap(), theirs.to_str().unwrap()]);
    std::fs::write(theirs.join("theirs.txt"), &t).unwrap();
    w.env.git(&theirs, &["add", "-A"]);
    w.env.git(&theirs, &["commit", "-q", "-m", "theirs"]);
    w.env.git(&theirs, &["push", "-q", "origin", "pr-7"]);
    let there = || w.state()[3..5].to_vec();
    let before = there();
    w.git(&["switch", "-q", "t1"]);
    let r = gh.run(&w, &["--json", "--safe", "merge", "pr-7"]).silent();
    assert_eq!((r.code, r.json()["error"]["kind"].as_str()), (1, Some("safe_blocked")), "{}", r.out);
    assert!(there() == before, "the news of the PR were written");
    w.env.git(&theirs, &["push", "-q", "-f", "origin", &format!("{at}:pr-7")]);
    w.git(&["fetch", "-q", "origin"]);
    w.git(&["switch", "-q", "pr-7"]);
    // and for its own history
    for text in [Some(&t), None] {
        match text {
            Some(t) => w.write("old.txt", t),
            None => std::fs::remove_file(w.a.join("old.txt")).unwrap(),
        }
        w.ok(&["commit", "--push"]);
    }
    gh.refused(&w, &["merge", "pr-7"]);
    w.ok(&["ready"]);
    gh.refused(&w, &["merge", "pr-7"]);
    assert!(gh.run(&w, &["merge", "pr-7"]).code == 0, "without safe mode it lands");
}

impl World {
    /// The only object with the token is what `commit` brought from outside.
    fn nowhere_but(&self, commit: &str) {
        let all =
            self.git(&["cat-file", "--batch-all-objects", "--unordered", "--batch-check=%(objecttype) %(objectname)"]);
        let known = self.git(&["ls-tree", "-r", commit]);
        for id in all.lines().filter_map(|l| l.strip_prefix("blob ")) {
            assert!(!self.git(&["cat-file", "blob", id]).contains(&token()) || known.contains(id), "{id}");
        }
    }
}

#[test]
fn a_pull_request_is_opened_with_clean_history_only() {
    let w = World::new();
    let gh = Gh::new(&w);
    let fork = w.env.root.join("fork.git");
    w.env.git(&w.env.root, &["init", "-q", "--bare", fork.to_str().unwrap()]);
    let url = "https://github.com/me/n.git";
    w.git(&["config", &format!("url.{}.insteadOf", fork.display()), url]);
    gh.json("12-user", "api user", json!({ "login": "me" }));
    gh.route("13-fork", "repo fork o/n --remote=false --clone=false", b"");
    gh.route("40-create", "pr create *", b"https://github.com/o/n/pull/9\n");
    // a secret that a later commit removed
    w.write("old.txt", token());
    w.ok(&["commit"]);
    std::fs::remove_file(w.a.join("old.txt")).unwrap();
    w.write("new.txt", "x\n");
    w.ok(&["commit"]);
    w.ok(&["desc", "Make it"]);
    for permission in ["WRITE", "READ"] {
        gh.json("11-perm", "repo view o/n --json viewerPermission", json!({ "viewerPermission": permission }));
        gh.refused(&w, &["pr", "open", "t1"]);
        assert_eq!((gh.calls("pr create"), gh.calls("repo fork")), (0, 0), "{permission}");
        assert_eq!(w.env.git(&fork, &["for-each-ref"]), "");
    }
    // clean code, a title or a body that is not
    w.ok(&["start", "--name", "t2", "Clean"]);
    w.write("new.txt", "x\n");
    w.ok(&["--safe", "commit"]);
    w.ok(&["--safe", "desc", "Make it"]);
    let say = format!("with {}", token());
    gh.refused(&w, &["pr", "open", "t2", "--title", &say]);
    gh.refused(&w, &["pr", "open", "t2", "--body", &say]);
    // nothing is opened that could not be recorded
    w.ok(&["desc", &say]);
    gh.refused(&w, &["pr", "open", "t2", "--title", "Fine", "--body", "Fine"]);
    assert_eq!(gh.calls("pr create"), 0);
}

// ---- the page -----------------------------------------------------------------------------------------------------

/// The section `## Safe mode` of docs/privacy.md.
fn page() -> String {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/privacy.md")).unwrap();
    let from = text.find("\n## Safe mode\n").expect("docs/privacy.md: ## Safe mode");
    let rest = &text[from + 1..];
    rest[..rest[3..].find("\n## ").map_or(rest.len(), |n| n + 3)].to_string()
}

#[test]
fn the_config_in_the_page_does_what_it_says() {
    let blocks: Vec<String> =
        page().split("```toml\n").skip(1).map(|b| b.split("```").next().unwrap().to_string()).collect();
    let config = blocks.iter().find(|b| b.contains("[safe_rules]")).expect("[safe_rules]");
    let exception = blocks.iter().find(|b| b.contains("[[safe_exceptions]]")).expect("[[safe_exceptions]]");
    let w = World::new();
    w.personal(config);
    w.write("exports/customers.csv", "a,b\n");
    w.write("notes.md", "about Project Zebra\n");
    w.write("x.gif", b"GIF89a\x01\0\x01\0\0\0\0;");
    let v = w.refused(&["commit"]);
    let rules: BTreeSet<&str> =
        v["safe"]["findings"].as_array().unwrap().iter().map(|f| f["rule"].as_str().unwrap()).collect();
    assert_eq!(rules, BTreeSet::from(["custom/customer-export", "custom/codename", "format/gif"]));
    // the exception lets through what it names, with the file's own sha256 in it, and nothing else
    let field = |k: &str| {
        let line = exception.lines().find(|l| l.starts_with(k)).unwrap_or_else(|| panic!("no {k}"));
        line.split('"').nth(1).unwrap().to_string()
    };
    for f in ["exports/customers.csv", "notes.md", "x.gif"] {
        std::fs::remove_file(w.a.join(f)).unwrap();
    }
    let path = field("path");
    w.write(&path, format!("{}\n", token()));
    let v = w.refused(&["commit"]);
    // as the page says to get it
    let sum = "shasum -a 256 \"$0\" 2>/dev/null || sha256sum \"$0\"";
    let sha = w.env.cmd("sh", &w.a, &["-c", sum, &path]).output().unwrap().stdout;
    let sha = String::from_utf8(sha).unwrap().split(' ').next().unwrap().to_string();
    assert_eq!(v["safe"]["findings"][0]["rule"].as_str(), Some(field("rule").as_str()), "{v:#}");
    let exception = exception.replace(&field("sha256"), &sha);
    w.personal(&format!("safe = true\n{exception}"));
    w.ok(&["commit"]);
    w.write(&path, format!("{}\nmore\n", token()));
    w.refused(&["commit"]);
}

#[test]
fn the_page_names_the_limits() {
    let text = page().to_lowercase();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for must in [
        // how to use it
        "--safe",
        "spruce_safe=1",
        ".spruce/config.toml",
        "<git dir>/spruce/config.toml",
        "spruce safe check",
        "--history",
        "--no-verify",
        "exit code",
        "max_file_bytes",
        // the other checks spruce has
        "spruce doctor",
        "journal.redact",
        // after a secret got out
        "revoke",
        "rewrite",
        // what it does not cover
        "git commit",
        "git push",
        "hooks",
        "other programs",
        "fetch",
        "does not recognise",
        "steganography",
        "encrypted",
        "archives",
        "whoever may change the config",
        "does not delete objects",
    ] {
        assert!(text.contains(must), "docs/privacy.md, Safe mode: {must:?}");
    }
}

// ---- the project's own rule for one `*.env` file ------------------------------------------------------------------

impl World {
    /// The project's config with these rules for paths.
    fn rules(&self, rules: &[&str]) {
        let config = self.a.join(".spruce/config.toml");
        let text = std::fs::read_to_string(&config).unwrap();
        let (head, rest) = text.split_once("[paths]\nrules = ").expect("[paths] of a new config");
        let rest = rest.split_once(']').unwrap().1;
        std::fs::write(&config, format!("{head}[paths]\nrules = {}{rest}", json!(rules))).unwrap();
    }

    /// `spruce safe check` as text and as JSON, which say the same: (exit code, text, `safe`).
    fn check(&self, history: bool) -> (i32, String, Value) {
        let args = if history { &["safe", "check", "--history"][..] } else { &["safe", "check"] };
        let text = self.run(args).silent();
        let json = self.run(&[&["--json"], args].concat()).silent();
        assert_eq!(text.code, json.code, "{}{}", text.err, json.out);
        (text.code, format!("{}{}", text.out, text.err), json.json()["safe"].clone())
    }
}

/// What `safe.source_exemptions` has for these files.
fn exempt(paths: &[&str]) -> Value {
    let one = |p: &&str| json!({ "path": p, "rule": format!("source /{p}"), "config": ".spruce/config.toml" });
    paths.iter().map(one).collect()
}

#[test]
fn exact_source_cli_and_history() {
    let w = World::new();
    w.personal("safe = true\n");
    let first = |v: &Value| (v["safe"]["findings"][0]["path"].clone(), v["safe"]["findings"][0]["rule"].clone());
    let name = (json!("release.env"), json!("path/secret-file"));
    let secret = (json!("release.env"), json!("secret/github-token"));
    // refused by its name, and told what would help
    w.write("release.env", "VERSION=1.0.0\n");
    let v = w.refused(&["commit"]);
    assert_eq!(first(&v), name);
    let said = v["safe"]["findings"][0]["remediation"].as_str().unwrap();
    assert!(said.contains("\"source /release.env\" first in [paths] rules of .spruce/config.toml"), "{said}");
    let (code, _, v) = w.check(false);
    assert_eq!((code, &v["source_exemptions"]), (1, &json!([])));
    // the rule and a token in one change
    w.rules(&["source /release.env", "source /version.env"]);
    w.write("release.env", format!("T={}\n", token()));
    assert_eq!(first(&w.refused(&["commit"])), secret);
    let (code, text, v) = w.check(false);
    assert_eq!((code, &v["status"], &v["source_exemptions"]), (1, &json!("findings"), &exempt(&["release.env"])));
    assert_eq!(v["findings"].as_array().unwrap().len(), 1, "{v:#}");
    let line = "release.env: name allowed by \"source /release.env\" in .spruce/config.toml";
    assert!(text.contains(line), "{text}");
    // other bytes in the index than in the worktree
    w.git(&["add", "release.env"]);
    w.write("release.env", "VERSION=1.0.0\n");
    let (code, _, v) = w.check(false);
    assert_eq!((code, &v["findings"][0]["rule"]), (1, &secret.1));
    w.write("n.txt", "n\n");
    assert_eq!(first(&w.refused(&["commit", "n.txt"])), secret);
    w.git(&["add", "release.env"]);
    // clean: committed and pushed, and reported without being a finding
    w.write("version.env", "BUILD=7\n");
    for history in [false, true] {
        let (code, text, v) = w.check(history);
        assert_eq!((code, &v["status"], &v["findings"]), (0, &json!("clean"), &json!([])), "{v:#}");
        assert_eq!(v["source_exemptions"], exempt(&["release.env", "version.env"]), "{v:#}");
        assert!(text.contains("clean: ") && text.contains(line), "{text}");
        assert!(!text.contains("BUILD") && !v.to_string().contains("BUILD"), "a value of the file: {text} {v}");
        w.ok(&["commit"]);
        w.ok(&["push"]);
    }
    assert_eq!(w.env.git(&w.remote, &["show", "t1:release.env"]), "VERSION=1.0.0");
    // the history shows who said so, and the rules of now decide about it
    let log = ["log", "-p", "-S", "source /release.env", "--format=%s", "t1", "--", ".spruce/config.toml"];
    assert!(w.git(&log).lines().any(|l| l.starts_with('+') && l.contains("source /release.env")));
    w.write("release.env", "VERSION=1.0.1\n");
    w.ok(&["commit"]);
    w.write("release.env", "VERSION=1.0.2\n");
    w.rules(&["source /version.env"]);
    assert_eq!(first(&w.refused(&["commit"])), name);
    assert_eq!(first(&w.refused(&["push"])), name);
    let (code, _, v) = w.check(true);
    assert_eq!((code, &v["source_exemptions"]), (1, &exempt(&["version.env"])));
    assert!(v["findings"].as_array().unwrap().iter().all(|f| (&f["path"], &f["rule"]) == (&name.0, &name.1)), "{v:#}");
    w.rules(&["source /release.env", "source /version.env"]);
    assert_eq!(w.check(true).0, 0);
    // a token in an old commit, made by hand: the push of the clean tip is refused, and nothing is sent
    w.write("release.env", format!("T={}\n", token()));
    w.git(&["commit", "-qam", "by hand"]);
    let bad = w.git(&["rev-parse", "HEAD"]);
    w.write("release.env", "VERSION=1.0.3\n");
    w.ok(&["commit"]);
    let v = w.refused(&["push"]);
    assert_eq!(first(&v), secret);
    assert_eq!(w.check(false).0, 0);
    let (code, text, v) = w.check(true);
    assert_eq!((code, &v["source_exemptions"]), (1, &exempt(&["release.env", "version.env"])));
    assert!(bad.starts_with(v["findings"][0]["revision"].as_str().unwrap()) && text.contains(line), "{v:#} {text}");
    w.git(&["reset", "-q", "--hard", "HEAD~2"]);

    // a name with a token in it is masked wherever it is shown, and no rule is made of it
    let odd = format!("{}.env", token());
    w.write(&odd, "x\n");
    w.rules(&[]);
    let (code, _, v) = w.check(false);
    assert_eq!(code, 1);
    assert!(
        v["findings"].as_array().unwrap().iter().all(|f| !f["remediation"].as_str().unwrap().contains("source /["))
    );
    w.rules(&[&format!("source /{odd}")]);
    let (code, _, v) = w.check(false);
    let all: Vec<_> = v["findings"].as_array().unwrap().iter().filter(|f| f["path"] == "[hidden]").collect();
    assert!(code == 1 && all.len() == 1 && all[0]["rule"] == secret.1, "{v:#}");
    assert_eq!(v["source_exemptions"], exempt(&["[hidden]"]));
}

#[test]
fn exact_source_documentation_contract() {
    let read = |p: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(p)).unwrap();
    let one_line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let between = |t: &str, from: &str, to: &str| {
        let rest = t.split_once(from).unwrap_or_else(|| panic!("no {from:?}")).1.to_string();
        rest.split_once(to).map_or(rest.clone(), |(a, _)| a.to_string())
    };
    let privacy = between(&read("docs/privacy.md"), "\n### An `.env` file that holds no secrets\n", "\n### ");
    let paths = between(&read("docs/configuration.md"), "\n## Path classes\n", "\n## ");
    let w = World::new();
    // the rules in `backticks` of a cell
    let spans = |cell: &str| -> Vec<String> { cell.split('`').skip(1).step_by(2).map(String::from).collect() };
    let rows = |t: &str, rule: usize| -> Vec<Vec<String>> {
        let cells = |l: &str| l.trim_matches('|').split('|').map(|c| c.trim().to_string()).collect::<Vec<_>>();
        t.lines()
            .filter(|l| l.starts_with("| "))
            .map(cells)
            .filter(|c| c[rule].contains("`source /") || c[rule].contains("`source "))
            .collect()
    };
    let findings = |files: &[&str]| -> Value {
        files.iter().for_each(|f| w.write(f, "VERSION=1\n"));
        let v = w.check(false).2;
        files.iter().for_each(|f| std::fs::remove_file(w.a.join(f)).unwrap());
        v
    };

    // every row of both tables does what it says
    let files = ["release.env", "deploy/release.env", ".env", ".env.prod", "server.pem", ".ssh/x.env"];
    let mut tried = 0;
    for row in rows(&privacy, 0) {
        for rule in spans(&row[0]) {
            w.rules(&[&rule]);
            let want = if row[1].starts_with("nothing") { json!([]) } else { exempt(&[&spans(&row[1])[0]]) };
            let v = findings(&files);
            assert_eq!(v["source_exemptions"], want, "{rule}");
            let left = files.len() - want.as_array().unwrap().len();
            assert_eq!(v["findings"].as_array().unwrap().len(), left, "{rule}: {v:#}");
            tried += 1;
        }
    }
    assert_eq!(tried, 13, "the rules of docs/privacy.md");
    let files = ["config/dev.env", ".env", "config/server.key"];
    let mut tried = 0;
    // (the first table there is about the classes)
    for row in rows(&paths, 1) {
        for rule in spans(&row[1]) {
            let own = row[0] == "`.spruce/config.toml`";
            w.rules(
                if own { std::slice::from_ref(&rule) } else { &[] }
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .as_slice(),
            );
            w.personal(&if own { String::new() } else { format!("[paths]\nrules = [\"{rule}\"]\n") });
            let want = if row[2].starts_with("takes") { exempt(&["config/dev.env"]) } else { json!([]) };
            assert_eq!(findings(&files)["source_exemptions"], want, "{rule}, {}", row[0]);
            tried += 1;
        }
    }
    assert_eq!(tried, 8, "the rules of docs/configuration.md");
    w.personal("");

    // the examples
    let example = |t: &str| -> Vec<String> {
        let block = between(t, "```toml\n", "```");
        let v: toml::Table = toml::from_str(&block).unwrap();
        v["paths"]["rules"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().to_string()).collect()
    };
    for (page, files) in [(&privacy, &["deploy/version.env", "release.env"][..]), (&paths, &["config/dev.env"])] {
        w.rules(&example(page).iter().map(String::as_str).collect::<Vec<_>>());
        let v = findings(files);
        assert_eq!((&v["status"], &v["source_exemptions"]), (&json!("clean"), &exempt(files)));
    }

    // the commands that show a new rule: at once, and once it is committed
    w.rules(&["source /release.env"]);
    let block = between(&privacy, "```sh\n", "```");
    let shows: Vec<bool> = block
        .lines()
        .map(|command| {
            if command.starts_with("git log") {
                w.ok(&["commit"]);
            }
            let out = w.env.cmd("sh", &w.a, &["-c", command]).output().unwrap();
            assert!(out.status.success(), "{command}: {}", String::from_utf8_lossy(&out.stderr));
            let out = String::from_utf8(out.stdout).unwrap();
            out.lines().any(|l| l.starts_with("+rules = ") && l.contains("source /release.env"))
        })
        .collect();
    assert_eq!(shows, [true, true], "{block}");

    // what must be told
    let (privacy, paths) = (one_line(&privacy), one_line(&paths));
    for must in [
        "Only the name is let through",
        "The content, the format and the size of the file are looked at as before",
        "adds the rule together with a token or a private key in the file is refused",
        "Only the project can say it",
        "that git tracks the file already lets nothing through",
        "go by the config in the worktree now, not by the one each commit had",
        "A secret in an old version of the file is found either way",
        "spruce cannot prove who wrote it",
        "`safe.source_exemptions`",
    ] {
        assert!(privacy.contains(must), "docs/privacy.md: {must:?}");
    }
    for must in [
        "Its content is still looked at",
        "`--history` goes by the rules of now",
        "cannot prove who wrote a rule",
        "privacy.md#an-env-file-that-holds-no-secrets",
    ] {
        assert!(paths.contains(must), "docs/configuration.md: {must:?}");
    }
    let changes = read("CHANGELOG.md");
    let entry =
        changes.split("\n- **").find(|e| e.starts_with("Safe mode takes an `.env` file")).expect("CHANGELOG.md");
    let entry = one_line(entry);
    for must in
        ["source /release.env", "safe.source_exemptions", "project_path_rules", "**CM**", "are looked at as before"]
    {
        assert!(entry.contains(must), "CHANGELOG.md: {must:?}");
    }
    let json = read("docs/json.md");
    for field in ["", "[].path", "[].rule", "[].config"] {
        assert!(json.contains(&format!("| `safe.source_exemptions{field}` |")), "docs/json.md: {field}");
    }
}

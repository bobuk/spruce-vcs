//! `spruce journal have`, `export` and `import` between two clones, as programs run them: the stream through pipes,
//! what is said on stderr, and `why` where the journal came to.

mod common;
use common::*;
use std::io::Write;
use std::process::Output;

struct World {
    env: Env,
    run: PathBuf,
    home: PathBuf,
}

impl World {
    /// An agent's turn in `run`, whose journals are ordinary files; `home` has the project and its branches only.
    fn new() -> World {
        let env = Env::new();
        let (run, home, origin) = (env.root.join("run"), env.root.join("home"), env.root.join("origin.git"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("README.md"), "hi\n").unwrap();
        env.ok(&run, &["init", "--create-remote", origin.to_str().unwrap()]);
        std::fs::create_dir_all(run.join(".git/spruce")).unwrap();
        std::fs::write(run.join(".git/spruce/config.toml"), "[journal]\nmode = \"local\"\n").unwrap();
        let w = World { env, run, home };
        w.turn("run-7", "add the hello file", "hello.txt", "hello from the run\n");
        w.env.git(&w.env.root, &["clone", "-q", origin.to_str().unwrap(), "home"]);
        w
    }

    fn turn(&self, session: &str, prompt: &str, file: &str, text: &str) {
        let hook = |event: &str, more: Value| {
            let mut v = json!({ "session_id": session, "cwd": self.run, "hook_event_name": event });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            self.env.hook(&self.run, v);
        };
        hook("UserPromptSubmit", json!({ "prompt": prompt }));
        std::fs::write(self.run.join(file), text).unwrap();
        let input = json!({ "file_path": self.run.join(file), "content": text });
        hook("PostToolUse", json!({ "tool_name": "Write", "tool_input": input, "tool_response": {} }));
        hook("Stop", json!({}));
    }

    fn raw(&self, dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args);
        c.env_remove("SPRUCE_SESSION").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        let mut to = child.stdin.take().unwrap();
        let data = stdin.to_vec();
        let writer = std::thread::spawn(move || {
            let _ = to.write_all(&data);
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        out
    }

    fn ok(&self, dir: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
        let out = self.raw(dir, args, stdin);
        assert!(out.status.success(), "spruce {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }
}

#[test]
fn a_run_comes_home() {
    let w = World::new();
    let objects = || w.env.git(&w.home, &["cat-file", "--batch-all-objects", "--batch-check"]);
    let refs = || w.env.git(&w.home, &["for-each-ref"]);
    let before = (objects(), refs());

    let have = w.ok(&w.home, &["journal", "have", "--prefix", "run-"], b"");
    let out = w.raw(&w.run, &["--json", "journal", "export", "--prefix", "run-", "--have", "-"], &have);
    let sent: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!((&sent["ok"], &sent["sessions"][0]["session"]), (&json!(true), &json!("run-7")), "{sent:#}");
    assert_eq!(sent["bytes"], out.stdout.len());
    let got: Value = serde_json::from_slice(&w.ok(&w.home, &["--json", "journal", "import"], &out.stdout)).unwrap();
    let s = &got["sessions"][0];
    assert_eq!((&s["state"], &s["from"], &s["source"]), (&json!("imported"), &json!("local"), &json!("local")));
    assert_eq!((&s["added"], &s["step"]), (&sent["sessions"][0]["sent"], &sent["sessions"][0]["step"]));
    assert_eq!((objects(), refs()), before);

    // the steps are here, and explain the task's line; the clone's own journals go where they went
    let steps = |d: &Path| w.env.ok(d, &["journal", "list", "--session", "run-7"]);
    assert_eq!(steps(&w.run), steps(&w.home));
    let branch = w.env.git(&w.run, &["branch", "--show-current"]);
    w.env.git(&w.home, &["checkout", "-q", &branch]);
    let why = w.env.ok(&w.home, &["why", "hello.txt:1"]);
    assert_eq!((&why["step"]["session"], &why["step"]["source"]), (&json!("run-7"), &json!("local")), "{why:#}");
    assert_eq!(why["step"]["prompt"]["text"], "add the hello file", "{why:#}");
    let sources = w.env.ok(&w.home, &["journal", "sources"]);
    let active = sources["sources"].as_array().unwrap().iter().find(|s| s["active"] == true).unwrap();
    assert_eq!((&active["id"], &active["sessions"]), (&json!("normal"), &json!(0)));

    // the run goes on; a file for the list; the text for a person
    w.turn("run-7", "and another", "more.txt", "more\n");
    let list = w.env.root.join("have");
    std::fs::write(&list, w.ok(&w.home, &["journal", "have", "--session", "run-7"], b"")).unwrap();
    let args = ["journal", "export", "--session", "run-7", "--have", list.to_str().unwrap()];
    let out = w.raw(&w.run, &args, b"");
    assert!(String::from_utf8_lossy(&out.stderr).contains("1 session(s), "), "{:?}", out);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("hello from the run"));
    let text = String::from_utf8(w.ok(&w.home, &["journal", "import"], &out.stdout)).unwrap();
    assert!(text.contains("local:run-7  ") && text.contains("new step(s)"), "{text}");
    assert_eq!(steps(&w.run), steps(&w.home));
    let again: Value = serde_json::from_slice(&w.ok(&w.home, &["--json", "journal", "import"], &out.stdout)).unwrap();
    assert_eq!((&again["sessions"][0]["state"], &again["sessions"][0]["added"]), (&json!("up_to_date"), &json!(0)));
}

#[test]
fn what_cannot_be_done_is_said() {
    let w = World::new();
    let error = |dir: &Path, args: &[&str], stdin: &[u8]| {
        let out = w.raw(dir, &[&["--json"], args].concat(), stdin);
        let text = if args[1] == "import" { &out.stdout } else { &out.stderr };
        let v: Value = serde_json::from_slice(text).unwrap_or_else(|e| panic!("{args:?}: {e}: {out:?}"));
        (out.status.code().unwrap(), v["error"]["kind"].as_str().unwrap().to_string(), v)
    };
    let (code, kind, _) = error(&w.run, &["journal", "export", "--session", "nobody"], b"");
    assert_eq!((code, kind.as_str()), (2, "unknown_session"));
    let (code, kind, _) = error(&w.run, &["journal", "export", "--session", "run-7", "--have", "-"], b"hm\n");
    assert_eq!((code, kind.as_str()), (8, "journal_have"));
    let (code, kind, _) = error(&w.home, &["journal", "import"], b"hm\n");
    assert_eq!((code, kind.as_str()), (8, "journal_stream"));
    let stream = w.ok(&w.run, &["journal", "export", "--session", "run-7"], b"");
    let (code, kind, v) = error(&w.home, &["journal", "import"], &stream[..stream.len() - 5]);
    assert_eq!((code, kind.as_str()), (8, "journal_stream_cut"));
    assert_eq!(v["sessions"][0]["state"], "imported", "{v:#}");
    assert_eq!(w.raw(&w.run, &["journal", "export"], b"").status.code(), Some(2));
    // a prefix nobody has: a stream of nothing
    let none = w.ok(&w.run, &["journal", "export", "--prefix", "nobody"], b"");
    let text = String::from_utf8(w.ok(&w.home, &["journal", "import"], &none)).unwrap();
    assert!(text.contains("no sessions"), "{text}");
}

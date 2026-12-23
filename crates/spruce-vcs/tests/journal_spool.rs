//! Journal steps that cannot be written at once, through the CLI: the agent goes on, any later command writes them, and
//! `spruce journal` and `spruce doctor` say what is missing. (The library's side: core/tests/journal_spool.rs.)

mod common;
use common::*;

const FULL: &str = "queue=enospc;publish=enospc";
/// The variable the test build takes failures from.
const FAULTS: &str = "SPRUCE_TEST_JOURNAL";

struct Run {
    code: i32,
    json: Value,
    out: String,
    err: String,
}

struct App {
    env: Env,
    dir: PathBuf,
}

impl App {
    /// `mode`: `normal`, `local`, or the name of a journal repository.
    fn new(mode: &str) -> App {
        let env = Env::new();
        let dir = env.root.join("app");
        env.ok(&env.root, &["init", "app", "--local-main"]);
        std::fs::write(dir.join("a.txt"), "first\n").unwrap();
        env.git(&dir, &["add", "-A"]);
        env.git(&dir, &["commit", "-qm", "first"]);
        env.git(&dir, &["update-ref", "refs/heads/main", "HEAD"]);
        let app = App { env, dir };
        app.set(mode, "");
        app
    }

    fn set(&self, mode: &str, more: &str) {
        let place = match mode {
            "normal" | "local" => format!("mode = \"{mode}\"\n"),
            j => {
                let j = self.env.root.join(j);
                if !j.exists() {
                    self.env.git(&self.env.root, &["init", "-q", "--bare", j.to_str().unwrap()]);
                }
                format!("mode = \"remote\"\nremote = \"{}\"\n", j.display())
            }
        };
        let f = self.dir.join(".git/spruce/config.toml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, format!("{more}\n[journal]\n{place}")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(40));
    }

    fn run(&self, faults: &str, args: &[&str], stdin: &str) -> Run {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.dir, args);
        c.env(FAULTS, faults).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        Run {
            code: out.status.code().unwrap_or(-1),
            json: serde_json::from_str(&text).unwrap_or(Value::Null),
            out: text,
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// Hand over a step with a snapshot.
    fn record(&self, faults: &str, session: &str, text: &str) -> Run {
        let step = json!({ "kind": "tool", "summary": text, "data": { "text": text }, "worktree": ".",
                           "time": "2026-02-03T04:05:06Z" });
        let r = self.run(faults, &["--json", "journal", "record", "--session", session, "-"], &step.to_string());
        assert_eq!(r.code, 0, "{} {}", r.out, r.err);
        r
    }

    fn hook(&self, faults: &str, payload: Value) -> Run {
        let r = self.run(faults, &["agent", "hook", "claude"], &payload.to_string());
        assert_eq!(r.code, 0, "{} {}", r.out, r.err);
        r
    }

    /// (pending, skipped) of `source` as `journal`, `journal sources` and `doctor` say, which has to be the same. The
    /// disk is full meanwhile: nothing that waits is written by asking.
    fn counts(&self, source: &str) -> (u64, u64) {
        let ask = |args: &[&str]| self.run("publish=enospc", &[&["--json"], args].concat(), "").json;
        let of = |v: &Value| {
            let all = v.as_array().unwrap_or_else(|| panic!("no list: {v}"));
            let c = all.iter().find(|c| c["source"] == source).unwrap_or_else(|| panic!("no {source}: {v}"));
            (c["pending"].as_u64().unwrap(), c["skipped"].as_u64().unwrap())
        };
        let doctor = of(&ask(&["doctor"])["unrecorded"]);
        let sources = ask(&["journal", "sources"]);
        let s = sources["sources"].as_array().unwrap().iter().find(|s| s["id"] == source).unwrap().clone();
        assert_eq!((s["pending_steps"].as_u64().unwrap(), s["skipped_steps"].as_u64().unwrap()), doctor);
        let journal = ask(&["journal"]);
        if journal["ok"] == true {
            assert_eq!(of(&journal["unrecorded"]), doctor);
        } else {
            assert_eq!((journal["error"]["kind"].as_str(), doctor), (Some("no_journal"), (0, 0)));
        }
        doctor
    }

    fn active(&self) -> String {
        let v = self.env.ok(&self.dir, &["journal", "sources"]);
        let all = v["sources"].as_array().unwrap();
        all.iter().find(|s| s["active"] == true).unwrap()["id"].as_str().unwrap().to_string()
    }

    fn summaries(&self, session: &str) -> Vec<String> {
        let v = self.env.ok(&self.dir, &["journal", "--session", session]);
        v["events"].as_array().unwrap().iter().map(|e| e["summary"].as_str().unwrap().to_string()).collect()
    }
}

#[test]
fn any_later_command_writes_what_waits() {
    for mode in ["normal", "local", "ja"] {
        let app = App::new(mode);
        let (env, a) = (&app.env, &app.dir);
        env.ok(a, &["start", "--name", "task", "Task"]);
        let source = app.active();
        assert_eq!(app.counts(&source), (0, 0), "{mode}");
        app.record("", "S", "one");
        std::fs::write(a.join("a.txt"), "first\nof the step\n").unwrap();
        let r = app.record("publish=enospc", "S", "two");
        assert_eq!((r.json["outcome"].as_str(), &r.json["event"]), (Some("queued"), &Value::Null), "{mode}");
        assert_eq!(
            (r.json["source"].as_str(), r.json["reason"].as_str()),
            (Some(&*source), Some("no space left on the disk"))
        );
        assert!(r.err.contains("warning: a journal step waits to be written"), "{}", r.err);
        assert_eq!(app.counts(&source), (1, 0), "{mode}");
        let text = app.run("publish=enospc", &["journal"], "").out;
        assert!(text.contains(&format!("not in the journal ({source}): 1 pending, 0 skipped")), "{text}");
        let text = app.run("publish=enospc", &["doctor"], "").out;
        assert!(text.contains(&format!("not in the journal ({source}): 1 pending, 0 skipped")), "{text}");

        // a command that fails writes nothing; one that has nothing to do with the journal does
        assert_ne!(app.run("", &["--json", "mark", "show", "none"], "").code, 0);
        assert_eq!(app.counts(&source), (1, 0), "{mode}");
        env.ok(a, &["commit"]);
        std::fs::write(a.join("a.txt"), "something else\n").unwrap();
        app.record("publish=enospc", "S", "three");
        env.ok(a, &["ls"]);
        assert_eq!(app.counts(&source), (0, 0), "{mode}");

        assert_eq!(app.summaries("S"), ["one", "two", "three"], "{mode}");
        let shown = env.ok(a, &["journal", "show", "2", "--session", "S"]);
        assert_eq!(shown["event"]["time"], "2026-02-03T04:05:06Z", "{mode}");
        assert_eq!(shown["event"]["branch"], "task", "{mode}");
        assert_eq!(shown["event"]["id"], r.json["id"], "{mode}");
        let diff = env.ok(a, &["journal", "diff", "2", "--session", "S"]);
        assert!(diff["diff"].as_str().unwrap().contains("+of the step"), "{mode}: {diff:#}");
        // where the line came from: the step that waited
        env.git(a, &["checkout", "-q", "a.txt"]);
        let why = env.ok(a, &["why", "a.txt:2"]);
        assert_eq!((&why["step"]["session"], &why["step"]["seq"]), (&json!("S"), &json!(2)), "{mode}: {why:#}");
    }
}

#[test]
fn losses_are_told_and_stay() {
    for mode in ["normal", "local", "ja"] {
        let app = App::new(mode);
        let source = app.active();
        let r = app.record(FULL, "S", "PAYLOAD-TEXT");
        assert_eq!((r.json["outcome"].as_str(), &r.json["noted"]), (Some("skipped"), &json!(true)), "{mode}");
        assert!(r.err.contains("warning: a journal step was skipped (no space left on the disk"), "{}", r.err);
        // a source with nothing but a loss
        assert_eq!(app.counts(&source), (0, 1), "{mode}");
        let text = app.run("", &["journal"], "").out;
        let want = format!("not in the journal ({source}): 0 pending, 1 skipped (2026-02-03T04:05:06Z)");
        assert!(text.contains("no journal yet") && text.contains(&want), "{text}");
        assert!(text.contains("  skipped  2026-02-03T04:05:06Z  S  tool  no space left on the disk"), "{text}");
        let v = app.env.ok(&app.dir, &["journal"]);
        assert_eq!((&v["session"], &v["events"]), (&Value::Null, &json!([])));
        let losses =
            v["unrecorded"].as_array().unwrap().iter().find(|c| c["source"] == source).unwrap()["losses"].clone();
        assert_eq!(losses[0]["id"], r.json["id"]);
        let mut keys: Vec<&str> = losses[0].as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["id", "reason", "recovered", "session", "time", "type"]);
        assert!(!format!("{text}{v}{}", r.err).contains("PAYLOAD"), "{mode}");
        // and with one that waits; then the disk has room again
        app.record("publish=enospc", "S", "two");
        assert_eq!(app.counts(&source), (1, 1), "{mode}");
        app.env.ok(&app.dir, &["status"]);
        assert_eq!((app.counts(&source), app.summaries("S")), ((0, 1), vec!["two".to_string()]), "{mode}");
        // not even a note
        let app = App::new(mode);
        let r = app.record(&format!("{FULL};reserve-create=enospc"), "S", "x");
        assert_eq!((r.json["outcome"].as_str(), &r.json["noted"]), (Some("skipped"), &json!(false)), "{mode}");
        assert!(r.err.contains("no room to note it"), "{}", r.err);
    }
}

#[test]
fn a_waiting_step_goes_to_the_source_it_was_made_for() {
    let app = App::new("ja");
    let mut sources = vec![];
    for mode in ["ja", "jb", "local", "normal"] {
        app.set(mode, "");
        app.record("publish=enospc", &format!("S-{mode}"), mode);
        sources.push((mode, app.active_quietly()));
    }
    for (mode, source) in &sources {
        assert_eq!(app.counts(source), (1, 0), "{mode}");
    }
    app.env.ok(&app.dir, &["status"]);
    for (mode, source) in &sources {
        assert_eq!(app.counts(source), (0, 0), "{mode}");
        let v = app.env.ok(&app.dir, &["journal", "--session", &format!("S-{mode}")]);
        assert_eq!((v["source"].as_str(), v["events"].as_array().unwrap().len()), (Some(&**source), 1));
    }
    // a replay sends nothing
    for j in ["ja", "jb"] {
        assert_eq!(app.env.git(&app.env.root.join(j), &["for-each-ref"]), "");
    }
}

impl App {
    /// [`App::active`] without writing what waits.
    fn active_quietly(&self) -> String {
        let v = self.run("publish=enospc", &["--json", "journal", "sources"], "").json;
        let all = v["sources"].as_array().unwrap();
        all.iter().find(|s| s["active"] == true).unwrap()["id"].as_str().unwrap().to_string()
    }
}

#[test]
fn a_full_disk_does_not_stop_the_agent() {
    for faults in ["publish=enospc", FULL, "queue=enospc;publish=enospc;reserve=enospc", "snapshot=enospc"] {
        let app = App::new("normal");
        let (env, a) = (&app.env, &app.dir);
        let base = |event: &str| json!({ "session_id": "S", "cwd": a, "hook_event_name": event });
        let with = |event: &str, more: Value| {
            let mut v = base(event);
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            v
        };
        // the prompt is recorded, and with it the tree the first change is compared with
        app.hook("", with("UserPromptSubmit", json!({ "prompt": "change the file" })));
        std::fs::write(a.join("a.txt"), "changed\n").unwrap();
        let tool = json!({ "tool_name": "Write", "tool_input": { "file_path": a.join("a.txt") }, "tool_response": {} });
        let r = app.hook(faults, with("PostToolUse", tool));
        assert!(r.err.contains("warning: a journal step"), "{faults}: {}", r.err);
        // the branch was started and the turn saved all the same
        assert_eq!(env.git(a, &["branch", "--show-current"]), "change-the-file", "{faults}");
        app.hook(faults, with("Stop", json!({ "last_assistant_message": "done, all of it" })));
        assert_eq!(env.git(a, &["status", "--porcelain"]), "", "{faults}");
        assert_eq!(env.git(a, &["show", "HEAD:a.txt"]), "changed", "{faults}");
        let (pending, skipped) = app.counts("normal");
        match faults {
            "publish=enospc" => assert_eq!((pending, skipped), (3, 0)),
            FULL => assert_eq!((pending, skipped), (0, 3)),
            "snapshot=enospc" => assert_eq!((pending, skipped), (0, 2), "the reply has no snapshot"),
            _ => assert_eq!((pending, skipped), (0, 0), "nowhere to note it"),
        }
        // the next hook writes what waits, in its order
        app.hook("", with("Notification", json!({ "message": "still here" })));
        let mut want = vec!["change the file"];
        match faults {
            "publish=enospc" => want.extend(["Write a.txt", "done, all of it", ""]),
            "snapshot=enospc" => want.push("done, all of it"),
            _ => {}
        }
        want.push("still here");
        let got: Vec<String> =
            app.summaries("S").into_iter().map(|s| s.replace(&format!("{}/", a.display()), "")).collect();
        assert_eq!(got, want, "{faults}");
    }
}

#[test]
fn a_transcript_is_neither_lost_nor_read_twice() {
    for faults in ["publish=enospc", FULL] {
        let app = App::new("normal");
        let transcript = app.env.root.join("t.jsonl");
        let line = |kind: &str, text: &str| {
            json!({ "type": kind, "uuid": text, "timestamp": "2026-02-03T04:05:06Z",
                    "message": { "role": kind, "content": [{ "type": "text", "text": text }] } })
            .to_string()
        };
        let lines = [line("user", "asked"), line("assistant", "first reply"), line("assistant", "second reply")];
        std::fs::write(&transcript, format!("{}\n", lines.join("\n"))).unwrap();
        app.hook("", json!({ "session_id": "S", "cwd": app.dir, "hook_event_name": "Notification", "message": "hi" }));
        let args = ["agent", "flush", "--session", "S", "--delay", "0", "--transcript", transcript.to_str().unwrap()];
        for _ in 0..3 {
            app.run(faults, &args, "");
        }
        // three times the same steps: kept once, or one loss (it stops at the first line that is not kept)
        assert_eq!(app.counts("normal"), if faults == FULL { (0, 1) } else { (3, 0) }, "{faults}");
        app.run("", &args, "");
        app.run("", &args, "");
        assert_eq!(app.summaries("S"), ["hi", "asked", "first reply", "second reply"], "{faults}");
        assert_eq!(app.counts("normal"), (0, 0), "{faults}: the line was read again, it is no loss");
    }
}

#[test]
fn commands_that_race_write_every_step_once() {
    for mode in ["normal", "local"] {
        let app = App::new(mode);
        const EACH: usize = 6;
        std::thread::scope(|s| {
            for w in ["a", "b"] {
                let app = &app;
                s.spawn(move || {
                    for n in 0..EACH {
                        // the same contents in both; every other one has to wait
                        app.record(if n % 2 == 0 { "publish=enospc" } else { "" }, "S", &format!("step {n}"));
                        if w == "b" {
                            app.run("", &["status"], "");
                        }
                    }
                });
            }
        });
        app.env.ok(&app.dir, &["status"]);
        let source = app.active();
        assert_eq!(app.counts(&source), (0, 0), "{mode}");
        let mut all = app.summaries("S");
        assert_eq!(all.len(), 2 * EACH, "{mode}: {all:?}");
        let first: Vec<usize> =
            (0..EACH).map(|n| all.iter().position(|s| *s == format!("step {n}")).unwrap()).collect();
        assert!(first.is_sorted(), "{mode}: {all:?}");
        all.sort();
        assert!(all.chunks(2).all(|c| c[0] == c[1]), "{mode}: {all:?}");
    }
}

#[test]
fn a_command_that_is_killed_leaves_the_step_to_the_next() {
    for mode in ["normal", "local", "ja"] {
        for point in ["accepted", "ref", "published"] {
            let app = App::new(mode);
            let step = json!({ "kind": "tool", "summary": "one", "worktree": "." }).to_string();
            let r = app.run(&format!("{point}=exit"), &["journal", "record", "--session", "S", "-"], &step);
            assert_eq!(r.code, 86, "{mode} {point}: {}", r.err);
            app.env.ok(&app.dir, &["status"]);
            app.env.ok(&app.dir, &["status"]);
            assert_eq!(app.summaries("S"), ["one"], "{mode} {point}");
            assert_eq!(app.counts(&app.active()), (0, 0), "{mode} {point}");
        }
    }
}

#[test]
fn a_prune_leaves_what_waits() {
    for mode in ["normal", "local", "ja"] {
        let app = App::new(mode);
        app.record("", "S", "one");
        app.record("publish=enospc", "S", "two");
        app.record("publish=enospc", "T", "only waits");
        // (a command that succeeds publishes what waits: this one looks first)
        let r = app.run("", &["--json", "journal", "prune", "--older-than", "0s"], "");
        assert_eq!((r.code, &r.json["pruned"]), (0, &json!([])), "{mode}: {}", r.out);
        let of = |s: &str| r.json["kept"].as_array().unwrap().iter().find(|v| v["session"] == s).unwrap().clone();
        assert_eq!((&of("S")["events"], &of("S")["pending"]), (&json!(1), &json!(1)), "{mode}");
        assert_eq!((&of("T")["events"], &of("T")["pending"]), (&json!(0), &json!(1)), "{mode}");
        assert_eq!((&of("S")["kind"], &of("T")["kind"]), (&json!("pending"), &json!("pending")), "{mode}");
        app.env.ok(&app.dir, &["status"]);
        assert_eq!(
            (app.summaries("S"), app.summaries("T")),
            (vec!["one".into(), "two".into()], vec!["only waits".into()])
        );
        assert_eq!(app.counts(&app.active()), (0, 0), "{mode}");
    }
}

#[test]
fn secrets_are_in_no_diagnostic() {
    let token = format!("gh{}_{}", 'p', "Zt8Qw2".repeat(6));
    for more in ["", "safe = true"] {
        for mode in ["normal", "local", "ja"] {
            let app = App::new(mode);
            app.set(mode, more);
            let step = json!({ "kind": format!("kind {token}"), "summary": format!("ran {token}"),
                               "data": { "text": token } });
            for faults in ["publish=enospc", FULL] {
                let args = ["--json", "journal", "record", "--session", "S", "-"];
                let r = app.run(faults, &args, &step.to_string());
                if more.is_empty() {
                    assert_eq!(r.code, 0, "{} {}", r.out, r.err);
                } else {
                    assert_eq!(r.json["error"]["kind"], "safe_blocked", "{}", r.out);
                }
                let mut said = format!("{}{}", r.out, r.err);
                for args in [&["journal"][..], &["doctor"], &["--json", "journal"], &["--json", "doctor"]] {
                    let r = app.run("publish=enospc", args, "");
                    said.push_str(&format!("{}{}", r.out, r.err));
                }
                assert!(!said.contains(&token), "{mode} {more} {faults}: {said}");
            }
            let want = if more.is_empty() { (1, 1) } else { (0, 0) };
            assert_eq!(app.counts(&app.active_quietly()), want, "{mode} {more}");
        }
    }
}

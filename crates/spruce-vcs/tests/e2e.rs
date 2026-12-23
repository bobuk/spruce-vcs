mod common;
use common::*;
use std::io::Write;

#[test]
fn full_cycle_conflicts_and_journal() {
    let env = Env::new();
    let a = env.root.join("a");
    let b = env.root.join("b");
    let remote = env.root.join("remote.git");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "line one\nline two\n").unwrap();

    // init seeds main on a fresh bare remote and leaves us detached
    let v = env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
    assert_eq!(v["seeded_main"], true);
    let v = env.ok(&a, &["status"]);
    assert_eq!(v["branch"], Value::Null);
    assert!(a.join(".spruce/config.toml").exists());

    // start → commit → desc → finish
    let v = env.ok(&a, &["start", "Add hello"]);
    assert_eq!(v["branch"], "add-hello");
    std::fs::write(a.join("hello.txt"), "hi\n").unwrap();
    let v = env.ok(&a, &["commit"]);
    assert_eq!(v["committed"], true);
    assert_eq!(env.git(&a, &["log", "-1", "--format=%B"]), "");
    env.ok(&a, &["desc", "Add hello file"]);
    let v = env.ok(&a, &["finish"]);
    assert_eq!(v["ready"], true);

    // a second clone sees it as ready and merges it
    let v = env.ok(&env.root, &["clone", remote.to_str().unwrap(), b.to_str().unwrap()]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    assert!(v["dir"].is_string());
    let v = env.ok(&b, &["branch", "list", "--ready"]);
    assert_eq!(v["branches"][0]["name"], "add-hello");
    let v = env.ok(&b, &["merge", "add-hello", "--dry-run"]);
    assert_eq!(v["mergeable"], true);
    // what it would merge, and into what: main, the landed head and the structural files beside the tree
    assert_eq!(v["main"].as_str(), Some(env.git(&b, &["rev-parse", "origin/main"]).as_str()));
    assert_eq!(v["head"].as_str(), Some(env.git(&b, &["rev-parse", "origin/add-hello"]).as_str()));
    assert_eq!(v["structural"], serde_json::json!([]));
    env.ok(&b, &["merge", "add-hello"]);
    let msg = env.git(&b, &["log", "-1", "--format=%B", "origin/main"]);
    assert!(msg.starts_with("Add hello file"), "{msg}");
    assert!(msg.contains("Spruce-Branch: add-hello"));
    let v = env.ok(&a, &["branch", "list", "--all"]);
    assert_eq!(v["branches"][0]["status"], "merged");
    // pushing to a merged branch is refused
    let (code, v) = env.spruce(&a, &["push"]);
    assert_ne!(code, 0, "{v}");

    // two branches edit the same line → the second one conflicts
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "c1"]);
    std::fs::write(a.join("README.md"), "line ONE from c1\nline two\n").unwrap();
    env.ok(&a, &["finish", "--desc", "c1 change"]);
    env.ok(&b, &["start", "c2"]);
    std::fs::write(b.join("README.md"), "line ONE from c2\nline two\n").unwrap();
    env.ok(&b, &["finish", "--desc", "c2 change"]);
    env.ok(&a, &["merge", "c1"]);
    let (code, v) = env.spruce(&b, &["merge", "c2"]);
    assert_eq!(code, 5, "{v}");
    assert_eq!(v["conflict_paths"], json!(["README.md"]));

    // resolve in the branch: pull records the conflict (committed with markers), the branch can't merge until
    // the markers are gone and `spruce resolve` ran
    let v = env.ok(&b, &["pull"]);
    assert_eq!(v["conflicts"][0]["path"], "README.md", "{v}");
    let (code, _) = env.spruce(&b, &["resolve", "README.md"]);
    assert_eq!(code, 5, "markers left");
    std::fs::write(b.join("README.md"), "line ONE from c2\nline two\n").unwrap();
    env.ok(&b, &["resolve", "README.md"]);
    env.ok(&b, &["push"]);
    let v = env.ok(&b, &["status"]);
    assert_eq!(v["ready"], false, "push after ready must clear ready: {v}");
    let (code, v) = env.spruce(&b, &["merge", "c2"]);
    assert_eq!((code, v["blockers"][0]["kind"].as_str()), (9, Some("not_ready")), "{v:#}");
    env.ok(&b, &["ready"]);
    env.ok(&b, &["merge", "c2"]);
    env.ok(&b, &["switch", "--detach"]);
    assert_eq!(std::fs::read_to_string(b.join("README.md")).unwrap(), "line ONE from c2\nline two\n");

    // close / reopen
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "Doomed idea"]);
    std::fs::write(a.join("doomed.txt"), "x\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    env.ok(&a, &["close", "--reason", "nope"]);
    let v = env.ok(&a, &["branch", "list"]);
    assert!(v["branches"].as_array().unwrap().iter().all(|b| b["name"] != "doomed-idea"));
    env.ok(&a, &["branch", "reopen", "doomed-idea"]);
    env.ok(&a, &["close", "doomed-idea"]);

    // ---- agent journal through Claude Code hooks ----
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["agent", "install", "claude"]);
    let settings: Value =
        serde_json::from_str(&std::fs::read_to_string(a.join(".claude/settings.json")).unwrap()).unwrap();
    assert!(settings["hooks"]["PostToolUse"].is_array());
    // installing twice does not duplicate
    env.ok(&a, &["agent", "install", "claude"]);
    let again: Value =
        serde_json::from_str(&std::fs::read_to_string(a.join(".claude/settings.json")).unwrap()).unwrap();
    assert_eq!(again["hooks"]["Stop"].as_array().unwrap().len(), 1);

    let transcript = env.root.join("t.jsonl");
    std::fs::write(&transcript, "").unwrap();
    let base = json!({ "session_id": "sess-1", "cwd": a, "transcript_path": transcript });
    let with = |extra: Value| {
        let mut v = base.clone();
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    env.hook(&a, with(json!({ "hook_event_name": "SessionStart", "source": "startup" })));
    // a question that changes nothing does not create a branch
    env.hook(&a, with(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Что в этом репозитории?" })));
    env.hook(
        &a,
        with(json!({ "hook_event_name": "PostToolUse", "tool_name": "Read", "tool_input": { "file_path": "x" } })),
    );
    env.hook(&a, with(json!({ "hook_event_name": "Stop" })));
    assert_eq!(env.ok(&a, &["status"])["branch"], Value::Null);
    // the first change after a prompt starts a branch named after it
    env.hook(&a, with(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Добавь файл с приветствием" })));
    assert_eq!(env.ok(&a, &["status"])["branch"], Value::Null, "branch starts lazily");
    std::fs::write(a.join("greet.txt"), "привет\n").unwrap();
    env.hook(
        &a,
        with(json!({ "hook_event_name": "PostToolUse", "tool_name": "Write",
        "tool_input": { "file_path": "greet.txt", "content": "привет\n" },
        "tool_response": { "success": true, "note": "api_key=sk-abcdefghijklmnopqrstuvwxyz123456" } })),
    );
    assert_eq!(env.ok(&a, &["status"])["branch"], "dobav-fayl-s-privetstviem", "auto-start on the first change");
    std::fs::write(
        &transcript,
        json!({ "type": "assistant", "timestamp": "2026-12-13T10:00:00Z",
                "message": { "model": "claude-opus-5-5", "content": [
                    { "type": "thinking", "thinking": "hmm" },
                    { "type": "text", "text": "Готово, файл создан." } ] } })
        .to_string()
            + "\n",
    )
    .unwrap();
    env.hook(&a, with(json!({ "hook_event_name": "Stop" })));

    let v = env.ok(&a, &["journal"]);
    let kinds: Vec<&str> = v["events"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["session.start", "prompt", "tool", "stop", "prompt", "tool", "message", "stop"], "{v:#}");
    let v = env.ok(&a, &["journal", "-n", "2"]);
    assert_eq!(v["events"].as_array().unwrap().len(), 2, "journal -n works without `list`");
    // a read-only tool step carries no snapshot, a writing one does
    assert!(env.ok(&a, &["journal", "show", "3"])["event"]["snapshot"].is_null());
    assert!(env.ok(&a, &["journal", "show", "6"])["event"]["snapshot"].is_string());
    // thinking is off by default; secrets are redacted
    let tool = env.ok(&a, &["journal", "show", "6"]);
    let note = tool["event"]["data"]["output"]["note"].as_str().unwrap();
    assert!(note.contains("[REDACTED]") && !note.contains("sk-abc"), "{note}");
    let d = env.ok(&a, &["journal", "diff", "6"]);
    assert!(d["diff"].as_str().unwrap().contains("greet.txt"));

    // Stop checkpointed and pushed both the branch and the journal
    let remote_refs = env.git(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert!(remote_refs.contains("refs/heads/dobav-fayl-s-privetstviem"), "{remote_refs}");
    assert!(remote_refs.contains("refs/spruce/journal/sess-1"), "{remote_refs}");

    // roll the working tree back to the prompt step (before the file existed), then undo
    let v = env.ok(&a, &["restore", "--step", "5"]);
    assert!(!a.join("greet.txt").exists());
    let undo = v["undo_step"].as_u64().unwrap().to_string();
    env.ok(&a, &["restore", "--step", &undo]);
    assert!(a.join("greet.txt").exists());

    // merging records the journal session in the squash commit
    env.ok(&a, &["finish", "--desc", "Greeting file"]);
    env.ok(&a, &["merge"]);
    let msg = env.git(&a, &["log", "-1", "--format=%B", "origin/main"]);
    assert!(msg.contains("Spruce-Journal: sess-1"), "{msg}");

    // why: a line → the task, the agent step that wrote it and the prompt behind it
    let v = env.ok(&a, &["why", "greet.txt:1"]);
    assert_eq!(v["branch"], "dobav-fayl-s-privetstviem", "{v:#}");
    assert_eq!(v["title"], "Greeting file");
    assert_eq!(v["step"]["seq"], 6);
    assert_eq!(v["step"]["prompt"]["text"], "Добавь файл с приветствием");
    let v = env.ok(&a, &["why", "greet.txt"]);
    assert_eq!(v["tasks"][0]["prompts"][0]["text"], "Добавь файл с приветствием", "{v:#}");
    let v = env.ok(&a, &["why", "README.md:1"]);
    assert!(v["step"].is_null());

    // revert: a merged task is undone through a new branch for a human to merge
    let v = env.ok(&a, &["revert", "dobav-fayl-s-privetstviem"]);
    assert_eq!(v["branch"], "revert-dobav-fayl-s-privetstviem", "{v:#}");
    assert!(!a.join("greet.txt").exists());
    assert!(v["description"].as_str().unwrap().starts_with("Revert \"Greeting file\""));
    env.ok(&a, &["close", "--reason", "test"]);

    // prompts that only exist in the transcript are imported once; system wrappers are not prompts
    let tline = |v: Value| v.to_string() + "\n";
    std::fs::write(
        &transcript,
        tline(json!({ "type": "user", "timestamp": "2026-12-13T09:00:00Z", "message": { "role": "user", "content": "Ранний промпт до хуков" } }))
            + &tline(json!({ "type": "user", "timestamp": "2026-12-13T09:00:01Z", "message": { "role": "user", "content": [ { "type": "tool_result", "content": "x" } ] } }))
            + &tline(json!({ "type": "user", "timestamp": "2026-12-13T09:00:02Z", "message": { "role": "user", "content": "<task-notification>done</task-notification>" } }))
            + &tline(json!({ "type": "user", "timestamp": "2026-12-13T09:00:03Z", "message": { "role": "user", "content": "Добавь файл с приветствием" } }))
            + &tline(json!({ "type": "assistant", "timestamp": "2026-12-13T10:00:00Z", "message": { "content": [ { "type": "text", "text": "Готово, файл создан." } ] } })),
    )
    .unwrap();
    let v = env.ok(&a, &["journal", "resync", "--session", "sess-1"]);
    // a late flush left running by an earlier Stop hook may have imported it first: either way it is there once
    assert!(v["added"] == 1 || v["added"] == 0, "only the missing prompt is added: {v}");
    let early = env.ok(&a, &["journal", "list", "--session", "sess-1"])["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["summary"].as_str().unwrap_or_default().contains("Ранний промпт"))
        .count();
    assert_eq!(early, 1);
    let v = env.ok(&a, &["journal", "resync", "--session", "sess-1"]);
    assert_eq!(v["added"], 0, "resync is idempotent");
    env.hook(&a, with(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "<task-notification>bg done</task-notification>" })));
    let v = env.ok(&a, &["journal", "list", "--session", "sess-1"]);
    let evs = v["events"].as_array().unwrap();
    assert_eq!(evs.iter().filter(|e| e["type"] == "prompt").count(), 3);
    assert_eq!(evs.last().unwrap()["type"], "system");

    // ---- web viewer ----
    let mut server = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // kill the server even if an assertion below fails, or it keeps the test's pipes open
    struct Reap(u32);
    impl Drop for Reap {
        fn drop(&mut self) {
            if std::thread::panicking() {
                let _ = Command::new("kill").arg(self.0.to_string()).status();
            }
        }
    }
    let _reap = Reap(server.id());
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(server.stderr.take().unwrap()), &mut line).unwrap();
    let addr = line.split("http://").nth(1).unwrap().split('/').next().unwrap().to_string();
    let get = |path: &str| -> (String, String) {
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut resp = String::new();
        std::io::Read::read_to_string(&mut s, &mut resp).unwrap();
        let (head, body) = resp.split_once("\r\n\r\n").unwrap();
        (head.lines().next().unwrap().to_string(), body.to_string())
    };
    let pages = [
        ("/", "Greeting file"),
        ("/history", "c2 change"),
        ("/history", "class=\"graph\""),
        ("/", "class=\"graph\""),
        ("/session/sess-1", "Ранний промпт до хуков"),
        ("/branch/dobav-fayl-s-privetstviem", "Asked"),
        ("/branches?show=all", "doomed-idea"),
        ("/branch/add-hello", "Add hello file"),
        ("/branch/dobav-fayl-s-privetstviem", "greet.txt"),
        ("/journal", "sess-1"),
        ("/session/sess-1", "Готово, файл создан."),
        ("/session/sess-1/6", "greet.txt"),
        ("/tree/main", "README.md"),
        ("/tree/main/hello.txt", "hi"),
        ("/tree/add-hello/hello.txt", "hi"),
        ("/style.css", "--accent"),
        ("/tree/main/README.md", "/why/README.md?rev="),
        ("/why/greet.txt?line=1&rev=dobav-fayl-s-privetstviem", "Добавь файл с приветствием"),
        ("/journal/sess-1/6", "greet.txt"),
        ("/why?path=greet.txt&line=1&rev=dobav-fayl-s-privetstviem", "Добавь файл с приветствием"),
    ];
    for (path, needle) in pages {
        let (status, body) = get(path);
        assert!(status.contains("200"), "{path}: {status}");
        assert!(body.contains(needle), "{path} lacks {needle:?}");
    }
    assert!(get("/branch/nope").0.contains("404"));
    assert!(get("/tree/--help").0.contains("404"));
    let (_, activity) = get("/branch/add-hello");
    assert!(!activity.contains("Initial import"), "meta events must not leak main history");
    // lifecycle: status sees it, a second serve reuses it, stop ends it
    let v = env.ok(&a, &["serve", "status"]);
    assert_eq!(v["running"][0]["pid"], server.id(), "{v}");
    assert!(v["running"][0]["url"].as_str().unwrap().contains(&addr));
    let v = env.ok(&a, &["serve"]);
    assert_eq!(v["already_running"], true);
    let v = env.ok(&a, &["serve", "stop"]);
    assert_eq!(v["stopped"], json!([server.id()]));
    assert!(server.wait().unwrap().code().is_none(), "terminated by a signal");
    assert!(!a.join(".git/spruce/serve.json").exists());
    let v = env.ok(&a, &["serve", "status"]);
    assert_eq!(v["running"], json!([]));
    assert_eq!(env.ok(&a, &["serve", "stop"])["stopped"], json!([]));
}

#[test]
fn global_install_respects_config_dir_and_only_acts_in_spruce_repos() {
    let env = Env::new();
    let cfg = env.root.join("my-claude-config");
    std::fs::create_dir_all(&cfg).unwrap();
    let existing = json!({ "model": "opus", "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "other-tool" } ] } ] } });
    std::fs::write(cfg.join("settings.json"), existing.to_string()).unwrap();

    let run = |dir: &Path, args: &[&str], stdin: &str| {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a);
        c.env("CLAUDE_CONFIG_DIR", &cfg).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stdout));
        serde_json::from_slice::<Value>(&out.stdout).unwrap_or(Value::Null)
    };

    let v = run(&env.root, &["agent", "install", "claude", "--global"], "");
    assert!(v["backup"].is_string());
    let s: Value = serde_json::from_str(&std::fs::read_to_string(cfg.join("settings.json")).unwrap()).unwrap();
    assert_eq!(s["model"], "opus");
    let stop = s["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop.len(), 2, "existing hook kept, ours added");
    assert!(stop[1]["hooks"][0]["command"].as_str().unwrap().contains("agent hook claude"));
    assert!(cfg.join("skills/spruce/SKILL.md").exists());

    // a plain git repo (not set up with spruce) is left alone by the hook
    let plain = env.root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    env.git(&plain, &["init", "-q"]);
    let ev = json!({ "hook_event_name": "UserPromptSubmit", "session_id": "s", "cwd": plain, "prompt": "hello" });
    run(&plain, &["agent", "hook", "claude"], &ev.to_string());
    assert_eq!(env.git(&plain, &["for-each-ref"]), "");
    assert!(!plain.join(".git/spruce").exists());

    // uninstall restores the original hooks
    let v = run(&env.root, &["agent", "uninstall", "claude", "--global"], "");
    assert_eq!(v["removed"], 7);
    let s: Value = serde_json::from_str(&std::fs::read_to_string(cfg.join("settings.json")).unwrap()).unwrap();
    assert_eq!(s, existing);
    assert!(!cfg.join("skills/spruce").exists());
}

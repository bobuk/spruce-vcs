mod common;
use common::*;
use std::io::Write;

fn refs(env: &Env, dir: &Path, prefix: &str) -> Vec<String> {
    let out = env.git(dir, &["for-each-ref", "--format=%(refname)", prefix]);
    out.lines().map(|l| l.trim_start_matches(prefix).to_string()).collect()
}

fn record(env: &Env, dir: &Path, session: &str, kind: &str, summary: &str) {
    let data = json!({ "text": summary }).to_string();
    env.ok(dir, &["journal", "record", "--type", kind, "--session", session, "--summary", summary, "--data", &data]);
}

fn sessions(env: &Env, dir: &Path) -> Vec<String> {
    let v = env.ok(dir, &["journal", "sessions"]);
    let mut s: Vec<String> =
        v["sessions"].as_array().unwrap().iter().map(|r| r["session"].as_str().unwrap().to_string()).collect();
    s.sort();
    s
}

fn names(v: &Value, key: &str) -> Vec<String> {
    let mut s: Vec<String> =
        v[key].as_array().unwrap().iter().map(|r| r["session"].as_str().unwrap().to_string()).collect();
    s.sort();
    s
}

/// Sessions on a merged, an open and a closed branch, one outside any branch and one that crossed an open branch.
fn setup(env: &Env) -> (PathBuf, PathBuf) {
    let a = env.root.join("a");
    let remote = env.root.join("remote.git");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
    record(env, &a, "s-main", "prompt", "just a question");

    env.ok(&a, &["start", "Task one"]);
    record(env, &a, "s-merged", "prompt", "do one");
    record(env, &a, "s-mixed", "prompt", "one, then two");
    std::fs::write(a.join("one.txt"), "1\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Task one"]);
    env.ok(&a, &["merge"]);

    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "Task three"]);
    record(env, &a, "s-closed", "prompt", "do three");
    std::fs::write(a.join("three.txt"), "3\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    env.ok(&a, &["close", "--reason", "nope"]);

    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "Task two"]);
    record(env, &a, "s-open", "prompt", "do two");
    record(env, &a, "s-mixed", "message", "now on two");
    std::fs::write(a.join("two.txt"), "2\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    (a, remote)
}

#[test]
fn prune_dry_run_local_and_remote() {
    let env = Env::new();
    let (a, remote) = setup(&env);
    let all = ["s-closed", "s-main", "s-merged", "s-mixed", "s-open"];
    assert_eq!(refs(&env, &remote, "refs/spruce/journal/"), all);

    // a clone fetches journals by default
    let b = env.root.join("b");
    env.ok(&env.root, &["clone", remote.to_str().unwrap(), b.to_str().unwrap()]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    assert_eq!(sessions(&env, &b), all);
    let specs = env.git(&b, &["config", "--get-all", "remote.origin.fetch"]);
    assert!(specs.contains("+refs/spruce/journal/*:refs/spruce/remotes/origin/journal/*"), "{specs}");

    // everything is fresh: nothing to prune with the default age
    let v = env.ok(&a, &["journal", "prune", "--dry-run"]);
    assert_eq!(names(&v, "pruned"), Vec::<String>::new());
    assert!(v["kept"][0]["reason"].as_str().is_some());

    let stats = env.ok(&a, &["journal", "stats"]);
    assert_eq!(stats["sessions"], 5, "{stats:#}");
    assert_eq!(stats["events"], 6);
    assert!(stats["size_bytes"].as_u64().unwrap() > 0);
    assert_eq!(stats["prunable"], 0);

    // dry run: reports, touches nothing
    let v = env.ok(&a, &["journal", "prune", "--older-than", "0s", "--dry-run"]);
    assert_eq!(names(&v, "pruned"), ["s-closed", "s-main", "s-merged"], "{v:#}");
    assert_eq!(names(&v, "kept"), ["s-mixed", "s-open"]);
    let mixed = v["kept"].as_array().unwrap().iter().find(|k| k["session"] == "s-mixed").unwrap();
    assert_eq!(mixed["reason"], "branch task-two is open");
    assert_eq!(sessions(&env, &a), all);
    assert!(a.join(".git/spruce/journal-s-merged.json").exists());

    // local prune: refs and state files go, the remote keeps them, and fetching does not bring them back
    let v = env.ok(&a, &["journal", "prune", "--older-than", "0s"]);
    assert_eq!(names(&v, "pruned"), ["s-closed", "s-main", "s-merged"]);
    assert_eq!(v["still_on_remote"], 3);
    assert!(v["recommended_next_commands"][0].as_str().unwrap().contains("--remote"));
    assert_eq!(sessions(&env, &a), ["s-mixed", "s-open"]);
    assert!(!a.join(".git/spruce/journal-s-merged.json").exists());
    assert!(a.join(".git/spruce/journal-s-open.json").exists());
    assert_eq!(refs(&env, &remote, "refs/spruce/journal/"), all);
    env.ok(&a, &["branch", "list"]); // fetches
    assert_eq!(sessions(&env, &a), ["s-mixed", "s-open"]);

    // remote prune: one atomic push of deletions; open work is never touched
    let v = env.ok(&a, &["journal", "prune", "--older-than", "0s", "--remote"]);
    assert_eq!(names(&v, "pruned"), ["s-closed", "s-main", "s-merged"], "{v:#}");
    assert_eq!(refs(&env, &remote, "refs/spruce/journal/"), ["s-mixed", "s-open"]);
    assert_eq!(refs(&env, &a, "refs/spruce/remotes/origin/journal/"), ["s-mixed", "s-open"]);

    // other clones drop their copies of what the remote pruned
    env.ok(&b, &["branch", "list"]);
    assert_eq!(sessions(&env, &b), ["s-mixed", "s-open"]);
    // a session still being written is ahead of the remote and is never moved back by a fetch
    record(&env, &a, "s-open", "message", "more");
    env.ok(&a, &["branch", "list"]);
    let v = env.ok(&a, &["journal", "--session", "s-open"]);
    assert_eq!(v["events"].as_array().unwrap().len(), 2);
    // and it reaches the others on the next push and fetch
    env.ok(&a, &["push"]);
    env.ok(&b, &["branch", "list"]);
    let v = env.ok(&b, &["journal", "--session", "s-open"]);
    assert_eq!(v["events"].as_array().unwrap().len(), 2);

    let (code, v) = env.spruce(&a, &["journal", "prune", "--older-than", "soon"]);
    assert_eq!(code, 2, "{v}");
}

#[test]
fn fetch_none_keeps_journals_out() {
    let env = Env::new();
    let (a, remote) = setup(&env);
    // the repo switches journal fetching off for everyone
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "No journal fetch"]);
    let cfg = std::fs::read_to_string(a.join(".spruce/config.toml")).unwrap();
    std::fs::write(a.join(".spruce/config.toml"), cfg.replace("fetch = \"all\"", "fetch = \"none\"")).unwrap();
    env.ok(&a, &["finish", "--desc", "Do not fetch journals"]);
    env.ok(&a, &["merge"]);

    let c = env.root.join("c");
    env.ok(&env.root, &["clone", remote.to_str().unwrap(), c.to_str().unwrap()]);
    let specs = env.git(&c, &["config", "--get-all", "remote.origin.fetch"]);
    assert!(!specs.contains("journal"), "{specs}");
    assert_eq!(sessions(&env, &c), Vec::<String>::new());
    env.ok(&c, &["branch", "list"]);
    let all = refs(&env, &c, "refs/spruce/");
    let of_remote = |r: &str| r.starts_with("remotes/") && !r.starts_with("remotes/origin/records/");
    assert!(all.iter().all(|r| !r.contains("journal/") && !r.contains("journal-meta/") && !of_remote(r)), "{all:?}");

    // --remote prune still looks at what the remote has, without copying journals in
    let v = env.ok(&c, &["journal", "prune", "--older-than", "0s", "--remote", "--dry-run"]);
    assert_eq!(names(&v, "pruned"), ["s-closed", "s-main", "s-merged"], "{v:#}");
    assert_eq!(sessions(&env, &c), Vec::<String>::new());
}

#[test]
fn metadata_push() {
    let env = Env::new();
    let a = env.root.join("a");
    let remote = env.root.join("remote.git");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
    std::fs::create_dir_all(a.join(".git/spruce")).unwrap();
    std::fs::write(a.join(".git/spruce/config.toml"), "[journal]\npush = \"metadata\"\nrecord_thinking = true\n")
        .unwrap();

    let transcript = env.root.join("t.jsonl");
    std::fs::write(&transcript, "").unwrap();
    let base = json!({ "session_id": "sess-m", "cwd": a, "transcript_path": transcript });
    let hook = |extra: Value| {
        let mut v = base.clone();
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        env.hook(&a, v);
    };
    hook(json!({ "hook_event_name": "SessionStart", "source": "startup" }));
    hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Write the big file" }));
    let big = "x".repeat(5000);
    std::fs::write(a.join("big.txt"), &big).unwrap();
    hook(json!({ "hook_event_name": "PostToolUse", "tool_name": "Write",
                 "tool_input": { "file_path": "big.txt", "content": big },
                 "tool_response": { "stdout": "a very long tool output" } }));
    std::fs::write(
        &transcript,
        json!({ "type": "assistant", "timestamp": "2026-12-13T10:00:00Z",
                "message": { "content": [ { "type": "thinking", "thinking": "private musings" },
                                          { "type": "text", "text": "Done, wrote it." } ] } })
        .to_string()
            + "\n",
    )
    .unwrap();
    hook(json!({ "hook_event_name": "Stop" }));
    hook(json!({ "hook_event_name": "SessionEnd", "reason": "exit" }));

    // locally: the full journal; on the remote: only the stripped copy
    let full = env.ok(&a, &["journal", "--session", "sess-m"]);
    let kinds: Vec<&str> = full["events"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"thinking"), "{kinds:?}");
    let on_remote = env.git(&remote, &["for-each-ref", "--format=%(refname)", "refs/spruce/"]);
    let copy = on_remote.lines().find(|r| r.starts_with("refs/spruce/journal-meta/session-")).expect("a copy");
    let id = copy.rsplit('/').next().unwrap();
    assert!(!on_remote.contains("refs/spruce/journal/") && !on_remote.contains("sess-m"), "{on_remote}");

    let tip = env.git(&remote, &["rev-parse", copy]);
    for line in env.git(&remote, &["rev-list", "--parents", &tip]).lines() {
        assert!(line.split(' ').count() <= 2, "no snapshot parents: {line}");
        let c = line.split(' ').next().unwrap();
        assert_eq!(env.git(&remote, &["ls-tree", "--name-only", c]), "event.json", "no attachments");
        let ev: Value = serde_json::from_str(&env.git(&remote, &["show", &format!("{c}:event.json")])).unwrap();
        assert_ne!(ev["type"], "thinking");
        assert_eq!(ev["session"], id);
        let known = ["format", "seq", "time", "session", "agent", "branch", "type", "changed", "keep"];
        assert!(ev.as_object().unwrap().keys().all(|k| known.contains(&k.as_str())), "{ev}");
        assert_eq!(env.git(&remote, &["log", "-1", "--format=%B", c]), ev["type"].as_str().unwrap());
    }

    // incremental: the next push extends the copy (fast-forward), and rebuilding it gives the same commits
    let mut more = base.clone();
    more["hook_event_name"] = json!("Notification");
    more["message"] = json!("waiting for input");
    env.hook(&a, more);
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "Push it"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    let tip2 = env.git(&remote, &["rev-parse", copy]);
    assert_ne!(tip, tip2);
    env.git(&remote, &["merge-base", "--is-ancestor", &tip, &tip2]);
    env.git(&a, &["update-ref", "-d", &format!("refs/spruce/public/journal/{id}")]);
    env.git(&a, &["update-ref", "-d", &format!("refs/spruce/remotes/origin/journal-meta/{id}")]);
    let v = env.ok(&a, &["push"]);
    assert_eq!(v["journal"]["mode"], "metadata", "{v:#}");
    assert_eq!(env.git(&a, &["rev-parse", &format!("refs/spruce/public/journal/{id}")]), tip2);

    // a teammate reads the copy: which steps there were, and nothing of what was said or done in them
    let b = env.root.join("b");
    env.ok(&env.root, &["clone", remote.to_str().unwrap(), b.to_str().unwrap()]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    assert_eq!(sessions(&env, &b), [id]);
    let v = env.ok(&b, &["journal", "--session", id]);
    let evs = v["events"].as_array().unwrap();
    assert!(evs.iter().any(|e| e["type"] == "prompt") && evs.iter().all(|e| e["summary"] == ""), "{v:#}");
    assert!(evs.iter().all(|e| e["type"] != "thinking"));
    let tool = evs.iter().find(|e| e["type"] == "tool").unwrap()["seq"].as_u64().unwrap().to_string();
    let v = env.ok(&b, &["journal", "show", &tool, "--session", id]);
    assert_eq!((&v["event"]["changed"], &v["event"]["data"]), (&json!(true), &Value::Null));
    let v = env.ok(&b, &["journal", "diff", &tool, "--session", id]);
    assert_eq!(v["diff"], "");
    let st = env.ok(&b, &["journal", "stats"]);
    assert_eq!(st["metadata_only"], 1, "{st:#}");

    // and so does the viewer
    let mut server = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &b, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    struct Reap(u32);
    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = Command::new("kill").arg(self.0.to_string()).status();
        }
    }
    let _reap = Reap(server.id());
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(server.stderr.take().unwrap()), &mut line).unwrap();
    let addr = line.split("http://").nth(1).unwrap().split('/').next().unwrap().to_string();
    let mut s = std::net::TcpStream::connect(&addr).unwrap();
    write!(s, "GET /session/{id} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
    let mut resp = String::new();
    std::io::Read::read_to_string(&mut s, &mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 200"), "{}", &resp[..resp.len().min(200)]);
    assert!(resp.contains(id));
    assert!(!resp.contains("Write the big file") && !resp.contains("private musings"));
    let _ = server.kill();
    let _ = server.wait();
}

#[test]
fn redaction_in_events_and_transcript() {
    let env = Env::new();
    let a = env.root.join("a");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.ok(&a, &["init", "--create-remote", env.root.join("remote.git").to_str().unwrap()]);
    std::fs::create_dir_all(a.join(".git/spruce")).unwrap();
    std::fs::write(a.join(".git/spruce/config.toml"), "[journal]\nredact_patterns = [\"ACME-[0-9]{6}\"]\n").unwrap();

    let secrets = [
        "AKIAIOSFODNN7EXAMPLE",
        "ghp_0123456789abcdefghijABCDEFGHIJ0123",
        "glpat-AbCdEf0123456789xYz-_q",
        "xoxb-123456789012-abcdefghijkl",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
        "hunter22secret",
        "Zm9vYmFyMTIzNDU2",
        "ACME-123456",
        "MIIEpAIBAAKCAQEAsecretkeybody",
    ];
    let output = format!(
        "aws {}\ngh {}\ngl {}\nslack {}\njwt {}\npassword={}\nAuthorization: Bearer {}\nticket {}\n\
         -----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----\n",
        secrets[0], secrets[1], secrets[2], secrets[3], secrets[4], secrets[5], secrets[6], secrets[7], secrets[8]
    );
    let transcript = env.root.join("t.jsonl");
    std::fs::write(
        &transcript,
        json!({ "type": "user", "timestamp": "2026-12-13T09:00:00Z",
                "message": { "role": "user", "content": format!("here you go: {output}") } })
        .to_string()
            + "\n",
    )
    .unwrap();
    let base = json!({ "session_id": "sess-r", "cwd": a, "transcript_path": transcript });
    let hook = |extra: Value| {
        let mut v = base.clone();
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        env.hook(&a, v);
    };
    hook(json!({ "hook_event_name": "PostToolUse", "tool_name": "Bash",
                 "tool_input": { "command": "cat creds" }, "tool_response": { "stdout": output } }));
    hook(json!({ "hook_event_name": "PostToolUse", "tool_name": "Read",
                 "tool_input": { "file_path": "/app/.env" },
                 "tool_response": { "stdout": "PORT=8080\nDATABASE_HOST=db.internal\n" } }));
    hook(json!({ "hook_event_name": "SessionEnd", "reason": "exit" }));

    let r = "refs/spruce/journal/sess-r";
    let mut stored = String::new();
    for c in env.git(&a, &["rev-list", "--first-parent", r]).lines() {
        if env.git(&a, &["ls-tree", "--name-only", c]).lines().any(|f| f == "event.json") {
            stored.push_str(&env.git(&a, &["show", &format!("{c}:event.json")]));
        }
    }
    let tr = env.git(&a, &["show", &format!("{r}:transcript.jsonl")]);
    assert!(tr.contains("here you go"), "the transcript is attached");
    for s in secrets {
        assert!(!stored.contains(s), "{s} leaked into an event:\n{stored}");
        assert!(!tr.contains(s), "{s} leaked into the transcript:\n{tr}");
    }
    assert!(stored.contains("[REDACTED]") && tr.contains("[REDACTED]"));
    // .env contents: every value, even harmless-looking ones
    assert!(!stored.contains("db.internal") && !stored.contains("8080"), "{stored}");

    // a broken extra pattern fails closed: nothing is recorded rather than recorded unredacted
    std::fs::write(a.join(".git/spruce/config.toml"), "[journal]\nredact_patterns = [\"(\"]\n").unwrap();
    let data = json!({ "text": "x" }).to_string();
    let (code, v) = env.spruce(&a, &["journal", "record", "--type", "note", "--session", "sess-r", "--data", &data]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["kind"], "bad_redact_pattern");
}

#[test]
fn prune_spares_kept_sessions() {
    let env = Env::new();
    let a = env.root.join("a");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.ok(&a, &["init", "--local-main"]);
    let data = json!({ "n": 1 }).to_string();
    env.ok(&a, &["journal", "record", "--type", "version", "--session", "s-kept", "--data", &data, "--keep"]);
    // the mark is sticky: a later step without --keep still carries it
    record(&env, &a, "s-kept", "version", "v2");
    record(&env, &a, "s-plain", "prompt", "just a question");

    let v = env.ok(&a, &["journal", "--session", "s-kept"]);
    assert_eq!(v["keep"], true, "{v:#}");
    assert!(v["events"].as_array().unwrap().iter().all(|e| e["keep"] == true), "{v:#}");
    let s = env.ok(&a, &["journal", "sessions"]);
    let keep: Vec<(String, bool)> = s["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["session"].as_str().unwrap().to_string(), r["keep"].as_bool().unwrap()))
        .collect();
    assert!(keep.contains(&("s-kept".into(), true)) && keep.contains(&("s-plain".into(), false)), "{keep:?}");

    let v = env.ok(&a, &["journal", "prune", "--older-than", "0s"]);
    assert_eq!(names(&v, "pruned"), ["s-plain"], "{v:#}");
    assert_eq!(v["kept"][0]["reason"], "marked keep");
    assert_eq!(sessions(&env, &a), ["s-kept"]);

    // a step given as JSON can set it too
    let step = json!({ "session": "s-json", "kind": "version", "summary": "v1", "keep": true }).to_string();
    let f = env.root.join("step.json");
    std::fs::write(&f, step).unwrap();
    env.ok(&a, &["journal", "record", f.to_str().unwrap()]);
    let v = env.ok(&a, &["journal", "prune", "--older-than", "0s", "--dry-run"]);
    assert_eq!(names(&v, "pruned"), Vec::<String>::new(), "{v:#}");
}

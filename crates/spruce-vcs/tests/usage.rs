mod common;
use common::*;
use std::io::Write;

fn line(v: Value) -> String {
    v.to_string() + "\n"
}

fn prompt(ts: &str, branch: &str, text: &str) -> String {
    line(json!({ "type": "user", "timestamp": ts, "gitBranch": branch,
                 "message": { "role": "user", "content": text } }))
}

fn tool_result(ts: &str, branch: &str) -> String {
    line(json!({ "type": "user", "timestamp": ts, "gitBranch": branch,
                 "message": { "role": "user", "content": [ { "type": "tool_result", "content": "ok" } ] } }))
}

fn assistant(ts: &str, branch: &str, id: &str, model: &str, usage: Value) -> String {
    line(json!({ "type": "assistant", "timestamp": ts, "gitBranch": branch,
                 "message": { "id": id, "model": model, "usage": usage,
                              "content": [ { "type": "tool_use", "name": "Write", "input": {} } ] } }))
}

fn append(path: &Path, text: &str) {
    std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn group<'a>(v: &'a Value, list: &str, key: &str, name: &str) -> &'a Value {
    v[list].as_array().unwrap().iter().find(|g| g[key] == name).unwrap_or_else(|| panic!("no {name} in {v:#}"))
}

#[test]
fn usage_totals_dedupe_branches_cost_and_resync() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.ok(&a, &["init", "--create-remote", env.root.join("remote.git").to_str().unwrap()]);
    env.ok(&a, &["start", "--name", "feature-x", "Feature X"]);
    env.ok(&a, &["switch", "--detach"]);

    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let t = now.as_str();
    let tr = env.root.join("s1.jsonl");
    // turn 1: typed on main (detached), the branch starts mid-turn
    std::fs::write(
        &tr,
        prompt(t, "HEAD", "Add feature X")
            + &assistant(t, "HEAD", "msg_1", "claude-opus-5-5",
                json!({ "input_tokens": 100_000, "output_tokens": 10_000, "cache_creation_input_tokens": 1_000_000 }))
            // the same message, next content block: repeated usage must not be counted twice
            + &assistant(t, "HEAD", "msg_1", "claude-opus-5-5",
                json!({ "input_tokens": 100_000, "output_tokens": 10_000, "cache_creation_input_tokens": 1_000_000 }))
            + &tool_result(t, "feature-x"),
    )
    .unwrap();
    env.ok(&a, &["journal", "record", "--session", "s1", "--type", "note", "--no-snapshot"]);
    let (code, _) = env.spruce(&a, &["agent", "flush", "--session", "s1", "--transcript", tr.to_str().unwrap()]);
    assert_eq!(code, 0);
    // the message continues after the flush with a larger output count; then a second model; then turn 2 on main
    append(
        &tr,
        &(assistant(
            t,
            "feature-x",
            "msg_1",
            "claude-opus-5-5",
            json!({ "input_tokens": 100_000, "output_tokens": 50_000, "cache_creation_input_tokens": 1_000_000 }),
        ) + &assistant(
            t,
            "feature-x",
            "msg_2",
            "claude-sonnet-5-5",
            json!({ "input_tokens": 10_000, "output_tokens": 20_000, "cache_read_input_tokens": 2_000_000,
                        "cache_creation_input_tokens": 400_000,
                        "cache_creation": { "ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 400_000 } }),
        ) + &prompt(t, "HEAD", "What else is there?")
            + &assistant(
                t,
                "HEAD",
                "msg_3",
                "claude-opus-5-5",
                json!({ "input_tokens": 5_000, "output_tokens": 5_000 }),
            )
            + &assistant(
                t,
                "HEAD",
                "msg_4",
                "claude-3-5-sonnet-20241022",
                json!({ "input_tokens": 1_000, "output_tokens": 1_000 }),
            )
            + &assistant(t, "HEAD", "msg_5", "<synthetic>", json!({ "input_tokens": 0, "output_tokens": 0 }))),
    );
    env.spruce(&a, &["agent", "flush", "--session", "s1", "--transcript", tr.to_str().unwrap()]);

    let v = env.ok(&a, &["usage"]);
    assert_eq!(v["cost_is_estimate"], true);
    let tot = &v["total"];
    assert_eq!(tot["input"], 116_000, "{v:#}");
    assert_eq!(tot["output"], 76_000, "deduped by message id: {v:#}");
    assert_eq!(tot["cache_write"], 1_000_000);
    assert_eq!(tot["cache_write_1h"], 400_000);
    assert_eq!(tot["cache_read"], 2_000_000);
    assert_eq!(tot["requests"], 4);
    // opus 5.5: 0.1M×$4 + 0.05M×$20 + 1M×$5 = 6.40; sonnet 5.5: 0.01M×$2 + 0.02M×$10 + 0.4M×$4 (1h) + 2M×$0.10 = 2.02;
    // opus turn 2: 0.005M×$4 + 0.005M×$20 = 0.12; claude-3-5-sonnet has no built-in price
    assert!(close(tot["cost_usd"].as_f64().unwrap(), 8.54), "{tot}");
    assert_eq!(tot["unpriced_tokens"], 2_000);
    assert_eq!(v["unpriced_models"], json!(["claude-3-5-sonnet-20241022"]));

    // per-branch split: the whole first turn belongs to feature-x, the second to no branch
    let fx = group(&v, "by_branch", "branch", "feature-x");
    assert!(close(fx["cost_usd"].as_f64().unwrap(), 8.42), "{fx}");
    assert_eq!(fx["requests"], 2);
    let none = group(&v, "by_branch", "branch", "(no branch)");
    assert_eq!(none["input"], 6_000);
    let opus = group(&v, "by_model", "model", "claude-opus-5-5");
    assert_eq!(opus["output"], 55_000);
    assert!(close(opus["cost_usd"].as_f64().unwrap(), 6.52));

    let v = env.ok(&a, &["usage", "--branch", "feature-x"]);
    assert_eq!(v["total"]["requests"], 2);
    assert!(close(v["total"]["cost_usd"].as_f64().unwrap(), 8.42));
    let v = env.ok(&a, &["usage", "--session", "s1", "--since", "7d"]);
    assert_eq!(v["total"]["requests"], 4);

    // the journal stays compact: one usage event per flush
    let v = env.ok(&a, &["journal", "list", "--session", "s1"]);
    let kinds: Vec<&str> = v["events"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == "usage").count(), 2, "{kinds:?}");

    // resync recounts from scratch and finds nothing to change
    let v = env.ok(&a, &["journal", "resync", "--session", "s1"]);
    assert_eq!(v["added"], 0, "{v:#}");
    assert_eq!(env.ok(&a, &["usage"])["total"]["requests"], 4);

    // a subagent transcript is counted whole, once, under its own stream
    let sub = env.root.join("agent-1.jsonl");
    std::fs::write(
        &sub,
        line(json!({ "type": "user", "isSidechain": true, "timestamp": t, "gitBranch": "feature-x",
                     "message": { "role": "user", "content": "explore" } }))
            + &assistant(
                t,
                "feature-x",
                "msg_s1",
                "claude-haiku-5-5",
                json!({ "input_tokens": 50_000, "output_tokens": 1_000_000 }),
            ),
    )
    .unwrap();
    let hook = json!({ "hook_event_name": "SubagentStop", "session_id": "s1", "cwd": a,
                       "agent_transcript_path": sub });
    env.hook(&a, hook.clone());
    env.hook(&a, hook);
    let v = env.ok(&a, &["usage", "--branch", "feature-x"]);
    let haiku = group(&v, "by_model", "model", "claude-haiku-5-5");
    assert_eq!(haiku["requests"], 1, "counted once: {v:#}");
    assert!(close(haiku["cost_usd"].as_f64().unwrap(), 0.505), "{haiku}");
    let v = env.ok(&a, &["journal", "resync", "--session", "s1"]);
    assert_eq!(v["added"], 0, "{v:#}");

    // backfill: a session imported before usage was counted gets it from resync, once
    let old = env.root.join("s2.jsonl");
    let ts = "2020-01-01T10:00:00Z";
    std::fs::write(
        &old,
        prompt(ts, "HEAD", "Old task")
            + &assistant(
                ts,
                "HEAD",
                "msg_o",
                "claude-opus-4-5-20251101",
                json!({ "input_tokens": 1_000_000, "output_tokens": 0, "cache_read_input_tokens": 1_000_000 }),
            ),
    )
    .unwrap();
    env.ok(&a, &["journal", "record", "--session", "s2", "--type", "note", "--no-snapshot"]);
    let v = env.ok(&a, &["journal", "resync", "--session", "s2", "--transcript", old.to_str().unwrap()]);
    assert_eq!(v["added"], 2, "prompt + usage: {v:#}");
    let v = env.ok(&a, &["journal", "resync", "--all"]);
    assert_eq!(v["added"], 0, "{v:#}");
    let v = env.ok(&a, &["usage", "--session", "s2"]);
    assert!(close(v["total"]["cost_usd"].as_f64().unwrap(), 5.5), "opus 4.5: $5 + 1M cache reads × $0.50: {v:#}");
    let v = env.ok(&a, &["usage", "--since", "7d"]);
    assert!(v["by_session"].as_array().unwrap().iter().all(|s| s["session"] != "s2"), "{v:#}");

    // config overrides: change a known model, price an unknown one
    let cfg = a.join(".spruce/config.toml");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str(
        "\n[pricing.\"claude-opus-5-5\"]\ninput = 1.0\n\n[pricing.\"claude-3-5-sonnet\"]\ninput = 3.0\noutput = 15.0\n",
    );
    std::fs::write(&cfg, text).unwrap();
    let v = env.ok(&a, &["usage", "--session", "s1"]);
    let opus = group(&v, "by_model", "model", "claude-opus-5-5");
    // input at $1 instead of $4; output and cache writes keep the built-in price
    assert!(close(opus["cost_usd"].as_f64().unwrap(), 0.105 + 1.1 + 5.0), "{opus}");
    let old = group(&v, "by_model", "model", "claude-3-5-sonnet-20241022");
    assert!(close(old["cost_usd"].as_f64().unwrap(), 0.003 + 0.015), "{old}");
    assert_eq!(v["unpriced_models"], json!([]));

    // human output labels the cost as an estimate
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["usage"]).output().unwrap();
    let human = String::from_utf8_lossy(&out.stdout);
    assert!(human.contains("estimate") && human.contains("by branch") && human.contains("feature-x"), "{human}");

    // ---- viewer ----
    let mut server = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(server.stderr.take().unwrap()), &mut first).unwrap();
    let addr = first.split("http://").nth(1).unwrap().split('/').next().unwrap().to_string();
    let get = |path: &str| -> String {
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut resp = String::new();
        std::io::Read::read_to_string(&mut s, &mut resp).unwrap();
        resp
    };
    let pages = [
        ("/", "Usage · last 7 days"),
        ("/", "claude-sonnet-5-5"),
        ("/session/s1", "estimated cost"),
        ("/session/s1", "claude-haiku-5-5"),
        ("/branch/feature-x", "claude-sonnet-5-5"),
        ("/usage", "By session"),
        ("/usage?since=7d", "feature-x"),
        ("/usage?branch=feature-x", "claude-haiku-5-5"),
    ];
    let mut failed = vec![];
    for (path, needle) in pages {
        let resp = get(path);
        if !resp.starts_with("HTTP/1.1 200") || !resp.contains(needle) {
            failed.push(format!("{path}: no {needle:?}"));
        }
    }
    let _ = server.kill();
    let _ = server.wait();
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn turns_without_a_branch_in_the_transcript_take_the_journals_branch() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.ok(&a, &["init", "--create-remote", env.root.join("remote.git").to_str().unwrap()]);
    env.ok(&a, &["start", "--name", "wt-task", "Worktree task"]);
    let t1 = "2026-12-14T10:00:00Z";
    let t2 = "2026-12-14T10:05:00Z";
    // the journal saw work on wt-task during the first turn (a step recorded between the two prompts)
    let step = json!({ "session": "s9", "kind": "tool", "summary": "edit", "time": "2026-12-14T10:01:00Z" });
    env.spruce_in(&a, &["journal", "record", "-"], Some(&step.to_string()));
    env.ok(&a, &["switch", "--detach"]);
    let tr = env.root.join("s9.jsonl");
    std::fs::write(
        &tr,
        prompt(t1, "HEAD", "Do the task")
            + &assistant(t1, "HEAD", "m1", "claude-opus-5-5", json!({ "input_tokens": 1_000, "output_tokens": 100 }))
            + &prompt(t2, "HEAD", "And a question")
            + &assistant(t2, "HEAD", "m2", "claude-opus-5-5", json!({ "input_tokens": 2_000, "output_tokens": 200 })),
    )
    .unwrap();
    env.ok(&a, &["journal", "resync", "--session", "s9", "--transcript", tr.to_str().unwrap()]);
    let v = env.ok(&a, &["usage", "--session", "s9"]);
    assert_eq!(group(&v, "by_branch", "branch", "wt-task")["input"], 1_000, "{v:#}");
    assert_eq!(group(&v, "by_branch", "branch", "(no branch)")["input"], 2_000, "{v:#}");
}

#[test]
fn a_counter_that_is_not_reported_is_unknown_and_a_zero_is_a_zero() {
    let env = Env::new();
    let a = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let t = "2026-12-20T10:00:00Z";
    let whole = json!({ "input_tokens": 1_000_000, "output_tokens": 0, "cache_creation_input_tokens": 0,
                        "cache_read_input_tokens": 0 });
    let count = |session: &str, lines: String| {
        let tr = env.root.join(format!("{session}.jsonl"));
        std::fs::write(&tr, prompt(t, "HEAD", "Go") + &lines).unwrap();
        env.ok(&a, &["journal", "record", "--session", session, "--type", "note", "--no-snapshot"]);
        env.ok(&a, &["journal", "resync", "--session", session, "--transcript", tr.to_str().unwrap()]);
    };
    count("zero", assistant(t, "HEAD", "m1", "claude-opus-5-5", whole.clone()));
    count("part", assistant(t, "HEAD", "m2", "claude-opus-5-5", json!({ "input_tokens": 1_000_000 })));
    count("price", assistant(t, "HEAD", "m3", "nobody-knows", whole));
    let v = env.ok(&a, &["usage"]);
    let of = |name: &str| {
        let g = group(&v, "by_session", "session", name);
        json!([g["output"], g["tokens_status"], g["cost_usd"], g["cost_status"], g["missing_counters"]])
    };
    assert_eq!(of("zero"), json!([0, "complete", 4.0, "complete", null]), "{v:#}");
    assert_eq!(of("part"), json!([null, "partial", 4.0, "partial", ["output"]]), "{v:#}");
    assert_eq!(of("price"), json!([0, "complete", 0.0, "unknown", null]), "{v:#}");
    let total = &v["total"];
    assert_eq!(
        (&total["output"], &total["tokens_status"], &total["cost_status"]),
        (&json!(0), &json!("partial"), &json!("partial"))
    );
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["usage", "--session", "price"]).output().unwrap();
    let human = String::from_utf8_lossy(&out.stdout);
    assert!(human.contains("unpriced") && !human.contains("$0.00"), "{human}");
}

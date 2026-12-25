//! The `--json` output of `status`, `branch list`, `journal`, `log`, `why` and `doctor` is an interface: fields are only ever
//! added. This test records the shape of each (keys and value types, arrays collapsed to their element) in
//! `tests/snapshots/json-shapes.json` and checks that `docs/json.md` names every field.
//! After adding a field on purpose: `SPRUCE_UPDATE_SNAPSHOTS=1 cargo test --test json_shapes`, then document it.

mod common;
#[path = "common/hub.rs"]
#[allow(dead_code)]
mod hub;
#[path = "doctor/world.rs"]
mod world;
use common::*;
use std::collections::BTreeMap;

/// A value's shape: objects map keys to shapes, arrays become `[shape]` (the union of their elements' shapes),
/// scalars their type name; a key that is sometimes null has type `T|null`.
fn shape(v: &Value) -> Value {
    match v {
        // a journal event's `data` is free-form, per event type
        Value::Object(m) => Value::Object(
            m.iter().map(|(k, v)| (k.clone(), if k == "data" { json!("object") } else { shape(v) })).collect(),
        ),
        Value::Array(a) => match a.iter().map(shape).reduce(merge) {
            Some(s) => json!([s]),
            None => json!([]),
        },
        Value::String(_) => json!("string"),
        Value::Number(_) => json!("number"),
        Value::Bool(_) => json!("bool"),
        Value::Null => json!("null"),
    }
}

fn merge(a: Value, b: Value) -> Value {
    match (a, b) {
        (Value::Object(mut x), Value::Object(y)) => {
            for (k, v) in y {
                let merged = match x.remove(&k) {
                    Some(old) => merge(old, v),
                    None => v,
                };
                x.insert(k, merged);
            }
            Value::Object(x)
        }
        (Value::Array(x), Value::Array(y)) => match (x.into_iter().next(), y.into_iter().next()) {
            (Some(p), Some(q)) => json!([merge(p, q)]),
            (Some(p), None) | (None, Some(p)) => json!([p]),
            (None, None) => json!([]),
        },
        (Value::String(x), Value::String(y)) => {
            let mut t: Vec<&str> = x.split('|').chain(y.split('|')).collect();
            t.sort();
            t.dedup();
            json!(t.join("|"))
        }
        (Value::String(s), other) | (other, Value::String(s)) if s == "null" => other,
        (a, _) => a,
    }
}

/// Keys sorted at every level, for a stable snapshot file.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let b: BTreeMap<&String, Value> = m.iter().map(|(k, v)| (k, sorted(v))).collect();
            serde_json::to_value(b).unwrap()
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        v => v.clone(),
    }
}

/// Every key path in a shape, e.g. `tasks[].prompts[].text`.
fn keys(prefix: &str, s: &Value, out: &mut Vec<String>) {
    match s {
        Value::Object(m) => {
            for (k, v) in m {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                out.push(p.clone());
                keys(&p, v, out);
            }
        }
        Value::Array(a) => {
            if let Some(e) = a.first() {
                keys(&format!("{prefix}[]"), e, out);
            }
        }
        _ => {}
    }
}

/// `doctor` on a machine made up for it: healthy, with a journal on a remote others may read, and with a repair, a
/// tracked secret, a lost step, and a remote and a merge driver that do not work.
fn doctor() -> Value {
    let mut w = world::World::new().with_agents();
    let healthy = shape(&w.doctor().json);
    w.git(&w.app, &["push", "-q", "origin", "HEAD:refs/spruce/journal/s1"]);
    let healthy = merge(healthy, shape(&w.doctor().json));
    w.ok(&w.app, &["agent", "install", "claude", "--global"]);
    std::fs::write(w.home.join(".claude/skills/spruce/SKILL.md"), world::OLD).unwrap();
    std::fs::write(w.app.join(".env"), "A=1\n").unwrap();
    w.git(&w.app, &["add", "-f", ".env"]);
    w.git(&w.app, &["remote", "set-url", "origin", "https://github.com/o/r.git"]);
    w.git(&w.app, &["config", "merge.spruce-lock.driver", "mine %A"]);
    w.git(&w.app, &["config", "merge.spruce-code.driver", "'/no/spruce' merge-driver code %O %A %B %P"]);
    let git = w.bin.join("git").canonicalize().unwrap();
    let offline = "echo 'Could not resolve host: github.com' >&2; exit 128";
    let real = format!("exec '{}' \"$@\"", git.display());
    w.fake("git", &format!("case \" $* \" in *' ls-remote '*) {offline};; esac\n{real}"));
    w.fake("gh", "echo '{\"visibility\": \"public\", \"private\": false}'");
    w.set("SPRUCE_TEST_JOURNAL", "queue=enospc;publish=enospc");
    w.spruce(&w.app, &["journal", "record", "--session", "s1", "--type", "note", "--no-snapshot"]);
    w.env.clear();
    let r = w.fix();
    assert_eq!(r.code, 1, "{:#}", r.json);
    merge(healthy, shape(&r.json))
}

/// `status`, a refused merge, a preview and a landing where `.spruce/owners` protects a file: one owner approves what
/// lands, another approved an older version of it.
fn owners() -> Vec<(String, Value)> {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["start", "--name", "rules", "Rules"]);
    std::fs::create_dir_all(dir.join(".spruce")).unwrap();
    std::fs::write(dir.join(".spruce/owners"), "/a ann@example.com t@example.com approvals=2\n").unwrap();
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["merge", "rules"]);
    env.ok(&dir, &["start", "--name", "t1", "Task"]);
    let approve = |email: &str| {
        let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["review", "t1", "--approve"]);
        c.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "user.email").env("GIT_CONFIG_VALUE_0", email);
        assert!(c.output().unwrap().status.success());
    };
    std::fs::write(dir.join("a"), "1\n").unwrap();
    env.ok(&dir, &["finish"]);
    approve("ann@example.com");
    std::fs::write(dir.join("a"), "2\n").unwrap();
    env.ok(&dir, &["finish"]);
    approve("t@example.com");
    let mut found = vec![("status with owners".to_string(), shape(&env.ok(&dir, &["status"])))];
    let (code, v) = env.spruce(&dir, &["merge", "t1"]);
    assert_eq!(code, 9, "{v:#}");
    found.push(("merge refused".into(), shape(&v)));
    approve("ann@example.com");
    found.push(("merge --dry-run".into(), shape(&env.ok(&dir, &["merge", "t1", "--dry-run"]))));
    found.push(("merge".into(), shape(&env.ok(&dir, &["merge", "t1"]))));
    found
}

/// What an agent's landings add: `status` of its task, a preview, a landing, a stack, and what is told of them later.
fn agent_landings() -> Vec<(String, Value)> {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["start", "--name", "people", "People"]);
    let people = "[[people]]\nname = \"Ann\"\nemail = \"t@example.com\"\n\n[[people]]\nname = \"Claude\"\n\
                  email = \"claude@agents.example\"\nrole = \"agent\"\non_behalf_of = \"t@example.com\"\n\n\
                  [[people]]\nname = \"Codex\"\nemail = \"codex@agents.example\"\nrole = \"agent\"\n";
    std::fs::write(dir.join(".spruce/people.toml"), people).unwrap();
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["merge", "people"]);
    let task = |name: &str, args: &[&str]| {
        env.ok(&dir, &[&["start", "--name", name, "Task"], args].concat());
        std::fs::write(dir.join(name), "1\n").unwrap();
        env.ok(&dir, &["finish"]);
    };
    let agent = ["--agent", "claude@agents.example"];
    task("t1", &[]);
    let mut found = vec![];
    let mut take = |name: &str, args: &[&str]| found.push((format!("{name} by an agent"), shape(&env.ok(&dir, args))));
    take("status", &["status"]);
    take("merge --dry-run", &[&["merge", "t1", "--dry-run"], &agent[..]].concat());
    take("merge", &[&["merge", "t1"], &agent[..]].concat());
    take("branch show", &["branch", "show", "t1"]);
    task("t2", &[]);
    task("t3", &["--on", "t2"]);
    take("merge --stack", &[&["merge", "t3", "--stack"], &agent[..]].concat());
    take("log", &["log"]);
    take("verify", &["verify"]);
    found
}

/// `review`, `status`, a refused landing and `branch wait` with threads on lines: one open, one that waits for a fix, one
/// answered and resolved, one whose lines are gone.
fn threads() -> Vec<(String, Value)> {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["start", "--name", "t1", "Task"]);
    std::fs::write(dir.join("a"), "1\n2\n3\n").unwrap();
    env.ok(&dir, &["finish"]);
    let new = |at: &str| env.ok(&dir, &["review", "--at", at, "--comment", "Why?"]);
    let made = shape(&new("a:1-2"));
    let done = new("a:2")["thread"]["id"].as_str().unwrap().to_string();
    env.ok(&dir, &["review", "--reply", &done, "--comment", "Because"]);
    env.ok(&dir, &["review", "--resolve", &done]);
    let before = env.ok(&dir, &["branch", "wait", "--for", "all", "--from=-.-.-", "--timeout", "5"]);
    let fix = env.ok(&dir, &["review", "--at", "a:3", "--request-fix", "--comment", "Not so"]);
    let wait = ["branch", "wait", "--for", "review", "--from", before["state"].as_str().unwrap(), "--timeout", "5"];
    let mut found = vec![("branch wait with threads".to_string(), shape(&env.ok(&dir, &wait)))];
    std::fs::write(dir.join("a"), "1\n2\n4\n").unwrap();
    env.ok(&dir, &["finish"]);
    let (code, v) = env.spruce(&dir, &["merge", "t1"]);
    assert_eq!((code, &v["blockers"][0]["threads"][0]), (9, &fix["thread"]["id"]), "{v:#}");
    found.push(("merge refused by a thread".into(), shape(&v)));
    found.push(("status with threads".into(), shape(&env.ok(&dir, &["status"]))));
    found.push(("review".into(), shape(&env.ok(&dir, &["review"]))));
    found.push(("review of lines".into(), merge(made, shape(&fix))));
    found
}

/// A landing refused for checks: one that failed, one that is missing; and a run that is recorded as one.
fn required_checks() -> Vec<(String, Value)> {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["start", "--name", "t1", "Task"]);
    std::fs::write(dir.join("a"), "1\n").unwrap();
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["check", "record", "lint", "--outcome", "failure"]);
    std::fs::write(dir.join(".git/spruce/config.toml"), "[merge]\nrequired_checks = [\"test\", \"lint\"]\n").unwrap();
    let (code, v) = env.spruce(&dir, &["merge", "t1"]);
    assert_eq!(code, 9, "{v:#}");
    let of = |i: usize| (&v["blockers"][i]["kind"], &v["blockers"][i]["checks"]);
    assert_eq!(of(0), (&json!("missing_checks"), &json!(["test"])), "{v:#}");
    assert_eq!(of(1), (&json!("failed_checks"), &json!(["lint"])), "{v:#}");
    let run = env.ok(&dir, &["run", "--check", "test", "--", "true"]);
    assert_eq!((&run["check"]["outcome"], &run["check"]["shared"]), (&json!("success"), &json!(false)), "{run:#}");
    vec![("merge refused by checks".into(), shape(&v)), ("run --check".into(), shape(&run))]
}

/// What becomes of the pull request of a landing: GitHub is down, asked again, a stack, an undo.
fn completions() -> Vec<(String, Value)> {
    let env = Env::new();
    let dir = env.root.join("app");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    env.ok(&dir, &["init", "--create-remote", env.root.join("remote.git").to_str().unwrap()]);
    std::fs::write(dir.join(".git/spruce/config.toml"), "[pr]\ndelete_branch_after_merge = true\n").unwrap();
    let hub = hub::Hub::new(&env.root);
    let run = |args: &[&str]| {
        let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &[&["--json"], args].concat());
        let out = c.env("SPRUCE_GH", hub::Hub::program()).env("FAKE_GH_DIR", &hub.dir).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stdout));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let adopt = |n: u64| {
        env.git(&dir, &["switch", "-q", "--detach", "origin/main"]);
        env.git(&dir, &["commit", "-q", "--allow-empty", "-m", "change"]);
        let sha = env.git(&dir, &["rev-parse", "HEAD"]);
        env.git(&dir, &["push", "-q", "origin", &format!("HEAD:refs/pull/{n}/head")]);
        hub.open_pr(n, "contrib/n", "greet", &sha);
        run(&["pr", "adopt", &n.to_string()]);
        run(&["switch", &format!("pr-{n}")]);
        std::fs::write(dir.join(format!("{n}.txt")), "1\n").unwrap();
        run(&["finish"]);
    };
    adopt(7);
    hub.fault("*", "before", 99, "error connecting to api.github.com");
    let down = shape(&run(&["merge", "pr-7"]));
    hub.heal();
    let v = run(&["pr", "sync", "pr-7"]);
    assert_eq!(v["synced"]["pr_completion"][0]["state"], "closed", "{v:#}");
    let mut found = vec![("merge with a pull request".to_string(), down), ("pr sync".into(), shape(&v))];
    adopt(8);
    found.push(("merge --stack with a pull request".into(), shape(&run(&["merge", "--stack", "pr-8"]))));
    found.push(("op undo".into(), shape(&run(&["op", "undo"]))));
    found
}

/// `verify` where the policy asks for a signature: a landing that changes the policy, a commit signed with the lander's key.
fn signed() -> Vec<(String, Value)> {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let made = env.cmd("ssh-keygen", &env.root, &["-q", "-t", "ed25519", "-N", "", "-f", "key"]).status().unwrap();
    assert!(made.success());
    let print = env.cmd("ssh-keygen", &env.root, &["-l", "-f", "key.pub"]).output().unwrap().stdout;
    let print = String::from_utf8(print).unwrap().split(' ').nth(1).unwrap().to_string();
    let me = format!("[[people]]\nname = \"Tester\"\nemail = \"t@example.com\"\nsigning_key = \"{print}\"\n");
    env.ok(&dir, &["start", "--name", "people", "Policy"]);
    std::fs::write(dir.join(".spruce/people.toml"), me).unwrap();
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["merge", "people"]);
    env.git(&dir, &["switch", "-q", "main"]);
    let key = format!("user.signingkey={}", env.root.join("key").display());
    env.git(&dir, &["-c", "gpg.format=ssh", "-c", &key, "commit", "-q", "-S", "--allow-empty", "-m", "Signed"]);
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, &v["landings"][0]["signature"]["status"]), (1, &json!("verified")), "{v:#}");
    vec![("verify with signatures".into(), shape(&v))]
}

#[test]
fn json_shapes_are_stable_and_documented() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["agent", "install", "claude"]);
    let transcript = env.root.join("t.jsonl");
    std::fs::write(&transcript, "").unwrap();
    let ev = |extra: Value| {
        let mut v = json!({ "session_id": "s1", "cwd": dir, "transcript_path": transcript });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        env.hook(&dir, v);
    };
    ev(json!({ "hook_event_name": "SessionStart", "source": "startup" }));
    ev(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Add a hello file" }));
    std::fs::write(dir.join("hello.txt"), "hello\n").unwrap();
    ev(json!({ "hook_event_name": "PostToolUse", "tool_name": "Write",
               "tool_input": { "file_path": "hello.txt", "content": "hello\n" }, "tool_response": { "success": true } }));
    ev(json!({ "hook_event_name": "Stop" }));
    std::fs::write(dir.join("wip.txt"), "x").unwrap();

    let mut got: BTreeMap<String, Value> = BTreeMap::new();
    let mut take = |name: &str, args: &[&str]| {
        got.insert(name.into(), shape(&env.ok(&dir, args)));
    };
    take("status", &["status"]);
    // a step that is lost, one that waits, and one that is recorded (the one that waits goes first)
    let mut steps = vec![];
    for faults in ["queue=enospc;publish=enospc", "publish=enospc", ""] {
        let args = ["--json", "journal", "record", "--session", "s1", "--type", "note", "--no-snapshot"];
        let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &args);
        let o = c.env("SPRUCE_TEST_JOURNAL", faults).output().unwrap();
        steps.push(shape(&serde_json::from_slice(&o.stdout).unwrap()));
    }
    take("journal sources", &["journal", "sources"]);
    take("journal list", &["journal", "list", "--session", "s1"]);
    take("journal sessions", &["journal", "sessions"]);
    take("journal show", &["journal", "show", "--session", "s1", "3"]);
    std::fs::remove_file(dir.join("wip.txt")).unwrap();
    let branch = env.ok(&dir, &["status"])["branch"].as_str().unwrap().to_string();
    // checks: one that failed and then passed, one that failed, one missing, one of another commit
    let personal = dir.join(".git/spruce/config.toml");
    let before = std::fs::read_to_string(&personal).ok();
    let asked = before.clone().unwrap_or_default() + "\n[merge]\nrequired_checks = [\"test\", \"lint\", \"docs\"]\n";
    std::fs::write(&personal, asked).unwrap();
    let record = |name: &str, outcome: &str, more: &[&str]| {
        env.ok(&dir, &[&["check", "record", name, "--outcome", outcome][..], more].concat())
    };
    record("docs", "success", &["--commit", "HEAD~1"]);
    record("test", "failure", &[]);
    record("test", "success", &["--link", "https://ci.example/7"]);
    take("check record", &["check", "record", "lint", "--outcome", "failure", "--output", "boom"]);
    take("status with checks", &["status"]);
    take("branch show", &["branch", "show"]);
    take("branch list with checks", &["branch", "list", "--all"]);
    let checks = env.ok(&dir, &["status"])["checks"].clone();
    assert_eq!(checks["required"], json!(["test", "lint", "docs"]), "{checks:#}");
    assert_eq!(
        (&checks["missing"], &checks["failed"], &checks["error"]),
        (&json!(["docs"]), &json!(["lint"]), &Value::Null)
    );
    assert_eq!(
        (&checks["stale"][0]["name"], &checks["head"]),
        (&json!("docs"), &json!(env.git(&dir, &["rev-parse", "HEAD"])))
    );
    let outcomes: Vec<&Value> = checks["history"].as_array().unwrap().iter().map(|c| &c["outcome"]).collect();
    assert_eq!(outcomes, ["failure", "success", "failure", "success"], "{checks:#}");
    match before {
        Some(text) => std::fs::write(&personal, text).unwrap(),
        None => std::fs::remove_file(&personal).unwrap(),
    }
    env.ok(&dir, &["finish", "--desc", "Hello file"]);
    take("branch list", &["branch", "list", "--all"]);
    env.ok(&dir, &["merge", &branch]);
    // a second, open branch so that the list has both kinds
    env.ok(&dir, &["start", "--name", "second", "second"]);
    take("branch list", &["branch", "list", "--all"]);
    take("log", &["log"]);
    take("why", &["why", "hello.txt"]);
    take("why line", &["why", "hello.txt:1"]);
    env.ok(&dir, &["mark", "create", "prod", "--at", "main~1", "--paths", "src"]);
    env.ok(&dir, &["mark", "move", "prod"]);
    env.ok(&dir, &["mark", "log", "prod", "deployed"]);
    env.ok(&dir, &["mark", "pause", "prod", "--reason", "freeze"]);
    take("mark list", &["mark", "list"]);
    take("mark show", &["mark", "show", "prod"]);
    take("verify", &["verify"]);
    take("op log", &["op", "log"]);
    // tokens with and without all their counters and a price, and a session that has none
    let reply = |id: &str, model: &str, usage: Value| {
        json!({ "type": "assistant", "timestamp": "2026-12-20T10:00:00Z",
                "message": { "id": id, "model": model, "content": [], "usage": usage } })
        .to_string()
            + "\n"
    };
    let whole = json!({ "input_tokens": 1000, "output_tokens": 100, "cache_creation_input_tokens": 0,
                        "cache_read_input_tokens": 0 });
    let text = reply("m1", "claude-opus-5-5", whole) + &reply("m2", "some-model", json!({ "input_tokens": 1000 }));
    std::fs::write(&transcript, text).unwrap();
    env.hook(&dir, json!({ "session_id": "s2", "cwd": dir, "hook_event_name": "UserPromptSubmit", "prompt": "Hm" }));
    env.hook(
        &dir,
        json!({ "session_id": "s2", "cwd": dir, "hook_event_name": "Stop", "last_assistant_message": "Hm" }),
    );
    take("journal resync", &["journal", "resync", "--session", "s1"]);
    take("journal resync all", &["journal", "resync", "--all"]);
    take("usage", &["usage"]);
    // a check that finds a file and a message in the history and a file in a journal elsewhere, and misses another there
    let secret = format!("gh{}_{}", 'p', "Zt8Qw2".repeat(6));
    std::fs::write(dir.join("bad.txt"), &secret).unwrap();
    // and a file whose name the project lets through
    let config = std::fs::read_to_string(dir.join(".spruce/config.toml")).unwrap();
    let rule = "[paths]\nrules = [\"source /release.env\"]";
    std::fs::write(dir.join(".spruce/config.toml"), config.replace("[paths]\nrules = []", rule)).unwrap();
    std::fs::write(dir.join("release.env"), "VERSION=1\n").unwrap();
    env.ok(&dir, &["commit"]);
    env.git(&dir, &["commit", "-q", "--allow-empty", "-m", &secret]);
    std::fs::write(dir.join(".git/spruce/config.toml"), "[journal]\nmode = \"local\"\n").unwrap();
    std::fs::write(dir.join("lost.txt"), "lost\n").unwrap();
    env.ok(&dir, &["journal", "record", "--type", "note", "--session", "s9"]);
    let id = env.git(&dir, &["hash-object", "lost.txt"]);
    std::fs::remove_file(dir.join(".git/spruce/journal-local/files").join(&id[..2]).join(&id[2..])).unwrap();
    let (code, v) = env.spruce(&dir, &["safe", "check", "--history"]);
    assert_eq!(code, 8, "{v:#}");
    got.insert("safe check".into(), shape(&v));
    // who can read what is published: a repository nobody knows
    let (code, v) = env.spruce(&env.root, &["setup", "other", "--create-remote", "unknown.git"]);
    assert_eq!(code, 0, "{v:#}");
    got.insert("publication".into(), shape(&v["publication"]));
    got.insert("doctor".into(), doctor());
    // a push that would send a branch, its record and a journal
    let sent = env.root.join("sent");
    std::fs::create_dir(&sent).unwrap();
    let origin = env.root.join("sent.git");
    env.ok(&sent, &["init", "--create-remote", origin.to_str().unwrap()]);
    env.ok(&sent, &["start", "--name", "t1", "Task"]);
    std::fs::write(sent.join("a.txt"), "a").unwrap();
    env.ok(&sent, &["journal", "record", "--type", "note", "--session", "s1", "--data", r#"{"text":"x"}"#]);
    got.insert("push --dry-run".into(), shape(&env.ok(&sent, &["push", "--dry-run"])));
    got.insert("finish --dry-run".into(), shape(&env.ok(&sent, &["finish", "--desc", "Done", "--dry-run"])));
    env.ok(&sent, &["finish", "--desc", "Done"]);
    got.insert("merge --dry-run".into(), shape(&env.ok(&sent, &["merge", "t1", "--dry-run"])));
    got.extend(owners());
    got.extend(threads());
    got.extend(required_checks());
    got.extend(agent_landings());
    got.extend(signed());
    got.extend(completions());
    got.insert("journal record".into(), steps.into_iter().reduce(merge).unwrap());
    // a command's shape is the union over the runs above
    let mut merged: BTreeMap<String, Value> = BTreeMap::new();
    for (k, v) in got {
        let m = match merged.remove(&k) {
            Some(old) => merge(old, v),
            None => v,
        };
        merged.insert(k, m);
    }
    let got = serde_json::to_string_pretty(&sorted(&serde_json::to_value(&merged).unwrap())).unwrap() + "\n";

    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/json-shapes.json");
    if std::env::var_os("SPRUCE_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&file, &got).unwrap();
    }
    let want = std::fs::read_to_string(&file).unwrap_or_default();
    let (w, g): (Value, Value) =
        (serde_json::from_str(&want).unwrap_or(Value::Null), serde_json::from_str(&got).unwrap());
    // nothing documented may disappear or change type
    let mut wk = vec![];
    keys("", &w, &mut wk);
    let mut gk = vec![];
    keys("", &g, &mut gk);
    let missing: Vec<&String> = wk.iter().filter(|k| !gk.contains(k)).collect();
    assert!(missing.is_empty(), "fields gone from --json output: {missing:?}");
    assert_eq!(
        w, g,
        "JSON shapes changed; if only fields were added, update the snapshot (see the top of this file) and docs/json.md"
    );

    // docs/json.md names every field of every command
    let docs = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/json.md")).unwrap();
    for (cmd, s) in w.as_object().unwrap() {
        let mut ks = vec![];
        keys("", s, &mut ks);
        for k in ks {
            let leaf = k.rsplit('.').next().unwrap().trim_end_matches("[]");
            // `leaf` or `path.to.leaf`
            let named = docs
                .match_indices(&format!("{leaf}`"))
                .any(|(i, _)| i > 0 && matches!(docs.as_bytes()[i - 1], b'`' | b'.'));
            assert!(named, "docs/json.md does not mention `{leaf}` ({cmd}: {k})");
        }
    }
}

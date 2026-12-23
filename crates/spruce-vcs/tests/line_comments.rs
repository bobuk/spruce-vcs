//! Threads on lines with `spruce review`: the options, what `status`, `wait` and the merge policy say of them, the same
//! results as the library's, and the examples of the documentation and of the agents' instructions.

mod common;
use common::*;
use spruce_vcs_core::{NewThread, Options, Point, Repo, Side};

fn code(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

/// The task `t1` changes `src/main.rs`: line 8 deleted, line 11 changed.
fn repository(env: &Env, name: &str) -> PathBuf {
    let dir = env.root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), code(30)).unwrap();
    env.ok(&dir, &["init", "--local-main"]);
    env.ok(&dir, &["start", "--name", "t1", "Task"]);
    std::fs::write(dir.join("src/main.rs"), code(30).replace("line 8\n", "").replace("line 11\n", "new\n")).unwrap();
    env.ok(&dir, &["finish"]);
    dir
}

/// What `spruce ARGS` prints for people.
fn human(env: &Env, dir: &Path, args: &[&str]) -> String {
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args).stdin(Stdio::null()).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

fn id(v: &Value) -> String {
    v["thread"]["id"].as_str().unwrap_or_else(|| panic!("no thread: {v:#}")).to_string()
}

fn slug(env: &Env, dir: &Path, args: &[&str]) -> (i32, String) {
    let (code, v) = env.spruce(dir, args);
    (code, v["error"]["kind"].as_str().unwrap_or_default().to_string())
}

/// A thread without what differs from one run to the next.
fn same(mut t: Value) -> Value {
    fn walk(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    if ["id", "time", "commit", "base"].contains(&k.as_str()) {
                        assert!(x.as_str().is_some_and(|s| !s.is_empty()), "{k}");
                        *x = json!("…");
                    }
                    walk(x);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut t);
    t
}

#[test]
fn the_command_and_the_library_do_the_same() {
    let env = Env::new();
    let (a, b) = (repository(&env, "a"), repository(&env, "b"));
    // by hand
    let range = env.ok(&a, &["review", "t1", "--at", "src/main.rs:10-11", "--comment", "Why?"]);
    let old = env.ok(&a, &["review", "--at", "src/main.rs:8", "--side", "old", "--request-fix", "-m", "Keep it"]);
    env.ok(&a, &["review", "--reply", &id(&range), "--comment", "So"]);
    env.ok(&a, &["review", "--resolve", &id(&old), "--comment", "It is back"]);
    env.ok(&a, &["review", "--reopen", &id(&old)]);
    env.ok(&a, &["review", "--resolve", &id(&range)]);
    // the same through the API
    let git_env = env.git_env();
    let repo = Repo::open(&b, Options { git_env, ..Options::default() }).unwrap();
    let at = |side, line| Point { path: "src/main.rs".into(), side, line };
    let new = |from, to, text: &str, request_fix| NewThread { from, to, text: text.into(), request_fix, at: None };
    let one = repo.review_comment("t1", &new(at(Side::New, 10), Some(at(Side::New, 11)), "Why?", false)).unwrap();
    let two = repo.review_comment("t1", &new(at(Side::Old, 8), None, "Keep it", true)).unwrap();
    repo.review_reply("t1", &one.id, "So").unwrap();
    repo.review_resolve("t1", &two.id, Some("It is back")).unwrap();
    repo.review_reopen("t1", &two.id, None).unwrap();
    repo.review_resolve("t1", &one.id, None).unwrap();

    let by_hand = env.ok(&a, &["review"])["threads"].clone();
    let by_api = env.ok(&b, &["review"])["threads"].clone();
    assert_eq!(same(by_hand.clone()), same(by_api.clone()));
    assert_eq!(by_api, serde_json::to_value(repo.review_threads("t1").unwrap()).unwrap());
    let [first, second] = &by_hand.as_array().unwrap()[..] else { panic!("{by_hand}") };
    assert_eq!((&first["state"], &first["replies"][0]["text"]), (&json!("resolved"), &json!("So")));
    assert_eq!((&second["state"], &second["blocking"]), (&json!("open"), &json!(true)), "reopened, and it stays so");
    assert_eq!(second["original"]["snippet"], "line 8");
    assert_eq!(
        second["current"],
        json!({ "commit": second["original"]["base"], "path": "src/main.rs", "side": "old",
                                          "start_line": 8, "end_line": 8 })
    );
    for dir in [&a, &b] {
        assert_eq!(env.spruce(dir, &["merge", "t1"]).0, 9);
    }
}

#[test]
fn status_shows_what_is_open_and_the_policy_agrees() {
    let env = Env::new();
    let dir = repository(&env, "a");
    let plain = id(&env.ok(&dir, &["review", "--at", "src/main.rs:20", "-m", "Is this used?"]));
    let v = env.ok(&dir, &["status"]);
    assert_eq!((&v["ready"], &v["changes_requested"]), (&json!(true), &json!([])), "a thread alone does not block");
    assert_eq!(v["review_threads"][0]["id"], plain.as_str());
    env.ok(&dir, &["merge", "t1", "--dry-run"]);

    let fix = id(&env.ok(&dir, &["review", "--at", "src/main.rs:10", "--request-fix", "-m", "Rename it"]));
    env.ok(&dir, &["review", "--request-changes", "-m", "And the docs"]);
    let v = env.ok(&dir, &["status"]);
    assert_eq!(v["ready"], false);
    let asked: Vec<(&Value, &Value)> =
        v["changes_requested"].as_array().unwrap().iter().map(|c| (&c["text"], &c["thread"])).collect();
    assert_eq!(asked, [(&json!("And the docs"), &Value::Null), (&json!("Rename it"), &json!(fix))]);
    let said = human(&env, &dir, &["status"]);
    let blocks = said.find("fixes requested — each blocks the landing until its thread is resolved:").expect(&said);
    let open = said.find("open threads:").expect(&said);
    assert!(blocks < open, "{said}");
    assert!(said[blocks..open].contains(&format!("{fix} src/main.rs:10")) && said[blocks..open].contains("Rename it"));
    assert!(said[open..].contains(&format!("{plain} src/main.rs:20")), "{said}");

    // a push, ready and an approval end the general request, not the fix
    std::fs::write(dir.join("src/main.rs"), "all new\n").unwrap();
    env.ok(&dir, &["finish"]);
    env.ok(&dir, &["review", "--approve"]);
    let (code, v) = env.spruce(&dir, &["merge", "t1"]);
    assert_eq!((code, &v["blockers"][0]["kind"]), (9, &json!("changes_requested")), "{v:#}");
    assert_eq!(v["blockers"][0]["threads"], json!([fix]));
    assert_eq!(v["blockers"].as_array().unwrap().len(), 1);
    // gone from the file, and still shown with what it was about
    let said = human(&env, &dir, &["review"]);
    assert!(said.contains("outdated") && said.contains("   10 | new") && said.contains("Rename it"), "{said}");
    let said = human(&env, &dir, &["status"]);
    assert!(said.contains(&format!("{fix} src/main.rs:10 (outdated)")), "{said}");

    let v = env.ok(&dir, &["review", "--resolve", &fix]);
    assert_eq!((&v["changes_requested"], &v["thread"]["resolved"]["author"]), (&json!(false), &json!("Tester")));
    let v = env.ok(&dir, &["status"]);
    assert_eq!(v["review_threads"].as_array().unwrap().len(), 1, "the ordinary one is still open");
    env.ok(&dir, &["merge", "t1"]);
    // resolved history of a landed task
    let v = env.ok(&dir, &["review", "t1"]);
    assert_eq!((&v["changes_requested"], v["threads"].as_array().unwrap().len()), (&json!(false), 2));
    assert_eq!(v["threads"][1]["state"], "resolved");
}

#[test]
fn what_is_no_selection_is_refused() {
    let env = Env::new();
    let dir = repository(&env, "a");
    let at = |at: &str| slug(&env, &dir, &["review", "--at", at, "-m", "x"]);
    for bad in
        ["src/main.rs", "src/main.rs:", ":3", "src/main.rs:0", "src/main.rs:5-3", "src/main.rs:3-99", "src/main.rs:a-b"]
    {
        assert_eq!(at(bad), (2, "invalid_range".into()), "{bad}");
    }
    assert_eq!(at("nope.rs:1"), (2, "unknown_path".into()));
    // the end of a range is a line of the same file, not of another one
    assert_eq!(at("src/main.rs:3-src/other.rs:4"), (2, "unknown_path".into()));
    assert_eq!(slug(&env, &dir, &["review", "--at", "src/main.rs:3"]), (2, "empty_comment".into()));
    assert_eq!(slug(&env, &dir, &["review", "--resolve", "t-nope"]), (2, "unknown_thread".into()));
    for mixed in [
        &["review", "--at", "src/main.rs:3", "--approve", "-m", "x"][..],
        &["review", "--resolve", "t-1", "--reply", "t-1"],
        &["review", "--request-fix", "-m", "x"],
    ] {
        assert_eq!(env.spruce(&dir, mixed).0, 2, "{mixed:?}");
    }
    assert_eq!(env.ok(&dir, &["review"])["threads"], json!([]));
    // a path from where the user is
    let v = env.ok(&dir.join("src"), &["review", "--at", "main.rs:3", "-m", "x"]);
    assert_eq!(v["thread"]["original"]["path"], "src/main.rs");
}

#[test]
fn replies_from_many_processes_and_a_wait_that_sees_them() {
    let env = Env::new();
    let dir = repository(&env, "a");
    let thread = id(&env.ok(&dir, &["review", "--at", "src/main.rs:3", "-m", "x"]));
    let v = env.ok(&dir, &["branch", "wait", "--for", "all", "--from=-.-.-", "--timeout", "5"]);
    let state = v["state"].as_str().unwrap().to_string();
    std::thread::scope(|s| {
        for n in 0..5 {
            let (env, dir, thread) = (&env, &dir, &thread);
            s.spawn(move || env.ok(dir, &["review", "t1", "--reply", thread, "-m", &format!("reply {n}")]));
        }
    });
    let v = env.ok(&dir, &["branch", "wait", "--for", "review", "--from", &state, "--timeout", "5"]);
    let replies = v["threads"][0]["replies"].as_array().unwrap();
    let mut said: Vec<&str> = replies.iter().map(|r| r["text"].as_str().unwrap()).collect();
    said.sort();
    assert_eq!(said, ["reply 0", "reply 1", "reply 2", "reply 3", "reply 4"]);
}

#[test]
fn a_record_of_an_older_spruce_takes_threads() {
    let env = Env::new();
    let dir = repository(&env, "a");
    env.ok(&dir, &["review", "--request-changes", "-m", "General"]);
    let record = env.git(&dir, &["show", "refs/spruce/branches/t1:review.toml"]);
    assert!(record.contains("[[comment]]") && !record.contains("thread"), "as before: {record}");
    assert_eq!(env.ok(&dir, &["review"])["threads"], json!([]));
    env.ok(&dir, &["review", "--at", "src/main.rs:3", "-m", "x"]);
    let after = env.git(&dir, &["show", "refs/spruce/branches/t1:review.toml"]);
    assert!(after.starts_with(&record), "what was there is as it was: {after}");
    let v = env.ok(&dir, &["review"]);
    assert_eq!((&v["comments"][0]["text"], &v["changes_requested"]), (&json!("General"), &json!(true)));
}

// ---------- the examples ----------

/// Run a line of the documentation with this spruce and `id` for `<id>`.
fn run(env: &Env, dir: &Path, line: &str, id: &str) {
    let script = format!("spruce() {{ \"$SPRUCE\" \"$@\"; }}\n{}", line.replace("<id>", id));
    let mut c = env.cmd("sh", dir, &["-c", &script]);
    let out = c.env("SPRUCE", env!("CARGO_BIN_EXE_spruce")).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{line}: {}", String::from_utf8_lossy(&out.stderr));
}

fn documentation(file: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file)).unwrap()
}

/// The commands of the first `sh` block after a heading.
fn block(text: &str, heading: &str) -> Vec<String> {
    let rest = text.split_once(&format!("\n{heading}\n")).unwrap_or_else(|| panic!("no {heading}")).1;
    let block = rest.split_once("```sh\n").unwrap().1.split("```").next().unwrap();
    block.lines().map(String::from).collect()
}

/// `reply` and `resolve` of `lines` do to a thread what they say.
fn answers(env: &Env, dir: &Path, lines: &[String]) {
    let v = env.ok(dir, &["review", "--at", "src/main.rs:3", "--request-fix", "-m", "Fix it"]);
    let thread = id(&v);
    let find = |what: &str| lines.iter().find(|l| l.contains(what)).unwrap_or_else(|| panic!("no {what}: {lines:?}"));
    let now = || env.ok(dir, &["review", "--thread", &thread])["thread"].clone();
    run(env, dir, find("--reply <id>"), &thread);
    assert_eq!((now()["replies"].as_array().unwrap().len(), &now()["blocking"]), (1, &json!(true)));
    run(env, dir, find("--resolve <id>"), &thread);
    assert_eq!((&now()["state"], &now()["blocking"]), (&json!("resolved"), &json!(false)));
}

#[test]
fn the_examples_of_the_documentation_work() {
    let env = Env::new();
    let dir = repository(&env, "a");
    let page = block(&documentation("docs/teamwork.md"), "### Threads on lines");
    for line in page.iter().filter(|l| l.contains("--at")) {
        run(&env, &dir, line, "");
    }
    let made = env.ok(&dir, &["review"])["threads"].clone();
    let at = |i: usize| (made[i]["original"]["side"].clone(), made[i]["original"]["snippet"].clone());
    assert_eq!(at(0), (json!("new"), json!("new\nline 12\nline 13")));
    assert_eq!((at(1), &made[1]["blocking"]), ((json!("old"), json!("line 8")), &json!(true)));
    answers(&env, &dir, &page);
    answers(&env, &dir, &block(&documentation("docs/json.md"), "## `spruce review [BRANCH]`"));
}

#[test]
fn the_examples_of_the_instructions_for_agents_work() {
    let env = Env::new();
    let dir = repository(&env, "a");
    env.ok(&dir, &["agent", "install", "claude"]);
    let skill = std::fs::read_to_string(dir.join(".claude/skills/spruce/SKILL.md")).unwrap();
    let commands: Vec<String> = skill.split('`').skip(1).step_by(2).map(String::from).collect();
    assert!(commands.iter().any(|c| c == "spruce review --thread <id>"), "{commands:?}");
    assert!(skill.contains("review_threads"));
    answers(&env, &dir, &commands);
}

//! `spruce mark follow --once` (check, move, deploy, rollback and pause on a failed deploy, paths, `::step`) and
//! `spruce mark watch`.

mod common;
use common::*;

/// Land a task that writes `path` on main; returns the landed commit.
fn land_file(env: &Env, dir: &Path, name: &str, path: &str) -> String {
    env.ok(dir, &["start", "--name", name, name]);
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, name).unwrap();
    env.ok(dir, &["finish", "--desc", &format!("Task {name}")]);
    env.ok(dir, &["merge", name])["commit"].as_str().unwrap().to_string()
}

fn land(env: &Env, dir: &Path, name: &str) -> String {
    land_file(env, dir, name, &format!("{name}.txt"))
}

/// `spruce --json mark follow NAME --once ARGS...`: (exit code, the event lines, the result line).
fn follow(env: &Env, dir: &Path, args: &[&str]) -> (i32, Vec<Value>, Value) {
    let mut a = vec!["--json", "mark", "follow", "--once"];
    a.extend_from_slice(args);
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a).stdin(Stdio::null()).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not a JSON line ({e}): {l}\n{stdout}")))
        .collect();
    let last = lines.pop().expect("a result line");
    (out.status.code().unwrap_or(-1), lines, last)
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().map(|e| e["event"].as_str().unwrap()).collect()
}

fn err(v: &Value) -> &str {
    v["error"]["kind"].as_str().unwrap_or("")
}

/// The mark's event messages, newest first.
fn history(env: &Env, dir: &Path, name: &str) -> Vec<String> {
    let v = env.ok(dir, &["mark", "show", name]);
    v["events"].as_array().unwrap().iter().map(|e| e["message"].as_str().unwrap().to_string()).collect()
}

/// `KEY=value` lines of a file written by `env > file`.
fn env_file(path: &Path) -> std::collections::HashMap<String, String> {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn setup() -> (Env, PathBuf, PathBuf) {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    let (a, b) = (env.root.join("a"), env.root.join("b"));
    env.always_fetch(&a);
    env.always_fetch(&b);
    (env, a, b)
}

#[test]
fn follow_checks_moves_and_deploys() {
    let (env, a, b) = setup();
    let first = env.git(&a, &["rev-parse", "origin/main"]);
    env.ok(&a, &["mark", "create", "prod"]);
    let (code, events, v) = follow(&env, &b, &["prod", "--run", "true"]);
    assert_eq!((code, v["outcome"].as_str()), (0, Some("up_to_date")), "{v:#}");
    assert!(events.is_empty(), "{events:?}");

    let second = land(&env, &a, "one");
    let (check_env, run_env) = (env.root.join("check.env"), env.root.join("run.env"));
    let check = format!("env > '{}'; echo checking; echo 'to stderr' >&2", check_env.display());
    let run = format!(
        "env > '{}'; echo '::step build'; echo '  ::step  upload  '; pwd > '{}.pwd'",
        run_env.display(),
        run_env.display()
    );
    let (code, events, v) = follow(&env, &b, &["prod", "--check", &check, "--run", &run]);
    assert_eq!((code, v["ok"].as_bool(), v["outcome"].as_str()), (0, Some(true), Some("deployed")), "{v:#}");
    assert_eq!(kinds(&events), ["check", "check_pass", "move", "run", "step", "step", "run_ok"], "{events:?}");
    assert_eq!(events[4]["step"], "build");
    assert_eq!(events[5]["step"], "upload");
    assert_eq!((v["from"].as_str(), v["mark"]["target"].as_str()), (Some(&*first), Some(&*second)));

    // the environment of both commands; cwd = the root of the working tree
    for (file, event) in [(&check_env, "check"), (&run_env, "run")] {
        let e = env_file(file);
        assert_eq!(e["SPRUCE_MARK"], "prod");
        assert_eq!(e["SPRUCE_COMMIT"], second);
        assert_eq!(e["SPRUCE_PREVIOUS"], first);
        assert_eq!(e["SPRUCE_EVENT"], event);
        assert_eq!(e.get("SPRUCE_MARK_PATHS").map(String::as_str), Some(""));
    }
    let pwd = std::fs::read_to_string(env.root.join("run.env.pwd")).unwrap();
    assert_eq!(Path::new(pwd.trim()).canonicalize().unwrap(), b);

    // the history, seen from the other clone
    let h = history(&env, &a, "prod");
    let s = &second[..10];
    assert_eq!(
        h[..4],
        [
            format!("log: step: upload (run {s})"),
            format!("log: step: build (run {s})"),
            format!("move {first}..{second}"),
            format!("check: pass {second}")
        ],
        "{h:#?}"
    );
    let show = env.ok(&a, &["mark", "show", "prod"]);
    assert_eq!(show["events"][3]["kind"], "check");
    assert_eq!(show["events"][3]["text"], json!(format!("pass {second}")));
    assert_eq!(env.git(&a, &["rev-parse", "marks/prod"]), second);

    // nothing new on main: nothing runs
    let (code, events, v) = follow(&env, &b, &["prod", "--run", "false"]);
    assert_eq!((code, v["outcome"].as_str(), events.len()), (0, Some("up_to_date"), 0), "{v:#}");

    // without --check it just moves and deploys
    land(&env, &a, "two");
    let (code, events, v) = follow(&env, &b, &["prod", "--run", "true"]);
    assert_eq!((code, v["outcome"].as_str()), (0, Some("deployed")), "{v:#}");
    assert_eq!(kinds(&events), ["move", "run", "run_ok"]);
    assert_eq!(env.ok(&a, &["verify"])["violations"], json!(0));
}

#[test]
fn a_failed_check_keeps_the_mark_and_is_not_retried() {
    let (env, a, b) = setup();
    let first = env.git(&a, &["rev-parse", "origin/main"]);
    env.ok(&a, &["mark", "create", "prod"]);
    let second = land(&env, &a, "one");
    let count = env.root.join("checks");
    let failing = format!("echo x >> '{}'; exit 4", count.display());
    let ran = env.root.join("ran");
    let run = format!("touch '{}'", ran.display());

    let (code, events, v) = follow(&env, &b, &["prod", "--check", &failing, "--run", &run]);
    assert_eq!((code, err(&v)), (1, "check_failed"), "{v:#}");
    assert_eq!(kinds(&events), ["check", "check_fail"]);
    assert_eq!((v["code"].as_i64(), v["mark"]["target"].as_str()), (Some(4), Some(&*first)), "{v:#}");
    assert!(!ran.exists(), "the deploy did not run");
    assert_eq!(history(&env, &a, "prod")[0], format!("check: fail {second}"));

    // the same head of main is not checked again
    let (code, events, v) = follow(&env, &b, &["prod", "--check", &failing, "--run", &run]);
    assert_eq!((code, err(&v), v["recorded_before"].as_bool()), (1, "check_failed", Some(true)), "{v:#}");
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1);

    // main moves: the new head is checked
    let third = land(&env, &a, "two");
    let (code, _, v) = follow(&env, &b, &["prod", "--check", "true", "--run", &run]);
    assert_eq!((code, v["outcome"].as_str(), v["mark"]["target"].as_str()), (0, Some("deployed"), Some(&*third)));
    assert!(ran.exists());
}

#[test]
fn a_failed_deploy_rolls_back_and_pauses() {
    let (env, a, b) = setup();
    let first = env.git(&a, &["rev-parse", "origin/main"]);
    env.ok(&a, &["mark", "create", "prod"]);
    let second = land(&env, &a, "one");

    let (code, events, v) = follow(&env, &b, &["prod", "--check", "true", "--run", "echo deploying; exit 3"]);
    assert_eq!((code, err(&v)), (5, "run_failed"), "{v:#}");
    assert_eq!(kinds(&events), ["check", "check_pass", "move", "run", "run_fail", "rollback"]);
    assert_eq!(v["code"], json!(3));
    assert_eq!(v["mark"]["target"], json!(first));
    assert_eq!(v["mark"]["paused"], json!(true));
    let reason = format!("run failed (exit 3) at {}", &second[..10]);
    assert_eq!(v["mark"]["paused_reason"], json!(reason));
    assert_eq!(
        history(&env, &a, "prod")[..4],
        [
            format!("rollback {second}..{first}: {reason}"),
            format!("pause: {reason}"),
            format!("move {first}..{second}"),
            format!("check: pass {second}"),
        ]
    );
    assert_eq!(env.git(&a, &["rev-parse", "marks/prod"]), first);

    // paused: nothing runs until it is resumed
    let (code, events, v) = follow(&env, &b, &["prod", "--check", "false", "--run", "false"]);
    assert_eq!((code, err(&v), events.len()), (5, "mark_paused", 0), "{v:#}");
    assert!(v["recommended_next_commands"].as_array().unwrap().contains(&json!("spruce mark resume prod")));
    assert_eq!(env.ok(&a, &["verify"])["violations"], json!(0));

    env.ok(&a, &["mark", "resume", "prod"]);
    let (code, _, v) = follow(&env, &b, &["prod", "--run", "true"]);
    assert_eq!((code, v["outcome"].as_str()), (0, Some("deployed")), "{v:#}");
}

#[test]
fn a_mark_with_paths_runs_only_on_changes_to_them() {
    let (env, a, b) = setup();
    env.ok(&a, &["mark", "create", "api", "--paths", "api"]);
    let ran = env.root.join("ran");
    let run = format!("echo \"$SPRUCE_MARK_PATHS\" > '{}'", ran.display());

    // a change elsewhere: the mark moves, nothing runs
    let other = land(&env, &a, "docs");
    let (code, events, v) = follow(&env, &b, &["api", "--check", "false", "--run", &run]);
    assert_eq!((code, v["outcome"].as_str()), (0, Some("moved")), "{v:#}");
    assert_eq!(kinds(&events), ["move"]);
    assert_eq!(events[0]["ran"], json!(false));
    assert_eq!(v["mark"]["target"], json!(other));
    assert!(!ran.exists());

    // a change under api/: checked and deployed
    let api = land_file(&env, &a, "server", "api/server.rs");
    let (code, events, v) = follow(&env, &b, &["api", "--check", "true", "--run", &run]);
    assert_eq!((code, v["outcome"].as_str()), (0, Some("deployed")), "{v:#}");
    assert_eq!(kinds(&events), ["check", "check_pass", "move", "run", "run_ok"]);
    assert_eq!(v["mark"]["target"], json!(api));
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "api\n");
}

#[test]
fn follow_errors() {
    let (env, a, _) = setup();
    let (code, _, v) = follow(&env, &a, &["nope", "--run", "true"]);
    assert_eq!((code, err(&v)), (2, "unknown_mark"), "{v:#}");
    // human output: the commands' output streamed, then the result
    env.ok(&a, &["mark", "create", "prod"]);
    land(&env, &a, "one");
    let out = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["mark", "follow", "prod", "--once", "--run", "echo hello from run"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    let hello = stdout.find("hello from run").expect(&stdout);
    let deployed = stdout.find("deployed").expect(&stdout);
    assert!(hello < deployed, "{stdout}");
}

#[test]
fn watch_waits_for_a_change() {
    let (env, a, b) = setup();
    let first = env.git(&a, &["rev-parse", "origin/main"]);
    env.ok(&a, &["mark", "create", "prod"]);

    // nothing happens: exit 3
    let (code, v) = env.spruce(&b, &["mark", "watch", "prod", "--timeout", "1", "--interval", "1"]);
    assert_eq!((code, err(&v)), (3, "timeout"), "{v:#}");
    assert_eq!(v["mark"]["target"], json!(first));

    // a move in another clone
    let second = land(&env, &a, "one");
    let watch = env
        .cmd(
            env!("CARGO_BIN_EXE_spruce"),
            &b,
            &["--json", "mark", "watch", "prod", "--timeout", "60", "--interval", "1", "--from", &first],
        )
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    env.ok(&a, &["mark", "move", "prod"]);
    let out = watch.wait_with_output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{v:#}");
    assert_eq!(v["changed"], json!(["target"]));
    assert_eq!((v["before"]["target"].as_str(), v["mark"]["target"].as_str()), (Some(&*first), Some(&*second)));

    // --from: a change that happened before the watch began
    let v = env.ok(&b, &["mark", "watch", "prod", "--from", &first, "--timeout", "5"]);
    assert_eq!(v["changed"], json!(["target"]));

    // pause: there is no --from for the paused state, so the watch gets time to take its baseline
    let watch = env
        .cmd(
            env!("CARGO_BIN_EXE_spruce"),
            &b,
            &["--json", "mark", "watch", "prod", "--timeout", "60", "--interval", "1"],
        )
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    env.ok(&a, &["mark", "pause", "prod", "--reason", "incident"]);
    let out = watch.wait_with_output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["changed"], json!(["paused"]), "{v:#}");
    assert_eq!(v["mark"]["paused_reason"], "incident");

    let (code, v) = env.spruce(&b, &["mark", "watch", "nope", "--timeout", "1"]);
    assert_eq!((code, err(&v)), (2, "unknown_mark"), "{v:#}");
}

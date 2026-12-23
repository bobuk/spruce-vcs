//! Results of checks: `spruce check record`, `spruce run --check` and `Repo::record_check`; what `status`, the lists and
//! the viewer show of them; what is stored and who gets it; and the examples of docs/ci.md. What a landing asks of them
//! is in merge_policy.rs.

mod common;
use common::*;
use spruce_vcs_core::{NewCheck, Options, Outcome, Repo};
use std::time::{Duration, Instant};

/// A project with a remote (`remote.git`) and the task `t1` checked out, one commit pushed.
fn project() -> (Env, PathBuf) {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.always_fetch(&dir);
    env.ok(&dir, &["start", "--name", "t1", "Task t1"]);
    push(&env, &dir, "1\n");
    (env, dir)
}

fn push(env: &Env, dir: &Path, text: &str) -> String {
    std::fs::write(dir.join("a.txt"), text).unwrap();
    env.ok(dir, &["commit", "--push"]);
    env.git(dir, &["rev-parse", "HEAD"])
}

/// (exit code, stdout, stderr), without --json.
fn raw(env: &Env, dir: &Path, args: &[&str]) -> (i32, String, String) {
    said(env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args))
}

fn said(mut c: Command) -> (i32, String, String) {
    let out = c.stdin(Stdio::null()).output().unwrap();
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), s(&out.stdout), s(&out.stderr))
}

fn record(env: &Env, dir: &Path, name: &str, outcome: &str) -> Value {
    env.ok(dir, &["check", "record", name, "--outcome", outcome])["check"].clone()
}

fn open(env: &Env, dir: &Path) -> Repo {
    Repo::open(dir, Options { git_env: env.git_env(), ..Options::from_config() }).unwrap()
}

/// Required checks in this clone's own config.
fn require(dir: &Path, names: &[&str]) {
    let config = dir.join(".git/spruce/config.toml");
    std::fs::write(config, format!("[git]\nfetch_fresh_secs = 0\n[merge]\nrequired_checks = {names:?}\n")).unwrap();
}

/// `checks.toml` of a task, as the repository at `dir` has it.
fn stored(env: &Env, dir: &Path, task: &str) -> String {
    env.git(dir, &["show", &format!("refs/spruce/branches/{task}:checks.toml")])
}

/// Every object of a repository, as text: also those no ref reaches.
fn all_objects(env: &Env, dir: &Path) -> String {
    let list = env.git(dir, &["cat-file", "--batch-all-objects", "--batch-check=%(objectname) %(objecttype)"]);
    let ids = list.lines().filter(|l| !l.ends_with(" tree")).map(|l| l.split(' ').next().unwrap());
    let mut c = env.cmd("git", dir, &["cat-file", "--batch"]);
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let ask: String = ids.map(|i| format!("{i}\n")).collect();
    let writer = std::thread::spawn(move || std::io::Write::write_all(&mut stdin, ask.as_bytes()).unwrap());
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The text of every file under `dir`.
fn all_files(dir: &Path, into: &mut String) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            all_files(&e.path(), into);
        } else {
            into.push_str(&String::from_utf8_lossy(&std::fs::read(e.path()).unwrap_or_default()));
        }
    }
}

// ---------- recording ----------

#[test]
fn a_result_of_the_current_task_and_head() {
    let (env, dir) = project();
    let head = env.git(&dir, &["rev-parse", "HEAD"]);
    let before = env.git(&dir, &["rev-parse", "refs/heads/t1", "refs/remotes/origin/t1"]);
    let v = env.ok(&dir, &["check", "record", "unit tests", "--outcome", "success"]);
    let c = &v["check"];
    assert_eq!((&c["task"], &c["commit"]), (&json!("t1"), &json!(head)), "{v:#}");
    assert_eq!((&c["name"], &c["outcome"]), (&json!("unit tests"), &json!("success")));
    assert_eq!((&c["actor"], &c["link"], &c["shared"]), (&json!("Tester"), &Value::Null, &json!(true)));
    let age = chrono::Utc::now() - chrono::DateTime::parse_from_rfc3339(c["time"].as_str().unwrap()).unwrap().to_utc();
    assert!((0..120).contains(&age.num_seconds()), "{c:#}");
    // in the record of the task, here and there, and nowhere else
    assert_eq!(stored(&env, &dir, "t1"), stored(&env, &env.root.join("remote.git"), "t1"));
    assert_eq!(env.git(&dir, &["rev-parse", "refs/heads/t1", "refs/remotes/origin/t1"]), before);
    let ops = env.ok(&dir, &["op", "log"])["ops"].to_string();
    assert!(ops.contains("\"check\"") && ops.contains("unit tests"), "{ops}");

    let at = "2026-01-31T14:00:00.5+02:00";
    let args = ["--outcome", "failure", "--completed-at", at, "--link", "https://ci.example/runs/7?attempt=2"];
    let v = env.ok(&dir, &[&["check", "record", "lint"][..], &args].concat());
    assert_eq!(v["check"]["time"], "2026-01-31T12:00:00Z", "{v:#}");
    assert_eq!(v["check"]["link"], "https://ci.example/runs/7?attempt=2");
    let (code, out, _) = raw(&env, &dir, &["check", "record", "lint", "--outcome", "success"]);
    assert_eq!(code, 0);
    assert!(out.contains("recorded lint: success at") && out.contains("by Tester of t1"), "{out}");
}

#[test]
fn the_library_records_the_same() {
    let (env, dir) = project();
    let head = env.git(&dir, &["rev-parse", "HEAD"]);
    let link = "https://me:pw@ci.example/7";
    let time = "2026-01-31T12:00:00Z";
    let args = ["--outcome", "failure", "--completed-at", time, "--link", link, "--output", "boom"];
    let cli = env.ok(&dir, &[&["check", "record", "test"][..], &args].concat())["check"].clone();
    let repo = open(&env, &dir);
    let new = NewCheck {
        completed_at: Some(time.into()),
        link: Some(link.into()),
        output: Some("boom".into()),
        ..NewCheck::new("test", Outcome::Failure)
    };
    let own = repo.record_check(&new).unwrap();
    let mut own = own.json();
    assert_ne!(own["id"], cli["id"]);
    own["id"] = cli["id"].clone();
    assert_eq!(own, cli);
    assert_eq!((&cli["output"], &cli["link"]), (&json!("boom"), &json!("https://ci.example/7")));
    let all = repo.checks("t1").unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|c| c.commit == head && !c.passed() && c.output.as_deref() == Some("boom")));
    assert_eq!(repo.checks("nope").unwrap_err().slug, "unknown_branch");
}

#[test]
fn what_cannot_be_recorded() {
    let (env, dir) = project();
    let before = env.git(&dir, &["for-each-ref"]);
    let long = "x".repeat(101);
    let cases: [(&[&str], &str); 9] = [
        (&["", "--outcome", "success"], "bad_check_name"),
        (&["a\nb", "--outcome", "success"], "bad_check_name"),
        (&[&long, "--outcome", "success"], "bad_check_name"),
        (&["test", "--outcome", "success", "--task", "nope"], "unknown_branch"),
        (&["test", "--outcome", "success", "--commit", "0123456789012345678901234567890123456789"], "unknown_commit"),
        (&["test", "--outcome", "success", "--link", "javascript:alert(1)"], "bad_link"),
        (&["test", "--outcome", "success", "--link", "https://a.example/\"><script>"], "bad_link"),
        (&["test", "--outcome", "success", "--completed-at", "yesterday"], "bad_time"),
        (&["ghp_0123456789abcdefghijABCDEFGHIJ012345", "--outcome", "success"], "bad_check_name"),
    ];
    for (args, kind) in cases {
        let (code, v) = env.spruce(&dir, &[&["check", "record"][..], args].concat());
        assert_eq!((code, &v["error"]["kind"]), (2, &json!(kind)), "{args:?}: {v:#}");
        assert!(!v.to_string().contains("ghp_"), "{v:#}");
    }
    assert_eq!(raw(&env, &dir, &["check", "record", "test", "--outcome", "skipped"]).0, 2);
    assert_eq!(env.git(&dir, &["for-each-ref"]), before);
}

#[test]
fn retries_history_and_isolation() {
    let (env, dir) = project();
    require(&dir, &["test"]);
    let first = env.git(&dir, &["rev-parse", "HEAD"]);
    record(&env, &dir, "test", "failure");
    record(&env, &dir, "test", "success");
    record(&env, &dir, "test", "failure");
    record(&env, &dir, "lint", "success");
    let outcomes = |v: &Value| -> Vec<String> {
        let list = v.as_array().unwrap().iter();
        list.map(|c| format!("{} {}", c["name"].as_str().unwrap(), c["outcome"].as_str().unwrap())).collect()
    };
    let v = env.ok(&dir, &["status"])["checks"].clone();
    // the last one counts, all are kept, newest first
    assert_eq!(outcomes(&v["current"]), ["lint success", "test failure"], "{v:#}");
    assert_eq!(outcomes(&v["history"]), ["lint success", "test failure", "test success", "test failure"]);
    assert_eq!((&v["failed"], &v["missing"], &v["head"]), (&json!(["test"]), &json!([]), &json!(first)));
    record(&env, &dir, "test", "success");
    assert_eq!(env.ok(&dir, &["status"])["checks"]["failed"], json!([]));

    // another commit has none of them, pushed or not
    std::fs::write(dir.join("a.txt"), "2\n").unwrap();
    env.ok(&dir, &["commit"]);
    let second = env.git(&dir, &["rev-parse", "HEAD"]);
    let v = env.ok(&dir, &["status"])["checks"].clone();
    assert_eq!((&v["head"], &v["current"], &v["missing"]), (&json!(second), &json!([]), &json!(["test"])), "{v:#}");
    assert_eq!(outcomes(&v["stale"]), ["lint success", "test success"]);
    // the list looks at what is published
    let row = |name: &str| {
        let v = env.ok(&dir, &["branch", "list"]);
        v["branches"].as_array().unwrap().iter().find(|b| b["name"] == name).unwrap()["checks"].clone()
    };
    assert_eq!((&row("t1")["head"], &row("t1")["missing"]), (&json!(first), &json!([])));
    env.ok(&dir, &["push"]);
    assert_eq!((&row("t1")["head"], &row("t1")["missing"]), (&json!(second), &json!(["test"])));
    // late, for the first commit: CI is slow
    env.ok(&dir, &["check", "record", "test", "--outcome", "success", "--task", "t1", "--commit", &first]);
    assert_eq!(env.ok(&dir, &["status"])["checks"]["missing"], json!(["test"]));

    // another task at the very same commit has its own
    env.ok(&dir, &["start", "--on", "t1", "--name", "t2", "Task t2"]);
    assert_eq!(env.git(&dir, &["rev-parse", "HEAD"]), second);
    env.ok(&dir, &["check", "record", "test", "--outcome", "success"]);
    assert_eq!(env.ok(&dir, &["status"])["checks"]["missing"], json!([]));
    assert_eq!((&row("t1")["missing"], &row("t2")["missing"]), (&json!(["test"]), &json!([])));
    assert_eq!(env.ok(&dir, &["branch", "show", "t2"])["checks"]["history"].as_array().unwrap().len(), 1);
}

#[test]
fn ci_records_from_a_detached_clone_and_nobody_loses_a_result() {
    let (env, dir) = project();
    let head = env.git(&dir, &["rev-parse", "HEAD"]);
    let clones: Vec<PathBuf> = ["ci1", "ci2", "ci3"]
        .iter()
        .map(|n| {
            env.git(&env.root, &["clone", "-q", "remote.git", n]);
            let d = env.root.join(n);
            env.git(&d, &["checkout", "-q", "--detach", &head]);
            d
        })
        .collect();
    // no task is checked out there
    assert_ne!(env.spruce(&clones[0], &["check", "record", "test", "--outcome", "success"]).0, 0);
    std::thread::scope(|s| {
        for (i, d) in clones.iter().enumerate() {
            let env = &env;
            s.spawn(move || {
                for name in ["test", "lint"] {
                    let args = ["--outcome", "success", "--task", "t1", "--commit", "HEAD"];
                    env.ok(d, &[&["check", "record", &format!("{name}{i}")][..], &args].concat());
                }
            });
        }
    });
    let v = env.ok(&dir, &["status"])["checks"].clone();
    assert_eq!(v["current"].as_array().unwrap().len(), 6, "{v:#}");
    // what else is in the record stays: a review from before and after
    env.ok(&dir, &["review", "t1", "--approve"]);
    record(&env, &dir, "test0", "failure");
    let v = env.ok(&dir, &["review", "t1"]);
    assert!(v.to_string().contains("\"approve\""), "{v:#}");
    assert_eq!(env.ok(&dir, &["status"])["checks"]["history"].as_array().unwrap().len(), 7);
}

#[test]
fn a_record_that_cannot_be_read_is_not_written_over() {
    let (env, dir) = project();
    require(&dir, &["test"]);
    let c = rewrite(&env, &dir, "checks.toml", "format = 99\n");
    let (code, v) = env.spruce(&dir, &["check", "record", "test", "--outcome", "success"]);
    assert_eq!((code, &v["error"]["kind"]), (8, &json!("newer_format")), "{v:#}");
    assert_eq!(env.git(&dir, &["rev-parse", "refs/spruce/branches/t1"]), c);
    let v = env.ok(&dir, &["status"])["checks"].clone();
    assert!(v["error"].as_str().unwrap().contains("format 99") && v["missing"] == json!(["test"]), "{v:#}");
    assert!(raw(&env, &dir, &["status"]).1.contains("no result counts"));
    assert!(raw(&env, &dir, &["branch", "list"]).1.contains("checks: unreadable"));
    assert!(env.viewer(&dir, true).get("/branch/t1").1.contains("no result counts"));
}

/// Put `file` into the record of `t1`, here and on the remote, with plain git: the new metadata commit.
fn rewrite(env: &Env, dir: &Path, file: &str, text: &str) -> String {
    let r = "refs/spruce/branches/t1";
    let path = env.root.join("rewrite");
    std::fs::write(&path, text).unwrap();
    let blob = env.git(dir, &["hash-object", "-w", path.to_str().unwrap()]);
    let index = env.root.join("rewrite.index");
    let git = |args: &[&str]| {
        let out = env.cmd("git", dir, args).env("GIT_INDEX_FILE", &index).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["read-tree", r]);
    git(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},{file}")]);
    let tree = git(&["write-tree"]);
    let c = git(&["commit-tree", &tree, "-p", r, "-m", "by hand"]);
    git(&["push", "-q", "origin", &format!("{c}:{r}")]);
    env.ok(dir, &["branch", "list"]); // fetches it
    assert_eq!(env.git(dir, &["rev-parse", r]), c);
    c
}

// ---------- spruce run --check ----------

fn last_json(stdout: &str) -> Value {
    serde_json::from_str(stdout.lines().last().unwrap_or("")).unwrap_or(Value::Null)
}

fn outcomes(env: &Env, dir: &Path) -> Vec<(String, String)> {
    let v = env.ok(dir, &["branch", "show", "t1"])["checks"]["history"].clone();
    let s = |v: &Value| v.as_str().unwrap().to_string();
    v.as_array().unwrap().iter().rev().map(|c| (s(&c["name"]), s(&c["outcome"]))).collect()
}

#[test]
fn a_run_is_recorded_by_its_exit() {
    let (env, dir) = project();
    let head = env.git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("a.txt"), "dirty\n").unwrap();
    // the command's own streams and exit code
    let (code, out, err) = raw(&env, &dir, &["run", "--check", "ok", "--", "sh", "-c", "cat a.txt; echo loud >&2"]);
    assert_eq!((code, out.as_str()), (0, "1\n"), "{err}");
    assert!(err.contains("loud") && err.contains("recorded ok: success"), "{err}");
    let (code, out, _) = raw(&env, &dir, &["--json", "run", "--check", "bad", "--", "sh", "-c", "echo hi; exit 3"]);
    assert_eq!(code, 3);
    assert!(out.starts_with("hi\n"), "{out}");
    let v = last_json(&out);
    assert_eq!(
        (&v["exit"], &v["check"]["outcome"], &v["check"]["name"]),
        (&json!(3), &json!("failure"), &json!("bad"))
    );
    assert_eq!((&v["check"]["commit"], &v["rev"]), (&json!(head), &json!(head)), "{v:#}");
    assert!(v["check"].get("output").is_none(), "nothing of it is kept: {v:#}");
    assert_eq!(raw(&env, &dir, &["run", "--check", "killed", "--", "sh", "-c", "kill -TERM $$"]).0, 143);
    assert_eq!(raw(&env, &dir, &["run", "--check", "gone", "--", "no-such-command-anywhere"]).0, 127);
    let want = [("ok", "success"), ("bad", "failure"), ("killed", "failure"), ("gone", "failure")];
    assert_eq!(outcomes(&env, &dir), want.map(|(a, b)| (a.to_string(), b.to_string())));
    // as without --check: nothing left behind, and the journal has the runs
    assert_eq!(env.ok(&dir, &["worktree"])["worktrees"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "dirty\n");
    let v = env.ok(&dir, &["journal", "list", "--session", "spruce-run"]);
    assert_eq!(v["events"].as_array().unwrap().len(), 4, "{v:#}");
    assert!(!dir.join(".git/spruce/check-output").exists());
}

#[test]
fn spruce_stopped_by_a_signal_records_a_failure() {
    let (env, dir) = project();
    let ready = env.root.join("ready");
    let script = format!("touch {}; exec sleep 60", ready.display());
    let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["run", "--check", "slow", "--", "sh", "-c", &script]);
    let mut child = c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while !ready.exists() {
        assert!(Instant::now() < end, "the command did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap().success());
    assert_eq!(child.wait().unwrap().code(), Some(143));
    assert_eq!(outcomes(&env, &dir), [("slow".to_string(), "failure".to_string())]);
    assert_eq!(env.ok(&dir, &["worktree"])["worktrees"].as_array().unwrap().len(), 1);
}

#[test]
fn a_run_is_of_the_commit_it_checked_out() {
    let (env, dir) = project();
    let first = env.git(&dir, &["rev-parse", "HEAD"]);
    // the branch moves, here and on the remote, while the command runs
    let script = format!(
        "cat a.txt; cd {} && echo 2 > a.txt && {} commit --push >/dev/null 2>&1",
        dir.display(),
        env!("CARGO_BIN_EXE_spruce")
    );
    let (code, out, err) =
        raw(&env, &dir, &["--json", "run", "--rev", "t1", "--check", "test", "--", "sh", "-c", &script]);
    assert_eq!(code, 0, "{err}");
    let second = env.git(&dir, &["rev-parse", "HEAD"]);
    assert_ne!(first, second, "{err}");
    assert_eq!(last_json(&out)["check"]["commit"], json!(first), "{out}");
    let v = env.ok(&dir, &["status"])["checks"].clone();
    assert_eq!((&v["current"], &v["stale"][0]["commit"]), (&json!([]), &json!(first)), "{v:#}");

    // the task: the one --rev names, or --task, or the current one
    env.ok(&dir, &["start", "--name", "t2", "Task t2"]);
    let task = |args: &[&str]| {
        let args = [&["--json", "run", "--check", "x"][..], args, &["--", "true"]].concat();
        let v = last_json(&raw(&env, &dir, &args).1);
        (v["check"]["task"].as_str().unwrap().to_string(), v["check"]["commit"].as_str().unwrap().to_string())
    };
    assert_eq!(task(&["--rev", "t1"]), ("t1".into(), second.clone()));
    assert_eq!(task(&["--rev", &first, "--task", "t1"]), ("t1".into(), first.clone()));
    assert_eq!(task(&["--rev", &first]), ("t2".into(), first));
}

#[test]
fn what_cannot_be_recorded_does_not_run() {
    let (env, dir) = project();
    let ran = env.root.join("ran");
    let touch = ran.to_str().unwrap();
    let before = env.git(&dir, &["for-each-ref"]);
    let refused = |args: &[&str], kind: &str| {
        let (code, out, _) = raw(&env, &dir, &[&["--json", "run"][..], args, &["--", "touch", touch]].concat());
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!((code, &v["error"]["kind"]), (2, &json!(kind)), "{v:#}");
        assert!(!ran.exists(), "{args:?} ran the command");
        v
    };
    let v = refused(&["--take", "main:.spruce", "--check", "test"], "check_with_take");
    let why = v["error"]["message"].as_str().unwrap();
    assert!(why.contains("--take") && why.contains("commit"), "{why}");
    refused(&["--check", "a\nb"], "bad_check_name");
    refused(&["--check", "test", "--task", "nope"], "unknown_branch");
    assert_eq!(raw(&env, &dir, &["run", "--task", "t1", "--", "touch", touch]).0, 2, "--task is of --check");
    assert_eq!(env.git(&dir, &["for-each-ref"]), before);

    // without --check: --take as before, no result, no word of one
    let (code, out, _) = raw(&env, &dir, &["--json", "run", "--take", "main:.spruce", "--", "touch", touch]);
    assert_eq!((code, ran.exists()), (0, true));
    let mut keys: Vec<String> = last_json(&out).as_object().unwrap().keys().cloned().collect();
    keys.sort();
    let own = ["command", "dir", "exit", "journal", "kept", "ok", "recommended_next_commands"];
    let own = [&own[..], &["rev", "rev_name", "seconds", "takes"]].concat();
    assert_eq!(keys.iter().filter(|k| *k != "prepared").collect::<Vec<_>>(), own.iter().collect::<Vec<_>>(), "{out}");
    let (code, _, err) = raw(&env, &dir, &["run", "--", "sh", "-c", "exit 4"]);
    assert_eq!((code, err.as_str()), (4, ""));
    assert!(outcomes(&env, &dir).is_empty());
}

#[test]
fn a_result_that_cannot_be_stored_is_an_error() {
    let (env, dir) = project();
    let first = env.git(&dir, &["rev-parse", "HEAD"]);
    env.ok(&dir, &["start", "--name", "it's-t2", "Task t2"]);
    let head = push(&env, &dir, "2\n");
    std::fs::rename(env.root.join("remote.git"), env.root.join("gone.git")).unwrap();
    let (code, out, _) = raw(&env, &dir, &["--json", "run", "--check", "test", "--", "sh", "-c", "echo hi"]);
    let v: Value = serde_json::from_str(out.strip_prefix("hi\n").unwrap()).unwrap();
    assert_eq!((code, &v["ok"]), (6, &json!(false)), "the command succeeded, the record did not: {v:#}");
    assert!(v["error"]["message"].as_str().unwrap().contains("the check test was not recorded"), "{v:#}");
    assert_eq!((&v["run"]["exit"], &v["run"]["rev"]), (&json!(0), &json!(head)), "{v:#}");
    let hint = format!(r"spruce check record test --outcome success --task 'it'\''s-t2' --commit {head}");
    assert_eq!(v["recommended_next_commands"][0], json!(hint), "{v:#}");
    // of another task than the current one: the hint names the one the run was checked for
    let retry_of = |args: &[&str]| {
        let args = [&["--json", "run", "--check", "unit tests"][..], args, &["--", "false"]].concat();
        let (code, out, _) = raw(&env, &dir, &args);
        assert_eq!(code, 1, "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        v["recommended_next_commands"][0].as_str().unwrap().to_string()
    };
    let hint = format!("spruce check record 'unit tests' --outcome failure --task t1 --commit {first}");
    assert_eq!(retry_of(&["--rev", "t1"]), hint);
    assert_eq!(retry_of(&["--rev", &first, "--task", "t1"]), hint);
    assert_eq!(retry_of(&["--task", "t1"]), hint.replace(&first, &head));
    env.git(&dir, &["checkout", "-q", "--detach", "t1"]);
    assert_eq!(retry_of(&["--task", "t1"]), hint, "on a detached HEAD");
    env.git(&dir, &["checkout", "-q", "it's-t2"]);
    // the exit code of a command that failed stays its own
    let (code, _, err) = raw(&env, &dir, &["run", "--check", "test", "--", "sh", "-c", "exit 3"]);
    assert_eq!(code, 3);
    assert!(err.contains("was not recorded"), "{err}");
    assert_eq!(env.git(&dir, &["worktree", "list"]).lines().count(), 1);
    // an output is not kept for a result there is none of
    let args = ["check", "record", "test", "--outcome", "failure", "--output", "boom"];
    assert_eq!(env.spruce(&dir, &args).0, 6);
    let left = std::fs::read_dir(dir.join(".git/spruce/check-output")).map(|d| d.count()).unwrap_or(0);
    assert_eq!(left, 0);
}

// ---------- what is shown ----------

#[test]
fn every_state_is_shown() {
    let (env, dir) = project();
    let old = env.git(&dir, &["rev-parse", "HEAD"]);
    record(&env, &dir, "docs", "success");
    let head = push(&env, &dir, "2\n");
    require(&dir, &["test", "lint", "docs"]);
    record(&env, &dir, "test", "failure");
    env.ok(&dir, &["check", "record", "test", "--outcome", "success", "--link", "https://ci.example/7?a=1&b=2"]);
    let output = "line one\n<b>assertion</b> failed";
    env.ok(&dir, &["check", "record", "lint", "--outcome", "failure", "--output", output]);

    let v = env.ok(&dir, &["status"])["checks"].clone();
    assert_eq!(v["required"], json!(["test", "lint", "docs"]), "{v:#}");
    assert_eq!((&v["missing"], &v["failed"]), (&json!(["docs"]), &json!(["lint"])), "{v:#}");
    let of = |list: &Value, name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("{name}: {list:#}"))
            .clone()
    };
    assert_eq!(
        (&of(&v["current"], "test")["outcome"], &of(&v["current"], "lint")["output"]),
        (&json!("success"), &json!(output))
    );
    assert_eq!(of(&v["stale"], "docs")["commit"], json!(old));
    assert_eq!(env.ok(&dir, &["branch", "show", "t1"])["checks"], v);
    let row = env.ok(&dir, &["branch", "list"])["branches"][0]["checks"].clone();
    assert!(row.get("history").is_none(), "{row:#}");
    assert_eq!((&row["missing"], &row["failed"]), (&v["missing"], &v["failed"]));

    let (short_head, short_old) = (&head[..10], &old[..10]);
    for args in [&["status"][..], &["branch", "show", "t1"]] {
        let (_, out, _) = raw(&env, &dir, args);
        for part in [
            format!("checks at {short_head}:"),
            format!("test: success at {short_head}"),
            format!("lint: failure at {short_head}"),
            "docs: missing (required)".into(),
            format!("stale, of another commit: docs: success at {short_old}"),
            "earlier results:".into(),
            format!("test: failure at {short_head}"),
            "by Tester".into(),
            "https://ci.example/7?a=1&b=2".into(),
        ] {
            assert!(out.contains(&part), "{args:?}: {part}\n{out}");
        }
    }
    let (_, out, _) = raw(&env, &dir, &["branch", "list"]);
    assert!(out.contains("[checks: lint failed, test ok; missing docs]"), "{out}");

    let v = env.viewer(&dir, true);
    for list in ["/", "/branches"] {
        let (_, page) = v.get(list);
        for pill in ["test: success", "lint: failure", "docs: missing"] {
            assert!(page.contains(pill), "{list}: {pill}\n{page}");
        }
    }
    let (_, page) = v.get("/branch/t1");
    let card = page.split("id=\"checks\"").nth(1).unwrap().split("</section>").next().unwrap();
    for part in [
        "data-check=\"test\" data-state=\"current\" data-outcome=\"success\"",
        "data-check=\"lint\" data-state=\"current\" data-outcome=\"failure\"",
        "data-check=\"docs\" data-state=\"missing\"",
        "data-check=\"docs\" data-state=\"stale\" data-outcome=\"success\"",
        "data-check=\"test\" data-state=\"earlier\" data-outcome=\"failure\"",
        "<a href=\"https://ci.example/7?a=1&amp;b=2\" rel=\"noopener noreferrer nofollow\">",
        "&lt;b&gt;assertion&lt;/b&gt; failed",
        "Tester",
        &head,
        &old,
        "<time title=\"20",
    ] {
        assert!(card.contains(part), "{part}\n{card}");
    }
    // nothing to say, nothing said
    env.ok(&dir, &["start", "--name", "t2", "Task t2"]);
    require(&dir, &[]);
    assert!(!v.get("/branch/t2").1.contains("id=\"checks\""));
    assert!(!raw(&env, &dir, &["status"]).1.contains("checks"));
}

#[test]
fn a_hostile_record_is_only_text() {
    let (env, dir) = project();
    let head = env.git(&dir, &["rev-parse", "HEAD"]);
    let evil = "<script>alert(1)</script>";
    let row = |id: &str, name: &str, link: &str| {
        format!(
            "[[check]]\nid = \"{id}\"\ntask = \"t1\"\ncommit = \"{head}\"\nname = \"{name}\"\noutcome = \"success\"\n\
             time = \"{evil}\"\nactor = \"\\\"{evil}\\u001b[31m\"\nlink = \"{link}\"\n"
        )
    };
    let text = [
        "format = 1\n".to_string(),
        row("../../config", &format!("'{evil}"), "javascript:alert(1)"),
        row("c-1", "two", "https://a.example/\\\" onmouseover=\\\"alert(1)"),
        row("c-2", "three", "https://user@evil.example/x"),
        row("c-3", "four", "data:text/html,x"),
    ];
    rewrite(&env, &dir, "checks.toml", &text.concat());
    let v = env.viewer(&dir, false);
    for path in ["/", "/branches", "/branch/t1"] {
        let (status, page) = v.get(path);
        assert_eq!(status, 200);
        assert!(!page.contains(evil) && page.contains("&lt;script&gt;"), "{path}: {page}");
        for bad in
            ["href=\"javascript:", "href=\"data:", "href=\"https://a.example", "href=\"https://user@", "\" onmouseover"]
        {
            assert!(!page.contains(bad), "{path}: {bad}\n{page}");
        }
    }
    let (_, out, _) = raw(&env, &dir, &["status"]);
    assert!(out.contains("four: success") && !out.contains('\u{1b}'), "{out}");
    let v = env.ok(&dir, &["status"]);
    assert!(!v["checks"].to_string().contains("\"output\""), "an id is no path: {v:#}");
}

#[test]
fn what_github_says_stays_what_it_was() {
    let (env, dir) = project();
    require(&dir, &["test"]);
    let head = env.git(&dir, &["rev-parse", "HEAD"]);
    let pr = format!(
        "format = 1\nhost = \"github.com\"\nrepo = \"o/r\"\nnumber = 7\nurl = \"https://github.com/o/r/pull/7\"\n\
         author = \"ann\"\ntitle = \"The title\"\nstate = \"open\"\nhead_sha = \"{head}\"\n\
         [[check]]\nid = \"run:1\"\nname = \"test\"\nstatus = \"completed\"\nconclusion = \"success\"\ncommit = \"{head}\"\n"
    );
    rewrite(&env, &dir, "pr.toml", &pr);
    let of = "[pr]\nhost = \"github.com\"\nrepo = \"o/r\"\nnumber = 7\nurl = \"https://github.com/o/r/pull/7\"\nauthor = \"ann\"\n";
    let branch = env.git(&dir, &["show", "refs/spruce/branches/t1:branch.toml"]);
    rewrite(&env, &dir, "branch.toml", &format!("{branch}\n{of}"));
    let shown = env.ok(&dir, &["pr", "show", "t1"]);
    assert!(shown.to_string().contains("The title"), "{shown:#}");
    // a green pull request is no result of the task
    let v = env.ok(&dir, &["status"])["checks"].clone();
    assert_eq!((&v["missing"], &v["history"]), (&json!(["test"]), &json!([])), "{v:#}");
    env.ok(&dir, &["ready"]);
    let (code, v) = env.spruce(&dir, &["merge", "t1"]);
    assert_eq!((code, &v["blockers"][0]["kind"]), (9, &json!("missing_checks")), "{v:#}");
    // and recording one leaves the pull request as it was
    record(&env, &dir, "test", "failure");
    assert_eq!(env.git(&dir, &["show", "refs/spruce/branches/t1:pr.toml"]), pr.trim());
    let again = env.ok(&dir, &["pr", "show", "t1"]);
    for key in ["pr", "state", "title", "timeline"] {
        assert!(!shown[key].is_null() && again[key] == shown[key], "{key}: {again:#}");
    }
    let (_, page) = env.viewer(&dir, true).get("/branch/t1");
    assert!(page.contains("data-outcome=\"failure\""), "{page}");
    // CI of a pull request gets its result into the same record
    record(&env, &dir, "test", "success");
    env.ok(&dir, &["merge", "t1"]);
    assert_eq!(env.git(&dir, &["show", "refs/spruce/branches/t1:pr.toml"]), pr.trim());
}

// ---------- what is stored, and who gets it ----------

const SECRET: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
const CUSTOM: &str = "corp-sentinel-4711";
const HARMLESS: &str = "harmless-local-output";

/// The personal config: a pattern of one's own, `first` before the sections.
fn personal(dir: &Path, first: &str, journal: &str) {
    std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
    let text = format!(
        "{first}\n[git]\nfetch_fresh_secs = 0\n[journal]\nredact = false\nredact_patterns = [\"corp-sentinel-[0-9]+\"]\n{journal}\n"
    );
    std::fs::write(dir.join(".git/spruce/config.toml"), text).unwrap();
}

/// A failed `test` of t1 with secrets in everything a caller can say.
fn record_secrets(env: &Env, dir: &Path) -> Value {
    let link = format!(
        "https://me:{SECRET}@ci.example/{CUSTOM}/runs/7?access_token=plainword&step=2&x={SECRET}#c%6frp-sentinel-4711"
    );
    let output = format!("{HARMLESS}\ntoken {SECRET}\n{CUSTOM}\n");
    let args = ["check", "record", "test", "--outcome", "failure", "--link", &link, "--output-file", "-"];
    let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &[&["--json"][..], &args].concat());
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), output.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    clean("the answer", &v.to_string());
    v["check"].clone()
}

fn clean(what: &str, text: &str) {
    for s in [SECRET, CUSTOM, "plainword", "c%6frp"] {
        assert!(!text.contains(s), "{s} in {what}: {text}");
    }
}

fn shown(env: &Env, dir: &Path, task: &str) -> String {
    let v = env.viewer(dir, true);
    let pages = [v.get("/").1, v.get("/branches").1, v.get(&format!("/branch/{task}")).1, v.get("/ops").1].concat();
    let json = env.ok(dir, &["branch", "show", task]).to_string() + &env.ok(dir, &["branch", "list"]).to_string();
    pages + &json + &raw(env, dir, &["branch", "show", task]).1 + &env.ok(dir, &["op", "log"]).to_string()
}

#[test]
fn secrets_are_not_stored_and_output_stays_here() {
    let (env, dir) = project();
    personal(&dir, "", "push = \"none\"");
    env.ok(&env.root, &["clone", "remote.git", "other"]);
    let other = env.root.join("other");
    env.always_fetch(&other);
    let c = record_secrets(&env, &dir);
    assert_eq!(c["shared"], true, "journals that stay here do not keep the result here: {c:#}");
    assert!(c["output"].as_str().unwrap().contains(HARMLESS));
    // here: the output with the secrets out of it, in a file of this clone for its owner alone
    let mut files = String::new();
    all_files(&dir.join(".git/spruce/check-output"), &mut files);
    assert!(files.contains(HARMLESS));
    clean("the output", &files);
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join(".git/spruce/check-output").join(c["id"].as_str().unwrap());
    assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
    clean("what is shown", &shown(&env, &dir, "t1"));
    assert!(shown(&env, &dir, "t1").contains(HARMLESS));
    let objects = all_objects(&env, &dir);
    clean("the objects here", &objects);
    assert!(!objects.contains(HARMLESS), "no object has the output");

    // there: the summary, and not a word of an output
    let v = env.ok(&other, &["branch", "show", "t1"])["checks"].clone();
    let got = &v["current"][0];
    assert_eq!((&got["id"], &got["outcome"], &got["link"]), (&c["id"], &json!("failure"), &c["link"]), "{v:#}");
    assert!(got.get("output").is_none(), "{v:#}");
    for (what, text) in [
        ("the remote", all_objects(&env, &env.root.join("remote.git"))),
        ("the other clone", all_objects(&env, &other)),
        ("the other clone's pages", shown(&env, &other, "t1")),
    ] {
        clean(what, &text);
        assert!(!text.contains(HARMLESS), "{what}: {text}");
    }
    let mut files = String::new();
    all_files(&other.join(".git/spruce"), &mut files);
    all_files(&env.root.join("remote.git"), &mut files);
    assert!(!files.contains(HARMLESS));
    // a name that would be masked is no name
    let (code, v) = env.spruce(&dir, &["check", "record", CUSTOM, "--outcome", "success"]);
    assert_eq!((code, &v["error"]["kind"]), (2, &json!("bad_check_name")));
    clean("the refusal", &v.to_string());
    let (code, out, err) = raw(&env, &dir, &["run", "--check", CUSTOM, "--", "true"]);
    assert_eq!(code, 2);
    clean("the refusal", &(out + &err));
}

#[test]
fn local_records_keep_results_until_they_are_published() {
    let (env, dir) = project();
    personal(&dir, "records = \"local\"", "push = \"all\"");
    env.ok(&env.root, &["clone", "remote.git", "other"]);
    let other = env.root.join("other");
    env.always_fetch(&other);
    let c = record_secrets(&env, &dir);
    assert_eq!(c["shared"], false, "{c:#}");
    let (_, out, _) = raw(&env, &dir, &["check", "record", "lint", "--outcome", "success"]);
    assert!(out.contains("only this clone has the result"), "{out}");
    env.ok(&dir, &["push"]);
    assert_eq!(env.ok(&dir, &["status"])["checks"]["current"].as_array().unwrap().len(), 2);
    let remote = env.root.join("remote.git");
    assert!(!all_objects(&env, &remote).contains("ci.example"));
    assert_eq!(env.ok(&other, &["branch", "show", "t1"])["checks"]["history"], json!([]));

    personal(&dir, "", "push = \"none\"");
    env.ok(&dir, &["records", "publish"]); // only says what would go
    assert_eq!(env.ok(&other, &["branch", "show", "t1"])["checks"]["history"], json!([]));
    env.ok(&dir, &["records", "publish", "--yes"]);
    let v = env.ok(&other, &["branch", "show", "t1"])["checks"].clone();
    assert_eq!(v["current"].as_array().unwrap().len(), 2, "{v:#}");
    for (what, text) in [
        ("the remote", all_objects(&env, &remote)),
        ("the other clone", all_objects(&env, &other)),
        ("the other clone's pages", shown(&env, &other, "t1")),
        ("the objects here", all_objects(&env, &dir)),
    ] {
        clean(what, &text);
        assert!(!text.contains(HARMLESS), "{what}: {text}");
    }
    assert!(shown(&env, &dir, "t1").contains(HARMLESS), "it is still here");
}

#[test]
fn a_public_remote_gets_no_results() {
    let (env, dir) = project();
    env.plain_remotes();
    personal(&dir, "", "");
    let c = record_secrets(&env, &dir);
    assert_eq!(c["shared"], false, "{c:#}");
    let (_, out, _) = raw(&env, &dir, &["check", "record", "lint", "--outcome", "success"]);
    assert!(out.contains("only this clone has the result"), "{out}");
    let there = all_objects(&env, &env.root.join("remote.git"));
    clean("the remote", &there);
    for word in [HARMLESS, "ci.example", "lint", "check success"] {
        assert!(!there.contains(word), "{word}");
    }
    // a fetch of the copies does not take them away, and they count where they are
    require(&dir, &["lint"]);
    env.ok(&dir, &["branch", "list"]);
    env.ok(&dir, &["ready"]);
    let v = env.ok(&dir, &["status"])["checks"].clone();
    assert_eq!((&v["missing"], v["current"].as_array().unwrap().len()), (&json!([]), 2), "{v:#}");
    env.ok(&dir, &["merge", "t1"]);
    let v = env.ok(&dir, &["branch", "show", "t1"]);
    assert_eq!((&v["status"], v["checks"]["history"].as_array().unwrap().len()), (&json!("merged"), 2), "{v:#}");
}

#[test]
fn safe_mode_refuses_what_it_would_have_to_mask() {
    let (env, dir) = project();
    let before = env.git(&dir, &["for-each-ref"]);
    let link = format!("https://ci.example/?x={SECRET}");
    for more in [&["--link", link.as_str()][..], &["--output", SECRET]] {
        let args = [&["--safe", "check", "record", "test", "--outcome", "failure"][..], more].concat();
        let (code, v) = env.spruce(&dir, &args);
        assert_ne!(code, 0);
        assert_eq!(v["error"]["kind"], "safe_blocked", "{v:#}");
        clean("the refusal", &v.to_string());
    }
    assert_eq!(env.git(&dir, &["for-each-ref"]), before);
    assert!(!dir.join(".git/spruce/check-output").exists());
    env.ok(&dir, &["--safe", "check", "record", "test", "--outcome", "success", "--link", "https://ci.example/7"]);
    let (code, _, err) = raw(&env, &dir, &["--safe", "run", "--check", "test", "--", "true"]);
    assert_eq!(code, 0, "{err}");
    // the check of the whole history knows the record
    env.ok(&dir, &["safe", "check", "--history"]);
}

// ---------- docs/ci.md ----------

fn document() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ci.md")).unwrap()
}

/// The first code block after `heading`.
fn block(doc: &str, heading: &str) -> String {
    let rest = doc.split(heading).nth(1).unwrap_or_else(|| panic!("{heading}"));
    let code = rest.split("\n```").nth(1).unwrap();
    code.split_once('\n').unwrap().1.to_string()
}

/// The script of a step of the workflow: `run: <line>` or `run: |` and its lines.
fn step(workflow: &str, name: &str) -> String {
    let rest = workflow.split(&format!("- name: {name}\n")).nth(1).unwrap_or_else(|| panic!("{name}"));
    let run = rest.split("run: ").nth(1).unwrap();
    let (first, more) = run.split_once('\n').unwrap();
    if first != "|" {
        return first.to_string();
    }
    let indent = " ".repeat(10);
    more.lines().map_while(|l| l.strip_prefix(&indent)).map(|l| format!("{l}\n")).collect()
}

/// A step as a runner runs it, with spruce and `more` (a folder of programs) in PATH.
fn runner(env: &Env, dir: &Path, script: &str, more: &Path) -> Command {
    let mut c = env.cmd("bash", dir, &["-e", "-c", script]);
    let bin = Path::new(env!("CARGO_BIN_EXE_spruce")).parent().unwrap();
    c.env("PATH", format!("{}:{}:{}", more.display(), bin.display(), github::path_with_gh()));
    c
}

fn program(dir: &Path, name: &str, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), text).unwrap();
    std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_documented_workflow() {
    let (env, dir) = project();
    require(&dir, &["test"]);
    let workflow = block(&document(), "### GitHub Actions: a private repository");
    // the code of the project does not get the token that may write
    let (test, recorder) = workflow.split_once("  record:\n").unwrap();
    assert!(test.contains("permissions:\n  contents: read\n") && !test.contains("write"), "{test}");
    assert!(recorder.contains("contents: write") && !recorder.contains("test.sh"), "{recorder}");
    let script = step(&workflow, "Record the result");
    assert!(!script.contains("${{"), "values come through the environment: {script}");
    for (attempt, exit) in [("1", 0), ("2", 7)] {
        program(&dir, "test.sh", &format!("#!/bin/sh\necho {HARMLESS}\nexit {exit}\n"));
        env.ok(&dir, &["commit", "--push"]);
        let sha = env.git(&dir, &["rev-parse", "HEAD"]);
        let ci = env.root.join(format!("runner{attempt}"));
        env.git(&env.root, &["clone", "-q", "remote.git", ci.to_str().unwrap()]);
        env.git(&ci, &["checkout", "-q", "--detach", &sha]);
        // the branch goes on while CI runs
        let next = push(&env, &dir, &format!("after {attempt}\n"));

        let (code, out, _) = said(runner(&env, &ci, &step(&workflow, "Test"), &env.root.join("none")));
        assert_eq!((code, out.trim()), (exit, HARMLESS), "the job ends as its command does");
        let result = if exit == 0 { "success" } else { "failure" };
        let run = |task: &str| {
            let mut c = runner(&env, &ci, &script, &env.root.join("none"));
            c.env("RESULT", result).env("GITHUB_REF_NAME", task).env("GITHUB_SHA", &sha);
            c.env("GITHUB_SERVER_URL", "https://github.com").env("GITHUB_REPOSITORY", "fixture/app");
            c.env("GITHUB_RUN_ID", "4711").env("GITHUB_RUN_ATTEMPT", attempt).env("GITHUB_ACTIONS", "true");
            said(c)
        };
        let (code, out, err) = run("t1");
        assert_eq!(code, i32::from(exit != 0), "{out}{err}");
        assert!(!out.contains("::warning::"), "{out}{err}");
        let v = env.ok(&dir, &["branch", "show", "t1"])["checks"].clone();
        let c = &v["history"][0];
        let url = format!("https://github.com/fixture/app/actions/runs/4711/attempts/{attempt}");
        assert_eq!((&c["name"], &c["outcome"], &c["task"]), (&json!("test"), &json!(result), &json!("t1")), "{v:#}");
        assert_eq!((&c["commit"], &c["link"]), (&json!(sha), &json!(url)), "{v:#}");
        assert_eq!(c["actor"], "github-actions[bot]");
        assert_eq!((&v["head"], &v["missing"]), (&json!(next), &json!(["test"])), "not of the commit after it");
        // a branch that is no task: said, and the outcome is what it was
        let (code, out, _) = run("no-task");
        assert_eq!(code, i32::from(exit != 0));
        assert!(out.contains("::warning::"), "{out}");
    }
    assert!(!all_objects(&env, &env.root.join("remote.git")).lines().any(|l| l == HARMLESS), "the log is no record");
}

#[test]
fn the_documented_way_for_a_public_repository() {
    let (env, dir) = project();
    env.plain_remotes();
    let script = block(&document(), "### GitHub Actions: a public repository");
    let head = env.git(&dir, &["rev-parse", "HEAD"]);
    let bin = env.root.join("bin");
    let says = env.root.join("says");
    // `gh run list` answers with what is in `says`, if it is asked for this commit; the rest is not known to it
    let gh = format!(
        "#!/bin/sh\ncase \"$*\" in\n\"run list --workflow checks.yml --commit {head} --limit 1 --json conclusion,url --jq \"*) cat {} ;;\n*) exit 1 ;;\nesac\n",
        says.display()
    );
    program(&bin, "gh", &gh);
    let run = |answer: &str| {
        std::fs::write(&says, answer).unwrap();
        let mut c = runner(&env, &dir, &script, &bin);
        c.args(["record-ci.sh", "t1"]);
        said(c)
    };
    for (n, result) in ["failure", "success"].into_iter().enumerate() {
        let url = format!("https://github.com/o/r/actions/runs/{n}");
        let (code, out, err) = run(&format!("{result} {url}\n"));
        assert_eq!(code, 0, "{out}{err}");
        let c = env.ok(&dir, &["status"])["checks"]["current"][0].clone();
        assert_eq!((&c["outcome"], &c["link"], &c["commit"]), (&json!(result), &json!(url), &json!(head)), "{c:#}");
    }
    // still going, cancelled, none at all: nothing to record
    for answer in [" https://github.com/o/r/actions/runs/9\n", "cancelled https://github.com/o/r/actions/runs/9\n", ""]
    {
        assert_eq!(run(answer).0, 1, "{answer:?}");
    }
    assert_eq!(env.ok(&dir, &["status"])["checks"]["history"].as_array().unwrap().len(), 2);
    let there = all_objects(&env, &env.root.join("remote.git"));
    assert!(!there.contains("actions/runs"), "nothing of it is published");
}

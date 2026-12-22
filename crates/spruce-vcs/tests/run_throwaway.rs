//! `spruce run`: a command in a throwaway worktree (decision d-0016).
mod common;
use common::*;
use std::time::{Duration, Instant};

/// A spruce repository with a task `t1` checked out: `a.txt` is "base" on main, "head" committed on t1, "dirty" in
/// the working tree; `sub/` exists, t1 added `sub/t.txt` and `new.txt`.
fn setup(env: &Env) -> PathBuf {
    let a = env.root.join("app");
    std::fs::create_dir_all(a.join("sub")).unwrap();
    std::fs::write(a.join("a.txt"), "base\n").unwrap();
    std::fs::write(a.join("sub/s.txt"), "s\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    env.ok(&a, &["start", "t1"]);
    std::fs::write(a.join("a.txt"), "head\n").unwrap();
    std::fs::write(a.join("new.txt"), "new\n").unwrap();
    std::fs::write(a.join("sub/t.txt"), "t\n").unwrap();
    env.ok(&a, &["commit"]);
    std::fs::write(a.join("a.txt"), "dirty\n").unwrap();
    a
}

/// Run spruce (no --json unless given); (exit code, stdout).
fn run(env: &Env, dir: &Path, args: &[&str]) -> (i32, String) {
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args).stdin(Stdio::null()).output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

fn worktrees(env: &Env, a: &Path) -> usize {
    env.ok(a, &["worktree"])["worktrees"].as_array().unwrap().len()
}

/// The JSON line spruce prints after the command's own output.
fn last_json(stdout: &str) -> Value {
    serde_json::from_str(stdout.lines().last().unwrap_or("")).unwrap_or(Value::Null)
}

/// Wait until `cond` holds (at most a minute).
fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !cond() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn committed_work_only_exit_code_and_cleanup() {
    let env = Env::new();
    let a = setup(&env);
    let (code, out) = run(&env, &a, &["run", "--", "sh", "-c", "pwd; cat a.txt; exit 3"]);
    assert_eq!(code, 3, "{out}");
    let mut lines = out.lines();
    let dir = PathBuf::from(lines.next().unwrap());
    assert!(dir.file_name().unwrap().to_string_lossy().starts_with("app-run-"), "{out}");
    assert_eq!(lines.next(), Some("head"), "the dirty change must not be there: {out}");
    assert!(!dir.exists());
    assert_eq!(worktrees(&env, &a), 1);
    // the dirty tree is untouched
    assert_eq!(std::fs::read_to_string(a.join("a.txt")).unwrap(), "dirty\n");

    // from a subdirectory the command runs in the same subdirectory
    let (code, out) = run(&env, &a.join("sub"), &["run", "--", "sh", "-c", "cat s.txt"]);
    assert_eq!((code, out.as_str()), (0, "s\n"));

    // a command that cannot start: 127, and still no worktree left
    let (code, _) = run(&env, &a, &["run", "--", "no-such-command-anywhere"]);
    assert_eq!(code, 127);
    assert_eq!(worktrees(&env, &a), 1);

    // the journal has one `run` event per run
    let v = env.ok(&a, &["journal", "list", "--session", "spruce-run"]);
    let evs = v["events"].as_array().unwrap();
    assert_eq!(evs.len(), 3, "{v:#}");
    assert!(evs.iter().all(|e| e["type"] == "run"));
    let v = env.ok(&a, &["journal", "show", "1", "--session", "spruce-run"]);
    let data = &v["event"]["data"];
    assert_eq!(data["exit"], 3, "{v:#}");
    assert_eq!(data["command"], json!(["sh", "-c", "pwd; cat a.txt; exit 3"]));
    assert_eq!(data["rev"], env.git(&a, &["rev-parse", "HEAD"]));
}

#[test]
fn rev_and_take_from_another_revision() {
    let env = Env::new();
    let a = setup(&env);
    // main does not have new.txt; t1 (a task name) gives it, and a.txt from HEAD
    let (code, out) =
        run(&env, &a, &["run", "--rev", "main", "--take", "t1:new.txt", "--", "sh", "-c", "cat a.txt new.txt"]);
    assert_eq!((code, out.as_str()), (0, "base\nnew\n"));
    // a folder
    let (code, out) = run(&env, &a, &["run", "--rev", "main", "--take", "t1:sub/", "--", "sh", "-c", "cat sub/t.txt"]);
    assert_eq!((code, out.as_str()), (0, "t\n"));
    // what the taken revision does not have is removed
    let script = "test ! -e new.txt && test ! -e sub/t.txt && cat a.txt sub/s.txt";
    let (code, out) = run(&env, &a, &["run", "--take", "main:new.txt", "--take", "main:sub", "--", "sh", "-c", script]);
    assert_eq!((code, out.as_str()), (0, "head\ns\n"));
    // bad revisions and bad takes make nothing
    let (code, _) = run(&env, &a, &["run", "--rev", "no-such-rev", "--", "true"]);
    assert_eq!(code, 2);
    let (code, _) = run(&env, &a, &["run", "--take", "main:no/such/path", "--", "true"]);
    assert_eq!(code, 2);
    let (code, _) = run(&env, &a, &["run", "--take", "nocolon", "--", "true"]);
    assert_eq!(code, 2);
    assert_eq!(worktrees(&env, &a), 1);
}

#[test]
fn keep_and_json() {
    let env = Env::new();
    let a = setup(&env);
    let (code, out) = run(&env, &a, &["run", "--keep", "--", "true"]);
    assert_eq!(code, 0);
    let kept = PathBuf::from(out.trim());
    assert!(kept.join("a.txt").exists(), "{out}");
    // unlocked: an ordinary worktree, removed the ordinary way
    assert!(!env.git(&a, &["worktree", "list", "--porcelain"]).contains("locked"));
    env.ok(&a, &["worktree", "remove", kept.to_str().unwrap()]);

    let (code, out) = run(&env, &a, &["--json", "run", "--take", "main:a.txt", "--", "sh", "-c", "echo hello; exit 4"]);
    assert_eq!(code, 4);
    assert_eq!(out.lines().next(), Some("hello"));
    let v = last_json(&out);
    assert_eq!(v["ok"], true, "{out}");
    assert_eq!(v["rev"], env.git(&a, &["rev-parse", "HEAD"]));
    assert_eq!(
        v["takes"],
        json!([{ "rev": "main", "commit": env.git(&a, &["rev-parse", "origin/main"]), "path": "a.txt" }])
    );
    assert_eq!(v["exit"], 4);
    assert!(v["seconds"].as_f64().is_some());
    assert_eq!(v["kept"], false);
    assert!(!Path::new(v["dir"].as_str().unwrap()).exists());
}

/// Start `spruce run` with a command that writes its directory to `ready` and then blocks on stdin.
fn start_blocked(env: &Env, a: &Path, ready: &Path) -> std::process::Child {
    let script = "pwd > \"$0.tmp\" && mv \"$0.tmp\" \"$0\"; exec cat";
    let args = ["run", "--", "sh", "-c", script, ready.to_str().unwrap()];
    let child = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), a, &args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("the command to start", || ready.exists());
    child
}

fn kill(pid: u32, sig: &str) {
    assert!(Command::new("kill").args([sig, &pid.to_string()]).status().unwrap().success());
}

#[test]
fn sigterm_goes_to_the_command_and_the_worktree_goes_away() {
    let env = Env::new();
    let a = setup(&env);
    let ready = env.root.join("ready");
    let mut child = start_blocked(&env, &a, &ready);
    let dir = PathBuf::from(std::fs::read_to_string(&ready).unwrap().trim());
    assert!(dir.exists());
    // while it runs, prune leaves it alone
    let v = env.ok(&a, &["worktree", "prune"]);
    assert_eq!(v["kept"][0]["path"], dir.to_str().unwrap(), "{v:#}");
    assert_eq!(v["kept"][0]["kind"], "running", "{v:#}");
    env.ok(&a, &["worktree", "prune", "--auto"]);
    assert!(dir.exists());

    // (`wait` closes the stdin it still has, and cat would end by that when it is faster than the signal)
    let _stdin = child.stdin.take();
    kill(child.id(), "-TERM");
    // cat ends by the forwarded SIGTERM (stdin is still open): 128 + 15
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(143));
    assert!(!dir.exists());
    assert_eq!(worktrees(&env, &a), 1);
}

#[test]
fn prune_removes_a_worktree_whose_run_was_killed() {
    let env = Env::new();
    let a = setup(&env);
    let ready = env.root.join("ready");
    let mut child = start_blocked(&env, &a, &ready);
    let dir = PathBuf::from(std::fs::read_to_string(&ready).unwrap().trim());
    kill(child.id(), "-KILL");
    child.wait().unwrap();
    drop(child.stdin.take()); // the orphaned cat ends
    assert!(dir.exists());
    let v = env.ok(&a, &["worktree", "prune", "--dry-run"]);
    assert_eq!(v["removed"][0]["path"], dir.to_str().unwrap(), "{v:#}");
    // the background prune removes it too, at any age
    env.ok(&a, &["worktree", "prune", "--auto"]);
    assert!(!dir.exists());
    assert_eq!(worktrees(&env, &a), 1);
}

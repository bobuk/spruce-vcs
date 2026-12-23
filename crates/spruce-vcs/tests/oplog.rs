//! The operation log: what spruce operations moved, and `spruce op undo`.

mod common;
use common::*;

fn task(env: &Env, dir: &Path, name: &str) {
    env.ok(dir, &["start", "--name", name, &format!("task {name}")]);
    std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
    env.ok(dir, &["commit"]);
    env.ok(dir, &["finish", "--desc", &format!("Add {name}")]);
}

fn ops(env: &Env, dir: &Path) -> Vec<Value> {
    env.ok(dir, &["op", "log", "-n", "50"])["ops"].as_array().unwrap().clone()
}

#[test]
fn every_operation_is_logged_and_a_remote_merge_is_undone_by_a_revert() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    task(&env, &dir, "t1");
    env.ok(&dir, &["merge", "t1"]);
    let log = ops(&env, &dir);
    let names: Vec<&str> = log.iter().map(|o| o["op"].as_str().unwrap()).collect();
    assert_eq!(names, ["merge", "finish", "commit", "start"], "{log:?}");
    assert_eq!(log[0]["seq"], 4);
    let refs = log[0]["refs"].as_array().unwrap();
    assert!(refs.iter().any(|r| r["ref"] == "refs/heads/main" && r["scope"] == "remote"), "{refs:?}");
    // read-only commands leave nothing
    env.ok(&dir, &["status"]);
    env.ok(&dir, &["branch", "list"]);
    assert_eq!(ops(&env, &dir).len(), 4);

    // undo the merge: main on the remote gets a revert landing, the branch is open again, verify stays clean
    let main_before = env.git(&dir, &["rev-parse", "refs/remotes/origin/main"]);
    let u = env.ok(&dir, &["op", "undo"]);
    assert_eq!(u["undid"], 4, "{u:#}");
    let main_after = env.git(&dir, &["rev-parse", "refs/remotes/origin/main"]);
    assert_eq!(env.git(&dir, &["rev-parse", &format!("{main_after}^")]), main_before, "main only moves forward");
    assert!(env.git(&dir, &["ls-tree", "--name-only", &main_after]).lines().all(|f| f != "t1.txt"));
    let b = env.ok(&dir, &["branch", "show", "t1"]);
    assert_eq!(b["status"], "open", "{b:#}");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
    // it can be landed again, once somebody says that it is ready again
    let (code, v) = env.spruce(&dir, &["merge", "t1"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (9, Some("merge_policy")), "{v:#}");
    env.ok(&dir, &["switch", "t1"]);
    env.ok(&dir, &["ready"]);
    env.ok(&dir, &["merge", "t1"]);
    assert!(env.git(&dir, &["ls-tree", "--name-only", "refs/remotes/origin/main"]).contains("t1.txt"));
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
    let log = ops(&env, &dir);
    assert_eq!(log.iter().find(|o| o["op"] == "undo").unwrap()["undoes"], 4);
    assert_eq!(log.iter().find(|o| o["seq"] == 4).unwrap()["undone_by"], 5);
    let (code, v) = env.spruce(&dir, &["op", "undo", "4"]);
    assert_eq!(code, 2, "already undone: {v:#}");
}

#[test]
fn undo_puts_local_and_remote_refs_back_and_refuses_when_they_moved() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "t2", "two"]);
    std::fs::write(dir.join("b.txt"), "b").unwrap();
    let base = env.git(&dir, &["rev-parse", "HEAD"]);
    env.ok(&dir, &["commit"]);
    // undo the checkpoint: the branch (checked out here) goes back with its files
    env.ok(&dir, &["op", "undo"]);
    assert_eq!(env.git(&dir, &["rev-parse", "HEAD"]), base);
    assert!(!dir.join("b.txt").exists());
    // redo it: undo the undo
    let last = ops(&env, &dir)[0]["seq"].as_u64().unwrap();
    env.ok(&dir, &["op", "undo", &last.to_string()]);
    assert!(dir.join("b.txt").exists());
    // a ref that moved since blocks the undo of an older operation
    let commit_op = ops(&env, &dir)[0]["seq"].as_u64().unwrap(); // the redo
    std::fs::write(dir.join("c.txt"), "c").unwrap();
    env.ok(&dir, &["commit"]);
    let (code, v) = env.spruce(&dir, &["op", "undo", &commit_op.to_string()]);
    assert_eq!(code, 5, "{v:#}");
    assert_eq!(v["error"]["kind"], "moved_since");
    // undo of start removes the branch here and on the remote
    env.ok(&dir, &["switch", "--detach"]);
    let start_op = ops(&env, &dir).iter().find(|o| o["op"] == "start").unwrap()["seq"].as_u64().unwrap();
    let (code, _) = env.spruce(&dir, &["op", "undo", &start_op.to_string()]);
    assert_eq!(code, 5, "the branch moved after start");
    // close + undo reopens it
    env.ok(&dir, &["close", "t2"]);
    env.ok(&dir, &["op", "undo"]);
    assert_eq!(env.ok(&dir, &["branch", "show", "t2"])["status"], "open");
    assert!(!env.git(&dir, &["ls-remote", "../remote.git", "refs/heads/t2"]).is_empty());
}

#[test]
fn local_main_merge_is_rewound() {
    let env = Env::new();
    env.ok(&env.root, &["init", "solo", "--local-main"]);
    let dir = env.root.join("solo");
    let main0 = env.git(&dir, &["rev-parse", "refs/heads/main"]);
    task(&env, &dir, "t3");
    env.ok(&dir, &["merge", "t3"]);
    assert_ne!(env.git(&dir, &["rev-parse", "refs/heads/main"]), main0);
    env.ok(&dir, &["op", "undo"]);
    assert_eq!(env.git(&dir, &["rev-parse", "refs/heads/main"]), main0, "a local main is simply rewound");
    let b = env.ok(&dir, &["branch", "show", "t3"]);
    assert_eq!(b["status"], "open");
    assert_eq!(b["ready"], true, "back to ready, as before the merge");
}

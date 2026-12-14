//! `spruce split`: move some paths' changes of a task into a new task; both stay open and land separately.

mod common;
use common::*;

fn names(env: &Env, dir: &Path, range: &str) -> Vec<String> {
    env.git(dir, &["diff", "--name-only", range]).lines().map(String::from).collect()
}

#[test]
fn split_moves_paths_into_a_new_task() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "t", "task"]);
    std::fs::create_dir_all(dir.join("dir")).unwrap();
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    std::fs::write(dir.join("dir/c.txt"), "c\n").unwrap();
    env.ok(&dir, &["journal", "record", "--type", "tool", "--session", "sess-s", "--summary", "Wrote a b c"]);
    env.ok(&dir, &["commit", "--push"]);
    let (code, v) = env.spruce(&dir, &["split", "t", "--paths", "nothing.txt", "--name", "x", "X"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("nothing_to_split")));

    let v = env.ok(&dir, &["split", "t", "--paths", "a.txt", "dir", "--name", "t-a", "Part A"]);
    assert_eq!(v["moved"], json!(["a.txt", "dir/c.txt"]), "{v:#}");
    assert_eq!(v["kept"], json!(["b.txt"]));
    // the checked-out worktree moved with the branch, clean
    assert!(!dir.join("a.txt").exists() && !dir.join("dir/c.txt").exists() && dir.join("b.txt").exists());
    assert!(env.git(&dir, &["status", "--porcelain"]).is_empty());
    assert_eq!(env.git(&dir, &["rev-parse", "HEAD"]), env.git(&dir, &["rev-parse", "origin/t"]));
    assert_eq!(names(&env, &dir, "origin/main...origin/t-a"), ["a.txt", "dir/c.txt"]);
    assert_eq!(names(&env, &dir, "origin/main...origin/t"), ["b.txt"]);
    let list = env.ok(&dir, &["branch", "list"]);
    let ta = list["branches"].as_array().unwrap().iter().find(|b| b["name"] == "t-a").unwrap().clone();
    assert_eq!(ta["split_from"], "t");
    assert_eq!(ta["description"], "Part A");
    let (_, page) = env.viewer(&dir, true).get("/branch/t-a");
    assert!(page.contains("split from <a href=\"/branch/t\">") && page.contains("Wrote a b c"), "{page}");

    // a branch that is not checked out; and a dirty moved file refuses
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "u", "u"]);
    std::fs::write(dir.join("x.txt"), "x\n").unwrap();
    std::fs::write(dir.join("y.txt"), "y\n").unwrap();
    env.ok(&dir, &["commit", "--push"]);
    std::fs::write(dir.join("x.txt"), "dirty\n").unwrap();
    let (code, v) = env.spruce(&dir, &["split", "u", "--paths", "x.txt", "--name", "u-x", "X"]);
    assert_eq!(code, 4, "{v:#}");
    assert!(env.git(&dir, &["branch", "--list", "u-x"]).trim().is_empty());
    std::fs::write(dir.join("x.txt"), "x\n").unwrap();
    env.ok(&dir, &["switch", "t"]);
    let v = env.ok(&dir, &["split", "u", "--paths", "x.txt", "--name", "u-x", "X"]);
    assert_eq!(v["moved"], json!(["x.txt"]));
    assert_eq!(names(&env, &dir, "origin/main...u"), ["y.txt"]);
    assert_eq!(env.git(&dir, &["rev-parse", "u"]), env.git(&dir, &["rev-parse", "origin/u"]));

    // all of them land separately
    for b in ["t-a", "t", "u-x", "u"] {
        env.ok(&dir, &["switch", b]);
        env.ok(&dir, &["finish", "--desc", b]);
        env.ok(&dir, &["merge", b]);
    }
    for f in ["a.txt", "b.txt", "dir/c.txt", "x.txt", "y.txt"] {
        assert!(!env.git(&dir, &["ls-tree", "origin/main", f]).trim().is_empty(), "{f} landed");
    }
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
}

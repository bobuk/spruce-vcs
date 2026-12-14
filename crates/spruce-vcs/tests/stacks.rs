//! Stacked tasks: `start --on PARENT`, follow the parent, land after it (restack onto main or `merge --stack`).

mod common;
use common::*;

fn files_vs_main(env: &Env, dir: &Path) -> String {
    env.git(dir, &["diff", "--name-only", "origin/main...HEAD"])
}

#[test]
fn a_stacked_branch_follows_its_parent_and_restacks_after_it_lands() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "p", "parent"]);
    std::fs::write(dir.join("a.txt"), "a1\n").unwrap();
    env.ok(&dir, &["commit", "--push"]);
    let v = env.ok(&dir, &["start", "--on", "p", "--name", "c", "child"]);
    assert_eq!(v["parent"], "p");
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "a1\n", "starts at the parent's head");
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Child"]);
    let (code, v) = env.spruce(&dir, &["merge", "c"]);
    assert_eq!(code, 2, "{v:#}");
    assert_eq!(v["error"]["kind"], "parent_open");
    let list = env.ok(&dir, &["branch", "list"]);
    let c = list["branches"].as_array().unwrap().iter().find(|b| b["name"] == "c").unwrap().clone();
    assert_eq!(c["parent"], "p");
    {
        let v = env.viewer(&dir, true);
        let (_, page) = v.get("/branch/p");
        assert!(page.contains("Stack") && page.contains("stacked on this") && page.contains("/branch/c"), "{page}");
        let (_, page) = v.get("/branch/c");
        assert!(page.contains("b.txt") && !page.contains("a.txt"), "{page}");
    }
    // the parent moves on; the child follows with pull
    env.ok(&dir, &["switch", "p"]);
    std::fs::write(dir.join("a.txt"), "a2\n").unwrap();
    env.ok(&dir, &["commit", "--push"]);
    env.ok(&dir, &["switch", "c"]);
    env.ok(&dir, &["pull"]);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "a2\n");
    // main moves too (another task), then the parent lands
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "x", "x"]);
    std::fs::write(dir.join("x.txt"), "x\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "X"]);
    env.ok(&dir, &["merge", "x"]);
    env.ok(&dir, &["switch", "p"]);
    env.ok(&dir, &["finish", "--desc", "Parent"]);
    env.ok(&dir, &["merge", "p"]);
    env.ok(&dir, &["switch", "c"]);
    let st = env.ok(&dir, &["status"]);
    assert_eq!(st["parent"]["status"], "merged", "{st:#}");
    // restack: only the child's own change is left against main
    env.ok(&dir, &["pull"]);
    assert_eq!(files_vs_main(&env, &dir).trim(), "b.txt");
    assert!(dir.join("x.txt").exists());
    let st = env.ok(&dir, &["status"]);
    assert!(st["parent"].is_null());
    env.ok(&dir, &["finish", "--desc", "Child"]);
    let m = env.ok(&dir, &["merge", "c"]);
    let landed = env.git(&dir, &["show", "--name-only", "--format=", m["commit"].as_str().unwrap()]);
    assert_eq!(landed.trim(), "b.txt");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
}

#[test]
fn merge_stack_and_merging_a_child_without_restacking() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    // merge --stack lands the parent, then the child
    env.ok(&dir, &["start", "--name", "p", "parent"]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Parent"]);
    env.ok(&dir, &["start", "--on", "p", "--name", "c", "child"]);
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Child"]);
    let v = env.ok(&dir, &["merge", "--stack", "c"]);
    assert_eq!(v["merged"], json!(["p", "c"]), "{v:#}");
    let landed = env.git(&dir, &["show", "--name-only", "--format=", v["landings"][1]["commit"].as_str().unwrap()]);
    assert_eq!(landed.trim(), "b.txt");
    // a child merged after its parent landed, without a restack: only its own changes land, and the parent's
    // later fix is not undone
    env.ok(&dir, &["start", "--name", "q", "parent 2"]);
    std::fs::write(dir.join("q.txt"), "q1\n").unwrap();
    env.ok(&dir, &["commit", "--push"]);
    env.ok(&dir, &["start", "--on", "q", "--name", "d", "child 2"]);
    std::fs::write(dir.join("d.txt"), "d\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Child 2"]);
    env.ok(&dir, &["switch", "q"]);
    std::fs::write(dir.join("q.txt"), "q2\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Parent 2"]);
    env.ok(&dir, &["merge", "q"]);
    let v = env.ok(&dir, &["merge", "d"]);
    let landed = env.git(&dir, &["show", "--name-only", "--format=", v["commit"].as_str().unwrap()]);
    assert_eq!(landed.trim(), "d.txt");
    assert_eq!(env.git(&dir, &["show", "origin/main:q.txt"]).trim(), "q2");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);
    // stacking on a merged branch is refused
    let (code, _) = env.spruce(&dir, &["start", "--on", "q", "late"]);
    assert_eq!(code, 2);
}

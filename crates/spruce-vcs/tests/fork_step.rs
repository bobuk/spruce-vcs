//! `spruce start --from-step N`: a new task from the working tree of a journal step (and the viewer's form).

mod common;
use common::*;

#[test]
fn start_a_branch_from_a_journal_step() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "t", "task"]);
    let main = env.git(&dir, &["rev-parse", "origin/main"]).trim().to_string();
    let rec = |summary: &str| {
        env.ok(&dir, &["journal", "record", "--type", "tool", "--session", "sess-f", "--summary", summary])
    };
    std::fs::write(dir.join("a.txt"), "v1\n").unwrap();
    rec("one");
    std::fs::write(dir.join("a.txt"), "v2\n").unwrap();
    rec("two");
    std::fs::write(dir.join("a.txt"), "v3\n").unwrap();
    env.ok(&dir, &["commit", "--push"]);

    let v = env.ok(&dir, &["start", "--from-step", "1", "--session", "sess-f", "--name", "alt", "Alternative"]);
    assert_eq!(v["forked_from"], json!({ "session": "sess-f", "step": 1 }), "{v:#}");
    assert_eq!(v["base"], main);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v1\n");
    assert_eq!(env.git(&dir, &["rev-parse", "HEAD^"]).trim(), main, "one checkpoint on main");
    let list = env.ok(&dir, &["branch", "list"]);
    let alt = list["branches"].as_array().unwrap().iter().find(|b| b["name"] == "alt").unwrap().clone();
    assert_eq!(alt["forked_from"]["step"], 1);
    let (code, v) = env.spruce(&dir, &["start", "--from-step", "0", "--session", "sess-f", "nothing"]);
    assert_eq!(code, 2, "{v:#}");
    assert_eq!(v["error"]["kind"], "no_snapshot");

    // the viewer: a form on the step page; the branch is created without checking it out
    let srv = env.viewer(&dir, false);
    let (code, page) = srv.get("/journal/sess-f/2");
    assert!(code == 200 && page.contains("Start a branch from here"), "{page}");
    let (code, loc) = srv.post("/journal/sess-f/2/fork", &page, &[("summary", "From two")]);
    assert_eq!(code, 303);
    assert!(loc.starts_with("/branch/from-two?flash="), "{loc}");
    assert_eq!(env.git(&dir, &["show", "from-two:a.txt"]).trim(), "v2");
    assert_eq!(env.git(&dir, &["branch", "--show-current"]).trim(), "alt");
    let (_, page) = srv.get(&loc);
    assert!(page.contains("step 2 of sess-f") && page.contains("spruce switch from-two"), "{page}");
    drop(srv);
    let ro = env.viewer(&dir, true);
    let (_, page) = ro.get("/journal/sess-f/2");
    assert!(!page.contains("Start a branch from here"));
    assert_eq!(ro.post("/journal/sess-f/2/fork", &page, &[]).0, 403);
}

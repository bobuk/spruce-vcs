//! Task revisions and interdiff: each ready at a new head is a revision; the interdiff leaves main's changes out.

mod common;
use common::*;

#[test]
fn revisions_and_interdiff_without_mains_changes() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "t", "task"]);
    std::fs::write(dir.join("f.txt"), "first\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Task"]);
    let (code, v) = env.spruce(&dir, &["branch", "interdiff"]);
    assert_eq!(code, 2, "one revision, nothing to compare: {v:#}");
    env.ok(&dir, &["review", "t", "--request-changes", "-m", "say second"]);
    // main moves meanwhile: another task lands g.txt
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "other", "other"]);
    std::fs::write(dir.join("g.txt"), "from main\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Other"]);
    env.ok(&dir, &["merge", "other"]);
    env.ok(&dir, &["switch", "t"]);
    env.ok(&dir, &["pull"]);
    std::fs::write(dir.join("f.txt"), "second\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Task, reworked"]);
    // finishing again at the same head adds nothing
    env.ok(&dir, &["finish"]);
    let r = env.ok(&dir, &["branch", "revisions"]);
    let revs = r["revisions"].as_array().unwrap();
    assert_eq!(revs.len(), 2, "{r:#}");
    assert_ne!(revs[0]["desc"], revs[1]["desc"], "description changed");
    assert_ne!(revs[0]["base"], revs[1]["base"], "main moved between the rounds");
    // default: the reviewed head → now; g.txt (from main) is not part of it
    let d = env.ok(&dir, &["branch", "interdiff"]);
    assert_eq!(d["files"], json!(["f.txt"]), "{d:#}");
    assert_eq!(d["rebased"], true);
    assert_eq!(d["from"]["n"], 1);
    assert!(d["diff"].as_str().unwrap().contains("+second"));
    let d = env.ok(&dir, &["branch", "interdiff", "t", "--from", "1", "--to", "2"]);
    assert_eq!(d["files"], json!(["f.txt"]));
    // the plain diff between the heads would include g.txt
    let plain =
        env.git(&dir, &["diff", "--name-only", revs[0]["head"].as_str().unwrap(), revs[1]["head"].as_str().unwrap()]);
    assert!(plain.contains("g.txt"));
    let (code, _) = env.spruce(&dir, &["branch", "interdiff", "--from", "9"]);
    assert_eq!(code, 2);
    // the viewer: revisions card, and the interdiff page
    let v = env.viewer(&dir, true);
    let (code, page) = v.get("/branch/t");
    assert!(code == 200 && page.contains("Revisions · 2") && page.contains("interdiff=1..2"), "branch page");
    let (_, page) = v.get("/branch/t?interdiff=1..2");
    assert!(page.contains("Interdiff: revision 1 → revision 2") && page.contains("f.txt") && !page.contains("g.txt</"));
}

//! Conflicts as state: a pull that conflicts commits the files with markers and records them in the metadata;
//! the branch keeps working, cannot be readied or merged until `spruce resolve`.

mod common;
use common::*;

/// Two clones; `a` lands a change to `f.txt` while `b` edits the same line on its branch.
fn setup(env: &Env) -> (PathBuf, PathBuf) {
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let a = env.root.join("a");
    let b = env.root.join("b");
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    env.ok(&a, &["start", "--name", "base", "base"]);
    std::fs::write(a.join("f.txt"), "one\ntwo\n").unwrap();
    std::fs::write(a.join("g.txt"), "g\n").unwrap();
    env.ok(&a, &["finish", "--desc", "base"]);
    env.ok(&a, &["merge", "base"]);
    env.ok(&b, &["start", "--name", "mine", "mine"]);
    std::fs::write(b.join("f.txt"), "one from mine\ntwo\n").unwrap();
    std::fs::write(b.join("g.txt"), "g mine\n").unwrap();
    env.ok(&b, &["commit", "--push"]);
    env.ok(&a, &["start", "--name", "theirs", "theirs"]);
    std::fs::write(a.join("f.txt"), "one from theirs\ntwo\n").unwrap();
    std::fs::write(a.join("g.txt"), "g theirs\n").unwrap();
    env.ok(&a, &["finish", "--desc", "theirs"]);
    env.ok(&a, &["merge", "theirs"]);
    (a, b)
}

#[test]
fn a_conflicting_pull_is_a_checkpoint_and_blocks_ready_until_resolved() {
    let env = Env::new();
    let (_, b) = setup(&env);
    let v = env.ok(&b, &["pull"]);
    let paths: Vec<&str> = v["conflicts"].as_array().unwrap().iter().map(|c| c["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["f.txt", "g.txt"], "{v:#}");
    let c = &v["conflicts"][0];
    assert!(c["base"].as_str().unwrap().len() == 40 && c["ours"] != c["theirs"] && c["markers"] == true);
    assert_eq!(c["with"], "main");
    // no merge in progress: the conflicted state is committed, the worktree is clean
    assert!(env.git(&b, &["status", "--porcelain"]).is_empty());
    assert!(std::fs::read_to_string(b.join("f.txt")).unwrap().contains("<<<<<<<"));
    let st = env.ok(&b, &["status"]);
    assert_eq!(st["merge_in_progress"], false);
    assert_eq!(st["unresolved_conflicts"].as_array().unwrap().len(), 2, "{st:#}");
    let list = env.ok(&b, &["branch", "list"]);
    let me = list["branches"].as_array().unwrap().iter().find(|x| x["name"] == "mine").unwrap().clone();
    assert_eq!(me["conflicts"].as_array().unwrap().len(), 2);
    // the agent keeps working
    std::fs::write(b.join("new.txt"), "more work\n").unwrap();
    env.ok(&b, &["commit"]);
    // finish / ready / merge / pull refused
    for args in [&["finish", "--desc", "mine"][..], &["merge", "mine"][..], &["pull"][..]] {
        let (code, v) = env.spruce(&b, args);
        assert_eq!(code, 5, "{args:?}: {v:#}");
        assert_eq!(v["error"]["kind"], "unresolved_conflicts", "{args:?}");
    }
    // fix one file by hand: a checkpoint clears it; the other needs `resolve`
    std::fs::write(b.join("f.txt"), "one from both\ntwo\n").unwrap();
    let v = env.ok(&b, &["commit"]);
    assert_eq!(v["resolved"], json!(["f.txt"]));
    let (code, _) = env.spruce(&b, &["resolve", "g.txt"]);
    assert_eq!(code, 5, "markers still in g.txt");
    let (code, _) = env.spruce(&b, &["resolve", "nope.txt"]);
    assert_eq!(code, 2);
    std::fs::write(b.join("g.txt"), "g both\n").unwrap();
    let v = env.ok(&b, &["resolve"]);
    assert_eq!(v["resolved"], json!(["g.txt"]));
    assert_eq!(v["remaining"], json!([]));
    env.ok(&b, &["finish", "--desc", "mine"]);
    env.ok(&b, &["merge", "mine"]);
    assert_eq!(env.ok(&b, &["verify"])["violations"], 0);
}

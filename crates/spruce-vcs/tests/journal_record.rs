//! `spruce journal record -`: one step as JSON on stdin, for programs without hooks.

mod common;
use common::*;

#[test]
fn record_a_step_from_stdin() {
    let env = Env::new();
    let a = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&a, &["start", "--name", "ext", "External"]);
    std::fs::create_dir_all(a.join("cache")).unwrap();
    std::fs::write(a.join("cache/big.bin"), "x").unwrap();
    std::fs::write(a.join("src.txt"), "code").unwrap();
    let step = json!({ "kind": "tool", "summary": "ran tests", "agent": "ci-runner",
                       "data": { "run_id": "r-7", "turn": 3 }, "worktree": ".", "exclude": ["cache"] });
    let (code, v) = env.spruce_in(&a, &["journal", "record", "--session", "S-1", "-"], Some(&step.to_string()));
    assert_eq!(code, 0, "{v:#}");
    let ev = &v["event"];
    assert_eq!((ev["seq"].as_u64(), ev["type"].as_str(), ev["branch"].as_str()), (Some(1), Some("tool"), Some("ext")));
    let snap = ev["snapshot"].as_str().unwrap();
    let files = env.git(&a, &["ls-tree", "-r", "--name-only", snap]);
    assert!(files.contains("src.txt") && !files.contains("cache/"), "{files}");
    let list = env.ok(&a, &["journal", "--session", "S-1"]);
    assert_eq!(list["events"][0]["summary"], "ran tests");
    let shown = env.ok(&a, &["journal", "show", "1", "--session", "S-1"]);
    assert_eq!(shown["event"]["agent"], "ci-runner");
    assert_eq!(shown["event"]["data"]["run_id"], "r-7");
    // bad input is a usage error
    let (code, v) = env.spruce_in(&a, &["journal", "record", "-"], Some("{\"kind\": \"tool\"}"));
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("no_session")), "{v:#}");
}

#[test]
fn journal_record_step_tree() {
    let env = Env::new();
    let a = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&a, &["start", "--name", "ext", "External"]);
    let base = env.git(&a, &["rev-parse", "HEAD"]);
    // three commits kept under refs/cm/history/t/<n>, the worktree back where it was
    for (n, (text, extra)) in [("one\n", None), ("two\n", Some("b.txt")), ("three\n", Some("c.txt"))].iter().enumerate()
    {
        std::fs::write(a.join("a.txt"), text).unwrap();
        if let Some(f) = extra {
            std::fs::write(a.join(f), *f).unwrap();
        }
        env.git(&a, &["add", "-A"]);
        env.git(&a, &["commit", "-q", "-m", &format!("step {}", n + 1)]);
        env.git(&a, &["update-ref", &format!("refs/cm/history/t/{}", n + 1), "HEAD"]);
    }
    env.git(&a, &["reset", "-q", "--hard", &base]);
    let tree = |r: &str| env.git(&a, &["rev-parse", &format!("{r}^{{tree}}")]);
    for n in 1..=3 {
        let step = json!({ "kind": "checkpoint", "tree": format!("refs/cm/history/t/{n}"),
                           "time": format!("2026-01-0{n}T10:00:00Z"), "branch": "ext" });
        let (code, v) = env.spruce_in(&a, &["journal", "record", "--session", "S", "-"], Some(&step.to_string()));
        assert_eq!(code, 0, "{v:#}");
        assert_eq!((v["event"]["seq"].as_u64(), v["event"]["branch"].as_str()), (Some(n), Some("ext")), "{v:#}");
    }
    let list = env.ok(&a, &["journal", "--session", "S"]);
    let times: Vec<&str> = list["events"].as_array().unwrap().iter().map(|e| e["time"].as_str().unwrap()).collect();
    assert_eq!(times, ["2026-01-01T10:00:00Z", "2026-01-02T10:00:00Z", "2026-01-03T10:00:00Z"], "{list:#}");
    let d = env.ok(&a, &["journal", "diff", "2", "--session", "S"]);
    let want = env.git(&a, &["diff", &tree("refs/cm/history/t/1"), &tree("refs/cm/history/t/2")]);
    assert_eq!(d["diff"].as_str().unwrap().trim_end(), want, "{d:#}");
    env.ok(&a, &["restore", "--step", "2", "--session", "S"]);
    assert_eq!(std::fs::read_to_string(a.join("a.txt")).unwrap(), "two\n");
    assert!(a.join("b.txt").exists() && !a.join("c.txt").exists());
    env.git(&a, &["add", "-A"]);
    assert_eq!(env.git(&a, &["write-tree"]), tree("refs/cm/history/t/2"));
    // a tree that is not there (restore recorded its undo step in S)
    let before = env.ok(&a, &["journal", "--session", "S"]);
    let step = json!({ "kind": "checkpoint", "tree": "refs/cm/history/t/9" });
    let (code, v) = env.spruce_in(&a, &["journal", "record", "--session", "S", "-"], Some(&step.to_string()));
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_tree")), "{v:#}");
    assert_eq!(env.ok(&a, &["journal", "--session", "S"]), before);
}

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

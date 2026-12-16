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
fn ignored_excludes_snapshot() {
    let env = Env::new();
    let a = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&a, &["start", "--name", "ign", "Ignored excludes"]);
    std::fs::write(a.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    for d in ["target/debug", "node_modules/pkg", "a/target", "secret"] {
        std::fs::create_dir_all(a.join(d)).unwrap();
    }
    std::fs::write(a.join("target/debug/app"), "bin").unwrap();
    std::fs::write(a.join("node_modules/pkg/index.js"), "js").unwrap();
    std::fs::write(a.join("a/target/x"), "x").unwrap();
    std::fs::write(a.join("a/keep.txt"), "a").unwrap();
    std::fs::write(a.join("secret/key.pem"), "k").unwrap();
    let excludes = ["target/**", "**/target/**", "target", "target/", "./target", "node_modules/**"];
    let mut sets: Vec<Vec<&str>> = excludes.iter().map(|e| vec![*e]).collect();
    sets.push(excludes.to_vec());
    let mut all = excludes.to_vec();
    all.push("secret");
    sets.push(all);
    let mut last = (0, String::new());
    for (n, set) in sets.iter().enumerate() {
        std::fs::write(a.join("src.txt"), format!("code {n}")).unwrap();
        let step = json!({ "kind": "tool", "summary": format!("step {n}"), "worktree": ".", "exclude": set });
        let (code, v) = env.spruce_in(&a, &["journal", "record", "--session", "S-1", "-"], Some(&step.to_string()));
        assert_eq!(code, 0, "{set:?}: {v:#}");
        let snap = v["event"]["snapshot"].as_str().unwrap().to_string();
        let files = env.git(&a, &["ls-tree", "-r", "--name-only", &snap]);
        assert!(files.contains("src.txt") && files.contains("a/keep.txt"), "{set:?}: {files}");
        for f in files.lines() {
            assert!(!f.starts_with("target/") && !f.starts_with("node_modules/") && !f.starts_with("a/target/"), "{f}");
        }
        assert_eq!(files.contains("secret/key.pem"), !set.contains(&"secret"), "{set:?}: {files}");
        last = (v["event"]["seq"].as_u64().unwrap(), snap);
    }
    let step = last.0.to_string();
    let v = env.ok(&a, &["restore", "--step", &step, "--session", "S-1"]);
    assert_eq!(v["snapshot"].as_str(), Some(last.1.as_str()), "{v:#}");
    env.ok(&a, &["restore", "--step", &step, "--session", "S-1", "target"]);
    assert!(a.join("target/debug/app").exists(), "ignored files are left alone");
}

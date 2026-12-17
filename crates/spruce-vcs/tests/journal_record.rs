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

/// Several `spruce journal record` processes on one session at once, each with a snapshot: the journal ref moves
/// by compare-and-swap (its lock file taken by one process at a time), a writer that lost retries on the new tip,
/// and no step is lost or numbered twice.
#[test]
fn parallel_writers_on_one_session_lose_no_step() {
    let env = Env::new();
    let a = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&a, &["start", "--name", "par", "Parallel"]);
    const WRITERS: usize = 6;
    const EACH: usize = 4;
    std::thread::scope(|s| {
        for w in 0..WRITERS {
            let (env, a) = (&env, &a);
            s.spawn(move || {
                for i in 0..EACH {
                    std::fs::write(a.join(format!("w{w}.txt")), format!("{i}\n")).unwrap();
                    let step = json!({ "kind": "tool", "summary": format!("w{w} {i}"), "worktree": "." });
                    let (code, v) =
                        env.spruce_in(a, &["journal", "record", "--session", "P", "-"], Some(&step.to_string()));
                    assert_eq!(code, 0, "{v:#}");
                }
            });
        }
    });
    let list = env.ok(&a, &["journal", "--session", "P"]);
    let events = list["events"].as_array().unwrap();
    let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, (1..=(WRITERS * EACH) as u64).collect::<Vec<_>>(), "{list:#}");
    let mut summaries: Vec<&str> = events.iter().map(|e| e["summary"].as_str().unwrap()).collect();
    summaries.sort();
    summaries.dedup();
    assert_eq!(summaries.len(), WRITERS * EACH, "{list:#}");
    // no lock file left behind
    let refs = a.join(".git/refs/spruce/journal");
    let left: Vec<_> = std::fs::read_dir(&refs).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["P"], "{left:?}");
}

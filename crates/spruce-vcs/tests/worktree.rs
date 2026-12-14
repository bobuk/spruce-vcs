mod common;
use common::*;

#[test]
fn worktrees_for_parallel_agents() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(a.join("cache/deep")).unwrap();
    std::fs::write(a.join(".gitignore"), "cache/\n").unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    std::fs::write(a.join("cache/deep/blob"), "built\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    std::fs::write(a.join(".spruce/config.toml"), "[worktree]\ncopy = [\"cache\", \"README.md\"]\n").unwrap();

    // two tasks side by side; the ignored cache is cloned, tracked files are not touched
    let one = env.ok(&a, &["start", "--worktree", "Task one"]);
    let d1 = PathBuf::from(one["dir"].as_str().unwrap());
    assert_eq!(d1, env.root.join("app-task-one"));
    assert_eq!(one["cloned"], json!(["cache"]));
    assert_eq!(std::fs::read_to_string(d1.join("cache/deep/blob")).unwrap(), "built\n");
    let two = env.ok(&a, &["agent", "run", "--no-launch", "Task", "two"]);
    let d2 = PathBuf::from(two["dir"].as_str().unwrap());
    let v = env.ok(&a, &["worktree"]);
    let wts = v["worktrees"].as_array().unwrap();
    assert_eq!(wts.len(), 3, "{v:#}");
    assert_eq!(wts[0]["main"], true);
    assert_eq!(wts[1]["branch"], "task-one");
    assert_eq!(wts[1]["status"], "open");

    // work in one; removing it refuses while work would be lost
    std::fs::write(d1.join("one.txt"), "1\n").unwrap();
    let (code, v) = env.spruce(&a, &["worktree", "remove", "task-one"]);
    assert_eq!(code, 4, "{v}");
    env.ok(&d1, &["commit"]);
    let (code, v) = env.spruce(&a, &["worktree", "remove", "task-one"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (4, Some("unpushed")), "{v}");
    env.ok(&d1, &["finish", "--desc", "One"]);
    env.ok(&a, &["merge", "task-one"]);

    // prune removes the merged task's worktree and keeps the open one
    let v = env.ok(&a, &["worktree", "prune", "--dry-run"]);
    assert_eq!(v["removed"][0]["branch"], "task-one");
    assert!(d1.exists());
    env.ok(&a, &["worktree", "prune"]);
    assert!(!d1.exists());
    assert!(d2.exists());
    assert_eq!(env.ok(&a, &["worktree"])["worktrees"].as_array().unwrap().len(), 2);

    // a clean open worktree can be removed explicitly; the branch stays
    env.ok(&a, &["worktree", "remove", "task-two"]);
    assert!(!d2.exists());
    assert!(env.git(&a, &["branch", "--list", "task-two"]).contains("task-two"));
}

#[test]
fn detached_agent_gets_the_prompt_file() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    std::fs::write(
        a.join(".spruce/config.toml"),
        "[agent]\nheadless = [\"sh\", \"-c\", \"printf %s \\\"$0\\\" > brief.txt\"]\n",
    )
    .unwrap();
    std::fs::write(env.root.join("brief.md"), "Long brief\nwith details\n").unwrap();
    let brief = env.root.join("brief.md");
    let v = env.ok(&a, &["agent", "run", "--detach", "--prompt-file", brief.to_str().unwrap(), "Short", "title"]);
    assert_eq!(v["branch"], "short-title");
    assert!(v["pid"].as_u64().is_some() && v["log"].as_str().unwrap().ends_with("agent.log"));
    let out = env.root.join("app-short-title/brief.txt");
    for _ in 0..100 {
        if out.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(std::fs::read_to_string(out).unwrap(), "Long brief\nwith details\n");
    assert_eq!(env.ok(&a, &["branch", "show", "short-title"])["description"], "Short title");
}

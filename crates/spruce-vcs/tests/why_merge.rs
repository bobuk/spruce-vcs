//! `spruce why` on lines that landed on main by a merge commit (`git merge --no-ff`, the GitHub Merge button, a merge
//! train): the task comes from the merge's trailers, else from branch metadata. Squash landings and direct commits
//! keep their answer.

mod common;
use common::*;

/// One agent turn in session `sess-1`: a prompt, a write of `content` to `path`, and Stop (which checkpoints).
fn turn(env: &Env, dir: &Path, prompt: &str, path: &str, content: &str) {
    let ev = |extra: Value| {
        let mut v = json!({ "session_id": "sess-1", "cwd": dir });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        env.hook(dir, v);
    };
    ev(json!({ "hook_event_name": "UserPromptSubmit", "prompt": prompt }));
    std::fs::write(dir.join(path), content).unwrap();
    ev(json!({ "hook_event_name": "PostToolUse", "tool_name": "Write",
               "tool_input": { "file_path": path, "content": content }, "tool_response": {} }));
    ev(json!({ "hook_event_name": "Stop" }));
}

fn why(env: &Env, dir: &Path, target: &str) -> Value {
    env.ok(dir, &["why", target])
}

#[test]
fn why_finds_the_task_of_a_merged_line() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["agent", "install", "claude"]);

    // 1. a task branch with a journal and two commits, landed by `git merge --no-ff` with trailers on the merge
    env.ok(&dir, &["start", "--name", "feat", "feature"]);
    turn(&env, &dir, "Write the first line", "lib.txt", "alpha line one\n");
    turn(&env, &dir, "Add a second line", "lib.txt", "alpha line one\nbeta line two\n");
    let head = env.git(&dir, &["rev-parse", "feat"]);
    let commits = env.git(&dir, &["rev-list", "main..feat"]);
    assert_eq!(commits.lines().count(), 2, "two checkpoints: {commits}");
    env.git(&dir, &["switch", "-q", "main"]);
    let msg = format!("Merge feat\n\nSpruce-Branch: feat\nSpruce-Head: {head}\nSpruce-Journal: sess-1\n");
    env.git(&dir, &["merge", "--no-ff", "-q", "-m", &msg, "feat"]);
    let merge = env.git(&dir, &["rev-parse", "HEAD"]);
    for (line, text) in [(1, "alpha line one"), (2, "beta line two")] {
        let v = why(&env, &dir, &format!("lib.txt:{line}"));
        assert_eq!(v["text"], text, "{v:#}");
        assert_ne!(v["commit"], merge.as_str(), "blame finds the branch commit, not the merge: {v:#}");
        assert_eq!(v["branch"], "feat", "{v:#}");
        assert_eq!(v["branch_from"], "merge", "{v:#}");
        assert_eq!(v["merge_commit"], merge.as_str(), "{v:#}");
        assert!(v["step"]["seq"].is_u64(), "a journal step: {v:#}");
    }
    let v = why(&env, &dir, "lib.txt:2");
    assert_eq!(v["step"]["prompt"]["text"], "Add a second line", "{v:#}");
    let (code, out) = {
        let o = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["why", "lib.txt:1"]).output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).to_string())
    };
    assert_eq!(code, Some(0));
    assert!(out.contains(&format!("(task feat, via merge {})", &merge[..10])), "{out}");

    // 4. file mode: a task row with the branch
    let v = why(&env, &dir, "lib.txt");
    let tasks = v["tasks"].as_array().unwrap();
    assert!(tasks.iter().any(|t| t["branch"] == "feat"), "{v:#}");
    assert!(tasks.iter().all(|t| t.get("branch_from").is_some() && t.get("merge_commit").is_some()), "{v:#}");

    // 5. the viewer shows the branch and the merge
    let viewer = env.viewer(&dir, true);
    let (status, page) = viewer.get("/why/lib.txt?line=1");
    assert_eq!(status, 200, "{page}");
    assert!(page.contains("feat"), "{page}");
    assert!(page.contains(&merge[..10]) && page.contains(&format!("/commit/{merge}")), "{page}");
    drop(viewer);

    // 2. a merge without trailers, recorded in branch metadata by `spruce branch merged`
    env.ok(&dir, &["start", "--name", "plain", "plain"]);
    std::fs::write(dir.join("plain.txt"), "gamma by hand\n").unwrap();
    env.ok(&dir, &["commit"]);
    env.git(&dir, &["switch", "-q", "main"]);
    env.git(&dir, &["merge", "--no-ff", "-q", "-m", "Merge plain", "plain"]);
    let merge2 = env.git(&dir, &["rev-parse", "HEAD"]);
    env.ok(&dir, &["branch", "merged", "plain", "--commit", &merge2]);
    let v = why(&env, &dir, "plain.txt:1");
    assert_eq!(v["branch"], "plain", "{v:#}");
    assert_eq!(v["branch_from"], "metadata", "{v:#}");
    assert_eq!(v["merge_commit"], merge2.as_str(), "{v:#}");
    let o = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["why", "plain.txt:1"]).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("(task plain, from branch metadata)"));
    let viewer = env.viewer(&dir, true);
    let (_, page) = viewer.get("/why/plain.txt?line=1");
    assert!(page.contains("from branch metadata"), "{page}");
    drop(viewer);

    // 3. a squash landing by `spruce merge`: the commit's own trailers
    env.ok(&dir, &["start", "--name", "squashed", "squashed"]);
    std::fs::write(dir.join("sq.txt"), "delta squashed\n").unwrap();
    env.ok(&dir, &["commit"]);
    env.ok(&dir, &["finish", "--desc", "Squashed"]);
    env.ok(&dir, &["merge", "squashed"]);
    env.git(&dir, &["switch", "-q", "main"]);
    let v = why(&env, &dir, "sq.txt:1");
    assert_eq!(v["branch"], "squashed", "{v:#}");
    assert_eq!(v["branch_from"], "commit", "{v:#}");
    assert!(v.get("merge_commit").is_some_and(Value::is_null), "{v:#}");

    // ... and a direct commit on main without trailers: no task
    std::fs::write(dir.join("direct.txt"), "epsilon direct\n").unwrap();
    env.git(&dir, &["add", "direct.txt"]);
    env.git(&dir, &["commit", "-q", "-m", "Direct"]);
    let v = why(&env, &dir, "direct.txt:1");
    assert!(v["branch"].is_null() && v.get("branch_from").is_some_and(Value::is_null), "{v:#}");
    assert!(v.get("merge_commit").is_some_and(Value::is_null), "{v:#}");
    // the older lines keep their answer after main moved on
    assert_eq!(why(&env, &dir, "lib.txt:1")["merge_commit"], merge.as_str());
}

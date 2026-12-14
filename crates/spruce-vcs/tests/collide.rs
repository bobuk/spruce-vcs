//! Conflicts seen before they happen: right after an agent edits a file, the hook merges it with the other open
//! tasks' versions (as `spruce merge` would) and tells the agent when that would conflict, once.

mod common;
use common::*;

const BASE: &str = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";

#[test]
fn an_edit_that_would_conflict_with_another_task_is_reported_to_the_agent_once() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "base", "base"]);
    std::fs::write(dir.join("app.py"), BASE).unwrap();
    env.ok(&dir, &["finish", "--desc", "Base"]);
    env.ok(&dir, &["merge", "base"]);

    // another task changes a(), and is pushed
    env.ok(&dir, &["start", "--name", "other", "other"]);
    std::fs::write(dir.join("app.py"), BASE.replace("return 1", "return 10")).unwrap();
    env.ok(&dir, &["finish", "--desc", "Make a() return ten"]);
    env.ok(&dir, &["switch", "--detach"]);

    env.ok(&dir, &["start", "--name", "mine", "mine"]);
    let edit = |path: &str| {
        let payload = json!({ "hook_event_name": "PostToolUse", "session_id": "s1", "cwd": dir,
            "tool_name": "Edit", "tool_input": { "file_path": dir.join(path) }, "tool_response": {} });
        let (code, out) = env.spruce_in(&dir, &["agent", "hook", "claude"], Some(&payload.to_string()));
        assert_eq!(code, 0);
        out
    };
    // b() only: merges cleanly by declarations, nothing to say
    std::fs::write(dir.join("app.py"), BASE.replace("return 2", "return 20")).unwrap();
    assert_eq!(edit("app.py"), Value::Null);
    // a() as well: the other task changed the same line
    std::fs::write(dir.join("app.py"), BASE.replace("return 2", "return 20").replace("return 1", "return 11")).unwrap();
    let out = edit("app.py");
    let note = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_string();
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PostToolUse", "{out:#}");
    assert!(note.contains("task `other`") && note.contains("Make a() return ten"), "{note}");
    assert!(note.contains("app.py") && note.contains("def a"), "{note}");
    // told once per conflict
    assert_eq!(edit("app.py"), Value::Null);

    // off in the config: nothing
    std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
    std::fs::write(dir.join(".git/spruce/config.toml"), "[journal]\nwarn_conflicts = false\n").unwrap();
    std::fs::write(dir.join("app.py"), BASE.replace("return 1", "return 12")).unwrap();
    assert_eq!(edit("app.py"), Value::Null);
}

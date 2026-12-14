//! `spruce conflict explain`: a conflict a pull left, with both sides' task, description and the prompt of the agent
//! step that wrote the lines.

mod common;
use common::*;
use std::path::Path;

/// One agent turn in `dir`: the prompt, `file` written as `text`, the end of the turn (checkpoint and push).
fn turn(env: &Env, dir: &Path, session: &str, prompt: &str, file: &str, text: &str) {
    let base = json!({ "session_id": session, "cwd": dir });
    let with = |extra: Value| {
        let mut v = base.clone();
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        v
    };
    env.hook(dir, with(json!({ "hook_event_name": "UserPromptSubmit", "prompt": prompt })));
    std::fs::write(dir.join(file), text).unwrap();
    env.hook(
        dir,
        with(json!({ "hook_event_name": "PostToolUse", "tool_name": "Write",
            "tool_input": { "file_path": dir.join(file), "content": text }, "tool_response": {} })),
    );
    env.hook(dir, with(json!({ "hook_event_name": "Stop" })));
}

#[test]
fn a_conflict_is_explained_with_both_tasks_and_prompts() {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let a = env.root.join("a");
    let b = env.root.join("b");
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    env.ok(&a, &["start", "--name", "base", "base"]);
    std::fs::write(a.join("greet.py"), "def greet():\n    return 'hi'\n\n\ndef bye():\n    return 'bye'\n").unwrap();
    env.ok(&a, &["finish", "--desc", "base"]);
    env.ok(&a, &["merge", "base"]);

    env.ok(&b, &["start", "--name", "loud", "loud"]);
    turn(
        &env,
        &b,
        "sb",
        "Make the greeting loud",
        "greet.py",
        "def greet():\n    return 'HI!'\n\n\ndef bye():\n    return 'bye'\n",
    );
    env.ok(&a, &["start", "--name", "formal", "formal"]);
    turn(
        &env,
        &a,
        "sa",
        "Make the greeting formal",
        "greet.py",
        "def greet():\n    return 'Good day'\n\n\ndef bye():\n    return 'bye'\n",
    );
    env.ok(&a, &["finish", "--desc", "Formal greeting\n\nFor the bank's customers."]);
    env.ok(&a, &["merge", "formal"]);

    let v = env.ok(&b, &["pull"]);
    assert_eq!(v["conflicts"][0]["path"], "greet.py", "{v:#}");
    assert!(v["recommended_next_commands"].to_string().contains("spruce conflict explain"), "{v:#}");
    let x = env.ok(&b, &["conflict", "explain"]);
    let h = &x["files"][0]["hunks"][0];
    assert_eq!(x["files"][0]["path"], "greet.py", "{x:#}");
    assert!(h["ours"]["text"].as_str().unwrap().contains("HI!"), "{x:#}");
    assert_eq!(h["ours"]["task"], "loud", "{x:#}");
    assert_eq!(h["ours"]["prompt"], "Make the greeting loud", "{x:#}");
    assert!(h["theirs"]["text"].as_str().unwrap().contains("Good day"));
    assert_eq!(h["theirs"]["task"], "formal", "{x:#}");
    assert_eq!(h["theirs"]["about"], "Formal greeting");
    assert_eq!(h["theirs"]["prompt"], "Make the greeting formal", "{x:#}");
    // a path filter, and the human form
    assert_eq!(env.ok(&b, &["conflict", "explain", "greet.py"])["files"].as_array().unwrap().len(), 1);
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &b, &["conflict", "explain"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("task formal: Formal greeting") && text.contains("asked: Make the greeting loud"), "{text}");
}

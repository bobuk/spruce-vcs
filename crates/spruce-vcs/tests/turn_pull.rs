//! Main follows a task at the end of each agent turn: after the turn's checkpoint, a new main is merged in when that
//! is clean, and the agent's next prompt is told; when it would conflict, nothing is touched and the agent is told.

mod common;
use common::*;
use std::path::{Path, PathBuf};

const BASE: &str = "one\ntwo\nthree\nfour\nfive\nsix\n";

fn task(env: &Env, a: &Path, name: &str) -> PathBuf {
    let v = env.ok(a, &["start", "--worktree", "--name", name, name]);
    PathBuf::from(v["dir"].as_str().unwrap())
}

/// Another task changes `file` to `text` and lands on main.
fn land(env: &Env, a: &Path, name: &str, file: &str, text: &str) {
    let d = task(env, a, name);
    std::fs::write(d.join(file), text).unwrap();
    env.ok(&d, &["finish", "--desc", &format!("Task {name}")]);
    env.ok(a, &["merge", name]);
}

#[test]
fn main_is_pulled_in_at_the_end_of_a_turn_and_the_agent_is_told() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("notes.txt"), BASE).unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);

    let mine = task(&env, &a, "mine");
    let hook = |event: Value| {
        let mut p = json!({ "session_id": "s1", "cwd": mine });
        p.as_object_mut().unwrap().extend(event.as_object().unwrap().clone());
        let (code, out) = env.spruce_in(&mine, &["agent", "hook", "claude"], Some(&p.to_string()));
        assert_eq!(code, 0);
        out
    };
    hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "change line two" }));
    // mid-turn: the worktree is dirty while another task lands, so the pull at merge time skips it
    std::fs::write(mine.join("notes.txt"), BASE.replace("two", "TWO")).unwrap();
    land(&env, &a, "other", "other.txt", "other\n");
    assert!(!mine.join("other.txt").exists());
    hook(json!({ "hook_event_name": "Stop" }));
    // the turn's checkpoint, then main: other.txt is here
    assert!(mine.join("other.txt").exists(), "main was pulled in at the end of the turn");
    assert_eq!(std::fs::read_to_string(mine.join("notes.txt")).unwrap(), BASE.replace("two", "TWO"));
    let out = hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "next" }));
    let note = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_string();
    assert!(note.contains("was merged into this task") && note.contains("Task other"), "{out:#}");
    // told once
    let out = hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "and next" }));
    assert_eq!(out, Value::Null);

    // a task that changes the same line lands: nothing is merged, the agent is told where it would conflict
    std::fs::write(mine.join("notes.txt"), BASE.replace("two", "TWO").replace("five", "FIVE")).unwrap();
    land(&env, &a, "third", "notes.txt", BASE.replace("five", "5").as_str());
    let head = env.git(&mine, &["rev-parse", "HEAD"]);
    hook(json!({ "hook_event_name": "Stop" }));
    let after = env.git(&mine, &["rev-parse", "HEAD"]);
    assert_eq!(env.git(&mine, &["rev-parse", "HEAD^"]), head, "only the checkpoint: {after}");
    assert!(env.git(&mine, &["log", "--format=%s", "-1"]) != "merge main");
    let out = hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "go on" }));
    let note = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_string();
    assert!(note.contains("would conflict in notes.txt") && note.contains("spruce pull"), "{out:#}");
    // the same main again: not told twice
    hook(json!({ "hook_event_name": "Stop" }));
    assert_eq!(hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "more" })), Value::Null);
}

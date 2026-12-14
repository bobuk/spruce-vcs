//! Journal adapters for Codex CLI, Gemini CLI and Cursor: install/uninstall and hook payloads → journal.
//! Payloads follow the samples and field tables of each agent's hook documentation.
mod common;
use common::*;

fn read(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn spruce_repo(env: &Env, name: &str) -> PathBuf {
    let dir = env.root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    let remote = env.root.join(format!("{name}-remote.git"));
    env.ok(&dir, &["init", "--create-remote", remote.to_str().unwrap()]);
    dir
}

/// Run `spruce agent hook <agent>` from `from` with the payload; returns what the hook printed.
fn hook(env: &Env, from: &Path, agent: &str, payload: Value) -> Value {
    let (code, out) = env.spruce_in(from, &["agent", "hook", agent], Some(&payload.to_string()));
    assert_eq!(code, 0, "hook {agent} {payload}");
    out
}

fn merged(base: &Value, extra: Value) -> Value {
    let mut v = base.clone();
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn kinds(env: &Env, repo: &Path, session: &str) -> Vec<String> {
    let v = env.ok(repo, &["journal", "--session", session]);
    v["events"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap().to_string()).collect()
}

fn event(env: &Env, repo: &Path, session: &str, step: usize) -> Value {
    env.ok(repo, &["journal", "show", &step.to_string(), "--session", session])["event"].clone()
}

#[test]
fn install_and_uninstall_merge_back_up_and_are_idempotent() {
    let env = Env::new();
    let repo = spruce_repo(&env, "proj");
    let cases = [
        (
            "codex",
            ".codex/hooks.json",
            7,
            json!({ "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "notify.sh", "timeout": 30 } ] } ] } }),
        ),
        (
            "gemini",
            ".gemini/settings.json",
            6,
            json!({ "theme": "dark", "hooks": { "AfterTool": [ { "matcher": "write_file|replace",
                "hooks": [ { "name": "fmt", "type": "command", "command": "fmt.sh", "timeout": 5000 } ] } ] } }),
        ),
        (
            "cursor",
            ".cursor/hooks.json",
            10,
            json!({ "version": 1, "hooks": { "afterFileEdit": [ { "command": ".cursor/hooks/format.sh" } ],
                "stop": [ { "command": ".cursor/hooks/audit.sh", "loop_limit": 10 } ] } }),
        ),
    ];
    for (agent, file, n, existing) in cases {
        for global in [false, true] {
            let base = if global { env.root.clone() } else { repo.clone() };
            let path = base.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, existing.to_string()).unwrap();
            let mut args = vec!["agent", "install", agent];
            if global {
                args.push("--global");
            }
            let v = env.ok(&repo, &args);
            assert_eq!(v["added"].as_array().unwrap().len(), n, "{agent} {v:#}");
            let backup = PathBuf::from(v["backup"].as_str().expect("backup"));
            assert_eq!(read(&backup), existing, "the backup holds the old file");
            let installed = read(&path);
            let text = installed.to_string();
            assert!(text.contains(&format!("agent hook {agent}")), "{text}");
            assert_eq!(text.contains("spruce' agent hook"), global, "global hooks call the binary by path");
            // the user's own hooks and settings survive
            for (k, x) in existing.as_object().unwrap() {
                if k != "hooks" {
                    assert_eq!(installed[k], *x);
                }
            }
            for (ev, entries) in existing["hooks"].as_object().unwrap() {
                assert_eq!(installed["hooks"][ev][0], entries[0], "{agent}: existing {ev} hook kept first");
            }
            assert!(base.join(".agents/skills/spruce/SKILL.md").exists());

            let again = env.ok(&repo, &args);
            assert_eq!(again["added"], json!([]), "{agent}: idempotent");
            assert!(again["backup"].is_null(), "nothing written, nothing backed up");
            assert_eq!(read(&path), installed);

            args[1] = "uninstall";
            let u = env.ok(&repo, &args);
            assert_eq!(u["removed"], n, "{agent} {u:#}");
            assert_eq!(read(&path), existing, "{agent}: uninstall restores the original");
            assert!(!base.join(".agents/skills/spruce").exists());
            assert_eq!(env.ok(&repo, &args)["removed"], 0);
        }
    }

    // a config that did not exist is created; Cursor's gets its version
    std::fs::remove_file(repo.join(".cursor/hooks.json")).unwrap();
    env.ok(&repo, &["agent", "install", "cursor"]);
    let c = read(&repo.join(".cursor/hooks.json"));
    assert_eq!(c["version"], 1);
    assert_eq!(c["hooks"]["beforeSubmitPrompt"][0]["command"], "spruce agent hook cursor");
    assert!(c["hooks"]["beforeSubmitPrompt"][0]["timeout"].is_u64());

    // the shared skill stays while another adapter still uses it
    env.ok(&repo, &["agent", "install", "gemini"]);
    let g = read(&repo.join(".gemini/settings.json"));
    let h = &g["hooks"]["AfterTool"][1];
    assert_eq!((h["matcher"].as_str(), h["hooks"][0]["name"].as_str()), (Some("*"), Some("spruce-journal")));
    assert_eq!(g["hooks"]["AfterAgent"][0]["hooks"][0]["timeout"], 120_000, "Gemini timeouts are in ms");
    env.ok(&repo, &["agent", "uninstall", "cursor"]);
    assert!(repo.join(".agents/skills/spruce/SKILL.md").exists());
    env.ok(&repo, &["agent", "uninstall", "gemini"]);
    assert!(!repo.join(".agents/skills/spruce").exists());

    // hooks at both levels are reported as a duplicate
    env.ok(&repo, &["agent", "install", "codex"]);
    let v = env.ok(&repo, &["agent", "install", "codex", "--global"]);
    assert!(v["duplicate"].as_str().unwrap().ends_with("proj/.codex/hooks.json"), "{v:#}");

    // $CODEX_HOME moves the user-level config; --local is Claude's only
    let codex_home = env.root.join("codex-home");
    let out = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &repo, &["--json", "agent", "install", "codex", "--global"])
        .env("CODEX_HOME", &codex_home)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(read(&codex_home.join("hooks.json"))["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"] == 3);
    let (code, v) = env.spruce(&repo, &["agent", "install", "codex", "--local"]);
    assert_eq!(code, 2, "{v:#}");
    let (code, _) = env.spruce(&repo, &["agent", "install", "aider"]);
    assert_eq!(code, 2);
}

#[test]
fn codex_hooks_record_the_journal() {
    let env = Env::new();
    let repo = spruce_repo(&env, "codex");
    let rollout = env.root.join("rollout.jsonl");
    std::fs::write(&rollout, "{\"type\":\"session_meta\"}\n").unwrap();
    let base = json!({ "session_id": "thr_123", "transcript_path": rollout, "cwd": repo, "model": "gpt-5.5",
                       "permission_mode": "default" });
    let h = |extra: Value| hook(&env, &env.root, "codex", merged(&base, extra));
    assert!(h(json!({ "hook_event_name": "SessionStart", "source": "startup" })).is_null(), "no output");
    h(json!({ "hook_event_name": "UserPromptSubmit", "turn_id": "t1", "prompt": "Add a greeting file" }));
    h(json!({ "hook_event_name": "PostToolUse", "turn_id": "t1", "tool_name": "Bash", "tool_use_id": "c1",
              "tool_input": { "command": "ls" }, "tool_response": "README.md\n" }));
    assert_eq!(env.ok(&repo, &["status"])["branch"], Value::Null, "nothing changed, no branch yet");
    std::fs::write(repo.join("greet.txt"), "hi\n").unwrap();
    h(json!({ "hook_event_name": "PostToolUse", "turn_id": "t1", "tool_name": "apply_patch", "tool_use_id": "c2",
              "tool_input": { "command": "*** Begin Patch\n*** Add File: greet.txt\n+hi\n*** End Patch\n" },
              "tool_response": "Success. Updated the following files:\nA greet.txt\n" }));
    assert_eq!(env.ok(&repo, &["status"])["branch"], "add-a-greeting-file", "lazy start on the first change");
    h(json!({ "hook_event_name": "Stop", "turn_id": "t1", "stop_hook_active": false,
              "last_assistant_message": "Added greet.txt." }));
    h(json!({ "hook_event_name": "SessionEnd", "reason": "other" }));

    assert_eq!(
        kinds(&env, &repo, "thr_123"),
        ["session.start", "prompt", "tool", "tool", "message", "stop", "session.end"]
    );
    let patch = event(&env, &repo, "thr_123", 4);
    assert_eq!(patch["agent"], "codex");
    assert_eq!(patch["summary"], "apply_patch greet.txt");
    assert!(patch["snapshot"].is_string());
    assert_eq!(event(&env, &repo, "thr_123", 5)["data"]["text"], "Added greet.txt.");
    // Stop checkpointed the branch; the rollout is attached at the end of the session
    assert_eq!(env.ok(&repo, &["status"])["changes"], json!([]));
    let tip = env.git(&repo, &["ls-tree", "--name-only", "refs/spruce/journal/thr_123"]);
    assert!(tip.contains("transcript.jsonl"), "{tip}");
    let remote = env.git(&env.root.join("codex-remote.git"), &["for-each-ref", "--format=%(refname)"]);
    assert!(remote.contains("refs/heads/add-a-greeting-file"), "{remote}");
}

#[test]
fn gemini_hooks_record_the_journal() {
    let env = Env::new();
    let repo = spruce_repo(&env, "gem");
    let base = json!({ "session_id": "gem-session-1", "transcript_path": env.root.join("chat.json"), "cwd": repo,
                       "timestamp": "2026-12-14T10:00:00.000Z" });
    let h = |extra: Value| hook(&env, &env.root, "gemini", merged(&base, extra));
    assert_eq!(h(json!({ "hook_event_name": "SessionStart", "source": "startup" })), json!({}), "stdout is JSON");
    h(json!({ "hook_event_name": "BeforeAgent", "prompt": "Write a hello script" }));
    h(json!({ "hook_event_name": "BeforeModel", "llm_request": { "model": "gemini-3-pro", "messages": [] } }));
    h(json!({ "hook_event_name": "AfterTool", "tool_name": "read_file", "tool_input": { "file_path": "README.md" },
              "tool_response": { "llmContent": "hello\n", "returnDisplay": "" } }));
    std::fs::write(repo.join("hello.sh"), "echo hello\n").unwrap();
    h(json!({ "hook_event_name": "AfterTool", "tool_name": "write_file",
              "tool_input": { "file_path": repo.join("hello.sh"), "content": "echo hello\n" },
              "tool_response": { "llmContent": "Successfully created and wrote to new file", "returnDisplay": "" } }));
    assert_eq!(env.ok(&repo, &["status"])["branch"], "write-a-hello-script");
    h(json!({ "hook_event_name": "AfterAgent", "prompt": "Write a hello script",
              "prompt_response": "Created hello.sh.", "stop_hook_active": false }));

    assert_eq!(kinds(&env, &repo, "gem-session-1"), ["session.start", "prompt", "tool", "tool", "message", "stop"]);
    let read = event(&env, &repo, "gem-session-1", 3);
    assert_eq!((read["agent"].as_str(), read["summary"].as_str()), (Some("gemini-cli"), Some("read_file README.md")));
    assert!(read["snapshot"].is_null(), "read-only tools take no snapshot");
    assert!(event(&env, &repo, "gem-session-1", 4)["snapshot"].is_string());
    assert_eq!(env.ok(&repo, &["status"])["changes"], json!([]), "AfterAgent ends the turn with a checkpoint");
}

#[test]
fn cursor_hooks_record_the_journal() {
    let env = Env::new();
    let repo = spruce_repo(&env, "cur");
    // user-level hooks run from ~/.cursor: the project comes from workspace_roots
    let cursor_home = env.root.join(".cursor");
    std::fs::create_dir_all(&cursor_home).unwrap();
    let base = json!({ "conversation_id": "668320d2-2fd8-4888-b33c-2a466fec86e7",
                       "generation_id": "490b90b7-a2ce-4c2c-bb76-cb77b125df2f", "model": "default",
                       "cursor_version": "2.4.1", "workspace_roots": [repo], "user_email": null,
                       "transcript_path": null });
    let h = |extra: Value| hook(&env, &cursor_home, "cursor", merged(&base, extra));
    h(json!({ "hook_event_name": "sessionStart", "session_id": "668320d2-2fd8-4888-b33c-2a466fec86e7",
              "is_background_agent": false, "composer_mode": "agent" }));
    let out = h(json!({ "hook_event_name": "beforeSubmitPrompt", "prompt": "Add a license file", "attachments": [] }));
    assert_eq!(out, json!({ "continue": true }));
    std::fs::write(repo.join("LICENSE"), "MIT\n").unwrap();
    h(json!({ "hook_event_name": "postToolUse", "tool_name": "Write", "tool_use_id": "abc123", "cwd": repo,
              "tool_input": { "file_path": repo.join("LICENSE"), "contents": "MIT\n" },
              "tool_output": "{\"success\":true}", "duration": 12 }));
    assert_eq!(env.ok(&repo, &["status"])["branch"], "add-a-license-file");
    h(json!({ "hook_event_name": "afterAgentThought", "text": "thinking…", "duration_ms": 50 }));
    h(json!({ "hook_event_name": "afterAgentResponse", "text": "Added the MIT license." }));
    assert_eq!(h(json!({ "hook_event_name": "stop", "status": "completed", "loop_count": 0 })), json!({}));

    let s = "668320d2-2fd8-4888-b33c-2a466fec86e7";
    assert_eq!(kinds(&env, &repo, s), ["session.start", "prompt", "tool", "message", "stop"], "thinking is off");
    let tool = event(&env, &repo, s, 3);
    assert_eq!(tool["agent"], "cursor");
    assert_eq!(tool["data"]["output"]["success"], true, "tool_output JSON is kept structured");
    assert_eq!(event(&env, &repo, s, 5)["data"]["status"], "completed");
    assert_eq!(env.ok(&repo, &["status"])["changes"], json!([]));
}

#[test]
fn cursor_running_claude_hooks_is_journaled_once() {
    let env = Env::new();
    let repo = spruce_repo(&env, "both");
    env.ok(&repo, &["agent", "install", "claude"]);
    // Cursor runs .claude/settings.json hooks with its own payloads
    let p = json!({ "conversation_id": "conv-1", "generation_id": "g1", "hook_event_name": "beforeSubmitPrompt",
                    "cursor_version": "2.4.1", "workspace_roots": [repo], "prompt": "Explain the README" });
    hook(&env, &repo, "claude", p.clone());
    let v = env.ok(&repo, &["journal", "sessions"]);
    assert_eq!(v["sessions"][0]["session"], "conv-1");
    assert_eq!(v["sessions"][0]["agent"], "cursor");
    assert_eq!(kinds(&env, &repo, "conv-1"), ["prompt"]);
    // with Cursor's own hooks installed, the Claude copy stays silent
    env.ok(&repo, &["agent", "install", "cursor"]);
    hook(&env, &repo, "claude", merged(&p, json!({ "prompt": "And the license?" })));
    assert_eq!(kinds(&env, &repo, "conv-1"), ["prompt"]);
    hook(&env, &repo, "cursor", merged(&p, json!({ "prompt": "And the license?" })));
    assert_eq!(kinds(&env, &repo, "conv-1"), ["prompt", "prompt"]);
}

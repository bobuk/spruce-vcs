//! Cursor agent hooks: `.cursor/hooks.json` or `~/.cursor/hooks.json` (`"version": 1`, flat hook
//! definitions, camelCase events, timeouts in seconds). The session is the `conversation_id`; the
//! project comes from `workspace_roots` (user hooks run in `~/.cursor`). Replies arrive through
//! `afterAgentResponse`; `stop` carries only the status. Every payload names the turn (`generation_id`), none has
//! token counts, and the format of the file at `transcript_path` is not documented: usage stays unknown.
//!
//! Cursor also runs Claude Code's hooks from `.claude/settings*.json` with these payloads, so
//! `spruce agent hook claude` hands them here (and ignores them when Cursor's own hooks are installed).

use super::{Adapter, Hook, Layout, Step, dot_dir, opt_id, opt_path, s, tool_summary};
use serde_json::{Value, json};
use spruce_vcs_core::journal::sanitize_session;
use spruce_vcs_core::repo::Repo;
use std::path::PathBuf;

const READ_ONLY_TOOLS: &[&str] = &["Read", "Grep", "Glob", "LS", "SemanticSearch", "WebSearch", "WebFetch"];

pub const ADAPTER: Adapter = Adapter {
    name: "cursor",
    agent: "cursor",
    title: "Cursor",
    events: &[
        ("sessionStart", None, 30),
        ("beforeSubmitPrompt", None, 60),
        ("postToolUse", None, 30),
        ("postToolUseFailure", None, 30),
        ("afterAgentResponse", None, 30),
        ("afterAgentThought", None, 30),
        ("subagentStop", None, 30),
        ("preCompact", None, 30),
        ("stop", None, 120),
        ("sessionEnd", None, 120),
    ],
    layout: Layout::Flat,
    extra: &[],
    config_dir: |project| dot_dir(project, ".cursor"),
    file: "hooks.json",
    parse,
    response,
    identities: true,
    // `transcript_path` has a format Cursor does not describe
    history: false,
    note: "Cursor reloads hooks.json by itself",
};

fn response(event: &str) -> Option<&'static str> {
    Some(match event {
        "beforeSubmitPrompt" | "UserPromptSubmit" => r#"{"continue":true}"#,
        _ => "{}",
    })
}

/// Whether Cursor's own spruce hooks cover this repository (project or user level).
pub fn installed_for(repo: &Repo) -> bool {
    let project = repo.root.join(".cursor").join(ADAPTER.file);
    let has = |p: PathBuf| crate::agent::load_settings(&p).is_ok_and(|v| ADAPTER.has_our_hooks(&v));
    has(project) || ADAPTER.installed(true)
}

/// `tool_output` is a JSON string; keep it structured when it parses.
fn output(v: &Value) -> Value {
    match &v["tool_output"] {
        Value::String(t) => serde_json::from_str(t).unwrap_or_else(|_| Value::String(t.clone())),
        other => other.clone(),
    }
}

fn parse(v: &Value) -> Hook {
    let ev = v["hook_event_name"].as_str().unwrap_or("?");
    let name = s(v, "tool_name");
    let tool = |output: Value| Step::Tool {
        tool: v["tool_name"].clone(),
        input: v["tool_input"].clone(),
        output,
        id: v["tool_use_id"].clone(),
        summary: tool_summary(if name.is_empty() { "tool" } else { name }, &v["tool_input"]),
        writes: !READ_ONLY_TOOLS.contains(&name),
    };
    // Claude Code event names too: Cursor maps them when it runs Claude's hooks
    let step = match ev {
        "sessionStart" | "SessionStart" => {
            Step::SessionStart { source: v["composer_mode"].clone(), model: v["model"].clone() }
        }
        "beforeSubmitPrompt" | "UserPromptSubmit" => Step::Prompt(s(v, "prompt").into()),
        "preToolUse" | "PreToolUse" => Step::ToolCall {
            tool: v["tool_name"].clone(),
            input: v["tool_input"].clone(),
            id: v["tool_use_id"].clone(),
            summary: tool_summary(if name.is_empty() { "tool" } else { name }, &v["tool_input"]),
        },
        "postToolUse" | "PostToolUse" => tool(output(v)),
        "postToolUseFailure" => tool(json!({ "error": v["error_message"], "failure_type": v["failure_type"] })),
        "afterAgentResponse" => Step::Message(s(v, "text").into()),
        "afterAgentThought" => Step::Thinking(s(v, "text").into()),
        "subagentStop" | "SubagentStop" => Step::SubagentStop { transcript: v["agent_transcript_path"].clone() },
        "preCompact" | "PreCompact" => Step::Compact { trigger: v["trigger"].clone() },
        "stop" | "Stop" => Step::Stop { reply: None, data: json!({ "status": v["status"] }) },
        "sessionEnd" | "SessionEnd" => Step::SessionEnd { reason: s(v, "reason").into() },
        other => Step::Other { kind: other.to_lowercase(), data: v.clone() },
    };
    let session = v["conversation_id"].as_str().or(v["session_id"].as_str()).unwrap_or("unknown");
    let mut h = Hook::new(ev, &sanitize_session(session), step);
    h.cwd = opt_path(v, "cwd")
        .or_else(|| v["workspace_roots"][0].as_str().map(PathBuf::from))
        .or_else(|| std::env::var_os("CURSOR_PROJECT_DIR").filter(|d| !d.is_empty()).map(PathBuf::from));
    h.transcript_file = opt_path(v, "transcript_path");
    h.turn = opt_id(v, "generation_id");
    h.model = opt_id(v, "model");
    h
}

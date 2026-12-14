//! OpenAI Codex CLI: hooks in `.codex/hooks.json` (trusted projects) or `$CODEX_HOME/hooks.json`.
//! Events and payloads follow Claude Code's (`session_id`, `cwd`, `tool_name`, `tool_input`,
//! `tool_response`, `last_assistant_message`, …); timeouts are in seconds. The rollout transcript has
//! its own format, so replies come from `last_assistant_message` at `Stop`.

use super::{Adapter, Hook, Layout, claude_like_step, dot_dir, opt_path, s, tool_summary};
use serde_json::Value;
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal::sanitize_session;
use std::path::PathBuf;

const READ_ONLY_TOOLS: &[&str] = &["update_plan", "view_image", "web_search", "request_user_input"];

pub const ADAPTER: Adapter = Adapter {
    name: "codex",
    agent: "codex",
    title: "Codex",
    events: &[
        ("SessionStart", None, 30),
        ("UserPromptSubmit", None, 60),
        ("PostToolUse", Some("*"), 30),
        ("SubagentStop", None, 30),
        ("PreCompact", None, 30),
        ("Stop", None, 120),
        // Codex caps SessionEnd hooks at 3 seconds
        ("SessionEnd", None, 3),
    ],
    layout: Layout::Nested,
    extra: &[],
    config_dir,
    file: "hooks.json",
    parse,
    response: |_| None,
    note: "Codex runs new hooks only after you review and trust them: open /hooks in Codex",
};

/// `<repo>/.codex`, or `$CODEX_HOME` (default `~/.codex`).
fn config_dir(global: bool) -> Result<PathBuf> {
    if global && let Some(d) = std::env::var_os("CODEX_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    dot_dir(global, ".codex")
}

/// `apply_patch` carries the whole patch in `command`: name the files instead.
fn summary(v: &Value) -> String {
    let input = &v["tool_input"];
    if s(v, "tool_name") == "apply_patch"
        && let Some(patch) = input["command"].as_str().or(input["input"].as_str())
    {
        let files: Vec<&str> = patch
            .lines()
            .filter_map(|l| {
                ["*** Add File: ", "*** Update File: ", "*** Delete File: "].iter().find_map(|p| l.strip_prefix(p))
            })
            .collect();
        if !files.is_empty() {
            return spruce_vcs_core::util::one_line(&format!("apply_patch {}", files.join(", ")), 120);
        }
    }
    tool_summary(v["tool_name"].as_str().unwrap_or("tool"), input)
}

fn parse(v: &Value) -> Hook {
    let mut h = Hook::new(
        v["hook_event_name"].as_str().unwrap_or("?"),
        &sanitize_session(v["session_id"].as_str().unwrap_or("unknown")),
        claude_like_step(v, READ_ONLY_TOOLS, summary),
    );
    h.cwd = opt_path(v, "cwd");
    h.transcript_file = opt_path(v, "transcript_path");
    h
}

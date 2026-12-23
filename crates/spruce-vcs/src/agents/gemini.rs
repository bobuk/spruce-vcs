//! Google Gemini CLI: hooks in `.gemini/settings.json` or `~/.gemini/settings.json` (timeouts in ms).
//! `BeforeAgent` carries the prompt, `AfterTool` the tool call, `AfterAgent` the final reply of the turn
//! (`prompt_response`) and serves as the end of the turn. Tool calls carry no id.

use super::{Adapter, Hook, Layout, Step, dot_dir, opt_path, s, tool_summary};
use serde_json::{Value, json};
use spruce_vcs_core::journal::sanitize_session;

const READ_ONLY_TOOLS: &[&str] = &[
    "read_file",
    "read_many_files",
    "list_directory",
    "glob",
    "grep_search",
    "search_file_content",
    "google_web_search",
    "web_fetch",
    "write_todos",
    "ask_user",
    "activate_skill",
    "get_internal_docs",
    "enter_plan_mode",
    "exit_plan_mode",
];

pub const ADAPTER: Adapter = Adapter {
    name: "gemini",
    agent: "gemini-cli",
    title: "Gemini CLI",
    events: &[
        ("SessionStart", None, 30_000),
        ("BeforeAgent", None, 60_000),
        ("AfterTool", Some("*"), 30_000),
        ("PreCompress", None, 30_000),
        ("AfterAgent", None, 120_000),
        ("SessionEnd", None, 120_000),
    ],
    layout: Layout::Nested,
    extra: &[("name", "spruce-journal")],
    config_dir: |project| dot_dir(project, ".gemini"),
    file: "settings.json",
    parse,
    // stdout must be JSON (or nothing)
    response: |_| Some("{}"),
    identities: false,
    history: false,
    note: "Gemini CLI asks you to trust new project hooks the first time they run",
};

fn tool(v: &Value, after: bool) -> Step {
    let name = s(v, "tool_name");
    let (tool, input, id) = (v["tool_name"].clone(), v["tool_input"].clone(), Value::Null);
    let summary = tool_summary(if name.is_empty() { "tool" } else { name }, &v["tool_input"]);
    if after {
        let writes = !READ_ONLY_TOOLS.contains(&name);
        Step::Tool { tool, input, output: v["tool_response"].clone(), id, summary, writes }
    } else {
        Step::ToolCall { tool, input, id, summary }
    }
}

fn parse(v: &Value) -> Hook {
    let ev = v["hook_event_name"].as_str().unwrap_or("?");
    let step = match ev {
        "SessionStart" => Step::SessionStart { source: v["source"].clone(), model: Value::Null },
        "BeforeAgent" => Step::Prompt(s(v, "prompt").into()),
        "BeforeTool" => tool(v, false),
        "AfterTool" => tool(v, true),
        "AfterAgent" => Step::Stop {
            reply: v["prompt_response"].as_str().map(String::from),
            data: json!({ "retry": v["stop_hook_active"] }),
        },
        "PreCompress" => Step::Compact { trigger: v["trigger"].clone() },
        "Notification" => Step::Notification(s(v, "message").into()),
        "SessionEnd" => Step::SessionEnd { reason: s(v, "reason").into() },
        "BeforeModel" | "AfterModel" | "BeforeToolSelection" => Step::Ignore,
        other => Step::Other { kind: other.to_lowercase(), data: v.clone() },
    };
    let mut h = Hook::new(ev, &sanitize_session(v["session_id"].as_str().unwrap_or("unknown")), step);
    h.cwd = opt_path(v, "cwd");
    h.transcript_file = opt_path(v, "transcript_path");
    h
}

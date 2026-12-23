//! Google Antigravity CLI (`agy`): named hooks in `.agents/hooks.json` or `~/.gemini/config/hooks.json`, timeouts in
//! seconds, camelCase payloads. The session is the conversation (`conversationId`); a subagent's conversation has a
//! `rootConversationId` that differs, and its steps go to the root's journal.
//!
//! There is no event for the prompt as such: `PreInvocation` runs before every model request, and the one with
//! `invocationNum` 0 begins a turn. `Stop` carries no reply, and nothing carries tokens: both are in the history
//! (`…/brain/<conversation>/.system_generated/logs/transcript_full.jsonl`), whose `step_index` the hooks name.

use super::history::{History, Item, UNKNOWN_MODEL, Usage, What, counter};
use super::{Adapter, Hook, Layout, Step, home, opt_id, opt_path, s, tool_summary};
use serde_json::{Value, json};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal::sanitize_session;
use spruce_vcs_core::usage::Tokens;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

const READ_ONLY_TOOLS: &[&str] = &[
    "read_file",
    "list_directory",
    "list_dir",
    "find_files",
    "find_by_name",
    "grep_search",
    "search_web",
    "read_url_content",
    "ask_question",
    "update_steps",
    "schedule",
];

/// The key of spruce's entry in `hooks.json`.
pub const HOOK_NAME: &str = "spruce-journal";

pub const ADAPTER: Adapter = Adapter {
    name: "antigravity",
    agent: "antigravity",
    title: "Antigravity",
    events: &[
        ("SessionStart", None, 30),
        ("PreInvocation", None, 60),
        ("PostToolUse", Some("*"), 30),
        ("Stop", None, 120),
    ],
    layout: Layout::Named(HOOK_NAME),
    extra: &[],
    config_dir,
    file: "hooks.json",
    parse,
    // stdout must be JSON
    response: |_| Some("{}"),
    identities: true,
    history: true,
    note: "Antigravity reads hooks.json when it starts: restart agy, and see /hooks there for what is active",
};

/// `<repo>/.agents`, or `~/.gemini/config`.
fn config_dir(global: bool) -> Result<PathBuf> {
    Ok(if global { home()?.join(".gemini/config") } else { crate::open_repo()?.root.join(".agents") })
}

/// The prompt of a turn is the last one before this step ([`crate::native`] looks it up).
pub const BEFORE: &str = "before:";

pub fn step_id(n: u64) -> String {
    format!("step:{n}")
}

/// The step a hook names.
pub fn step_of(id: &str) -> Option<u64> {
    id.strip_prefix("step:")?.parse().ok()
}

fn parse(v: &Value) -> Hook {
    let ev = v["hookEventName"].as_str().unwrap_or("?");
    let own = v["conversationId"].as_str().unwrap_or("unknown");
    let root = v["rootConversationId"].as_str().filter(|r| !r.is_empty()).unwrap_or(own);
    let child = root != own;
    let history = opt_path(v, "transcriptPath").map(|p| super::history::best_file(&p));
    let mut id = None;
    let step = match ev {
        "SessionStart" if !child => Step::SessionStart { source: v["source"].clone(), model: v["modelName"].clone() },
        "PreInvocation" if !child && v["invocationNum"] == 0 => {
            id = v["initialNumSteps"].as_u64().map(|n| format!("{BEFORE}{n}"));
            Step::Prompt(s(v, "lastUserInput").into())
        }
        "PostToolUse" => {
            let call = &v["toolCall"];
            let name = call["name"].as_str().unwrap_or("tool");
            id = v["stepIdx"].as_u64().map(|n| if child { format!("{own}/{}", step_id(n)) } else { step_id(n) });
            let error = s(v, "error");
            Step::Tool {
                tool: json!(name),
                input: call["args"].clone(),
                output: if error.is_empty() { v["result"].clone() } else { json!({ "error": error }) },
                id: call["id"].clone(),
                summary: tool_summary(name, &call["args"]),
                writes: !READ_ONLY_TOOLS.contains(&name),
            }
        }
        "Stop" if child => Step::SubagentStop { transcript: json!(history) },
        "Stop" => Step::Stop { reply: None, data: json!({ "reason": v["terminationReason"] }) },
        "SessionStart" | "PreInvocation" | "PostInvocation" | "PreToolUse" => Step::Ignore,
        other => Step::Other { kind: other.to_lowercase(), data: v.clone() },
    };
    let mut h = Hook::new(ev, &sanitize_session(root), step);
    h.cwd = opt_path(v, "cwd").or_else(|| v["workspacePaths"][0].as_str().map(PathBuf::from));
    h.transcript_file = history.filter(|_| !child);
    h.source_id = id;
    h
}

// ---- the history ----

/// What the person typed: the rest of the step is what the client adds.
fn request(content: &str) -> &str {
    let inner = content.split_once("<USER_REQUEST>").map_or(content, |(_, r)| r);
    inner.split_once("</USER_REQUEST>").map_or(inner, |(t, _)| t).trim()
}

/// A tool's result without the times the client writes above it: what its hook has.
fn result(content: &str) -> &str {
    let mut rest = content;
    for head in ["Created At: ", "Completed At: "] {
        if rest.starts_with(head) {
            rest = rest.split_once('\n').map_or("", |(_, r)| r);
        }
    }
    rest
}

/// `…/brain/<conversation>/…`
fn conversation(path: &Path) -> Option<String> {
    let mut parts = path.components().map(|c| c.as_os_str().to_string_lossy());
    parts.find(|p| p == "brain")?;
    parts.next().map(|p| p.into_owned())
}

pub fn history(path: &Path, lines: &[&str]) -> History {
    let mut h = History { session: conversation(path), ..Default::default() };
    let rows: Vec<(usize, Value)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| Some((i, serde_json::from_str::<Value>(l).ok()?)))
        .filter(|(_, j)| j["step_index"].is_u64())
        .collect();
    let mut turn: Option<String> = None;
    // the calls of the last reply that have no result yet: results follow in the order of the calls
    let mut calls: VecDeque<Value> = VecDeque::new();
    for (i, (line, j)) in rows.iter().enumerate() {
        let n = j["step_index"].as_u64().unwrap_or(0);
        let id = step_id(n);
        let mut add = |id: String, turn: &Option<String>, what: What| {
            let time = opt_id(j, "created_at");
            h.items.push(Item { line: *line, at: n, id, turn: turn.clone(), time, what });
        };
        let content = s(j, "content");
        match s(j, "type") {
            "USER_INPUT" => {
                calls.clear();
                turn = Some(id.clone());
                add(id, &turn, What::Prompt(request(content).into()));
            }
            "PLANNER_RESPONSE" => {
                let model = opt_id(j, "model");
                if let Some(text) = opt_id(j, "thinking") {
                    add(format!("thinking:{n}"), &turn, What::Thinking { text, model: model.clone() });
                }
                if !content.is_empty() {
                    add(id, &turn, What::Message { text: content.into(), model: model.clone() });
                }
                let mut missing = vec![];
                // the input is what was not read from the cache; what was written to it is not told apart
                let tokens = Tokens {
                    input: counter(j, "input_tokens", "input", &mut missing),
                    output: counter(j, "output_tokens", "output", &mut missing),
                    cache_read: counter(j, "cache_read_tokens", "cache_read", &mut missing),
                    requests: 1,
                    ..Default::default()
                };
                let canceled = s(j, "status") == "CANCELED";
                missing.push("cache_write".into());
                // a reply that was cancelled before it began used nothing anybody knows of
                if !(canceled && missing.len() == 4) {
                    let model = model.unwrap_or_else(|| UNKNOWN_MODEL.into());
                    let usage = Usage { model, fast: false, tokens, request: tokens, missing };
                    add(format!("usage:{n}"), &turn, What::Usage(usage));
                }
                calls = j["tool_calls"].as_array().into_iter().flatten().cloned().collect();
                let next = rows[i + 1..].iter().map(|(_, j)| s(j, "type")).find(|t| *t != "SYSTEM_MESSAGE");
                if (calls.is_empty() || canceled) && next.is_none_or(|t| t == "USER_INPUT") {
                    let status = canceled.then(|| "canceled".to_string());
                    add(format!("stop:{n}"), &turn, What::Stop { status });
                }
            }
            "SYSTEM_MESSAGE" => {}
            _ if s(j, "source") == "MODEL" => {
                let Some(call) = calls.pop_front() else { continue };
                let tool = call["name"].as_str().unwrap_or("tool").to_string();
                let input = call["args"].clone();
                let summary = tool_summary(&tool, &input);
                let output = match s(j, "status") {
                    "ERROR" | "INVALID" => json!({ "error": result(content) }),
                    _ => json!(result(content)),
                };
                add(id, &turn, What::Tool { tool, input, output, call: None, summary });
            }
            _ => {}
        }
    }
    h
}

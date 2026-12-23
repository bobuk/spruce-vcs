//! Pi (`@earendil-works/pi-coding-agent`): it has no hooks in a config file but extensions, TypeScript modules it loads
//! from `.pi/extensions/` (trusted projects) or `~/.pi/agent/extensions/`. spruce installs one (`pi.ts`) that hands
//! each finished step to `spruce agent hook pi` as JSON, one after another.
//!
//! The session is Pi's; a message is told by its role and the time it began (ms), which its session file has too,
//! and a tool call by its id. Tokens come from the session file.

use super::history::{History, Item, UNKNOWN_MODEL, Usage, What};
use super::{Adapter, Hook, Layout, Step, home, opt_id, opt_path, s, tool_summary};
use serde_json::{Value, json};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal::sanitize_session;
use spruce_vcs_core::usage::Tokens;
use std::path::{Path, PathBuf};

const READ_ONLY_TOOLS: &[&str] = &["read", "grep", "find", "ls"];

/// The extension; `__SPRUCE__` stands for the binary to run.
pub const EXTENSION: &str = include_str!("pi.ts");
/// Its first line: only a file that begins with it is spruce's to replace or remove.
pub const MARK: &str = "// spruce-journal:";

pub const ADAPTER: Adapter = Adapter {
    name: "pi",
    agent: "pi",
    title: "Pi",
    events: &[
        ("session_start", None, 30),
        ("prompt", None, 60),
        ("message", None, 30),
        ("tool", None, 30),
        ("compact", None, 30),
        ("stop", None, 120),
        ("session_shutdown", None, 120),
    ],
    layout: Layout::Extension(EXTENSION),
    extra: &[],
    config_dir,
    file: "extensions/spruce.ts",
    parse,
    response: |_| None,
    identities: true,
    history: true,
    note: "Pi loads extensions when it starts: restart it or run /reload (project extensions need the project to be \
           trusted: answer Pi's question, or start it with --approve)",
};

/// `<repo>/.pi`, or `$PI_CODING_AGENT_DIR` (default `~/.pi/agent`).
fn config_dir(project: Option<&Path>) -> Result<PathBuf> {
    if let Some(root) = project {
        return Ok(root.join(".pi"));
    }
    match std::env::var("PI_CODING_AGENT_DIR").ok().filter(|d| !d.is_empty()) {
        Some(d) if d == "~" => home(),
        Some(d) => match d.strip_prefix("~/") {
            Some(rest) => Ok(home()?.join(rest)),
            None => Ok(PathBuf::from(d)),
        },
        None => Ok(home()?.join(".pi/agent")),
    }
}

/// A provider may count its calls anew for every request: the turn tells them apart.
fn tool_id(turn: Option<&str>, call: &str) -> String {
    format!("tool:{}:{call}", turn.unwrap_or(""))
}

/// `msg:user:1798005359303`
fn message_id(role: &str, at: &Value) -> Option<String> {
    at.as_u64().map(|t| format!("msg:{role}:{t}"))
}

fn parse(v: &Value) -> Hook {
    let ev = v["event"].as_str().unwrap_or("?");
    let m = &v["message"];
    let turn = v["turn"].as_u64().map(|t| t.to_string());
    let mut id = None;
    let step = match ev {
        "session_start" => Step::SessionStart { source: v["reason"].clone(), model: v["model"].clone() },
        "prompt" => {
            id = message_id("user", &m["timestamp"]);
            Step::Prompt(texts(&m["content"], "text"))
        }
        "message" => {
            id = message_id("assistant", &m["timestamp"]);
            Step::Message(texts(&m["content"], "text"))
        }
        "tool" => {
            let name = v["tool"].as_str().unwrap_or("tool");
            id = opt_id(v, "id").map(|call| tool_id(turn.as_deref(), &call));
            Step::Tool {
                tool: json!(name),
                input: v["input"].clone(),
                output: output(&v["result"]["content"], v["isError"] == true),
                id: v["id"].clone(),
                summary: tool_summary(name, &v["input"]),
                writes: !READ_ONLY_TOOLS.contains(&name),
            }
        }
        "compact" => Step::Compact { trigger: v["reason"].clone() },
        "stop" => {
            id = v["last"].as_u64().map(|t| format!("stop:{t}"));
            let status = v["status"].as_str().filter(|s| *s != "stop");
            Step::Stop { reply: None, data: status.map_or(json!({}), |s| json!({ "status": s })) }
        }
        "session_shutdown" => Step::SessionEnd { reason: s(v, "reason").into() },
        _ => Step::Ignore,
    };
    let mut h = Hook::new(ev, &sanitize_session(v["session"].as_str().unwrap_or("unknown")), step);
    h.cwd = opt_path(v, "cwd");
    h.transcript_file = opt_path(v, "file");
    h.source_id = id;
    h.turn = turn;
    h.model = opt_id(m, "model");
    h
}

// ---- the session file ----

/// The blocks of a message that are of this kind; a message may be plain text.
fn texts(content: &Value, kind: &str) -> String {
    match content {
        Value::String(t) if kind == "text" => t.clone(),
        Value::Array(blocks) => {
            let parts: Vec<&str> =
                blocks.iter().filter(|b| b["type"] == kind).filter_map(|b| b[kind].as_str()).collect();
            parts.join("\n")
        }
        _ => String::new(),
    }
}

fn output(content: &Value, error: bool) -> Value {
    let text = texts(content, "text");
    if error { json!({ "error": text }) } else { json!(text) }
}

/// `usage` of a message. Pi fills in zeros where a provider reports nothing: a request that neither read nor wrote
/// anything was not measured.
fn usage(u: &Value, model: &str) -> Option<Usage> {
    if !u.is_object() {
        return None;
    }
    let mut missing = vec![];
    let mut n = |key: &str, name: &str| super::history::counter(u, key, name, &mut missing);
    let (input, output) = (n("input", "input"), n("output", "output"));
    let (cache_read, written) = (n("cacheRead", "cache_read"), n("cacheWrite", "cache_write"));
    let hour = u["cacheWrite1h"].as_u64().unwrap_or(0).min(written);
    let tokens = Tokens { input, output, cache_write: written - hour, cache_write_1h: hour, cache_read, requests: 1 };
    if tokens.total() == 0 {
        missing = ["input", "output", "cache_read", "cache_write"].map(String::from).to_vec();
    }
    let model = if model.is_empty() { UNKNOWN_MODEL } else { model }.to_string();
    Some(Usage { model, fast: false, tokens, request: tokens, missing })
}

pub fn history(lines: &[&str]) -> History {
    let rows: Vec<(usize, Value)> =
        lines.iter().enumerate().filter_map(|(i, l)| Some((i, serde_json::from_str(l).ok()?))).collect();
    let mut h = History::default();
    let Some((_, head)) = rows.first() else { return h };
    h.session = opt_id(head, "id");
    // a fork starts with a copy of its parent's entries, which the parent's journal has
    let ms = |j: &Value| j["timestamp"].as_str().map_or(0, spruce_vcs_core::util::ts_ms);
    let since = if head["parentSession"].is_null() { 0 } else { ms(head) };
    let (mut turn, mut model): (Option<String>, String) = (None, String::new());
    // the calls of the last replies: a result has only the id
    let mut calls: Vec<(String, Value)> = vec![];
    for (i, (line, j)) in rows.iter().enumerate() {
        if j["type"] == "model_change" {
            model = s(j, "modelId").into();
        }
        let m = &j["message"];
        let role = s(m, "role");
        if ms(j) < since {
            if role == "assistant" {
                model = s(m, "model").into();
            }
            continue;
        }
        let mut add = |id: String, turn: &Option<String>, what: What| {
            let time = opt_id(j, "timestamp");
            h.items.push(Item { line: *line, at: *line as u64, id, turn: turn.clone(), time, what });
        };
        let entry = opt_id(j, "id").unwrap_or_else(|| format!("line:{line}"));
        match (s(j, "type"), role) {
            ("message", "user") => {
                turn = m["timestamp"].as_u64().map(|t| t.to_string());
                let id = message_id(role, &m["timestamp"]).unwrap_or(entry);
                add(id, &turn, What::Prompt(texts(&m["content"], "text")));
            }
            ("message", "assistant") => {
                model = s(m, "model").into();
                let named = Some(model.clone()).filter(|m| !m.is_empty());
                let thinking = texts(&m["content"], "thinking");
                if !thinking.is_empty() {
                    add(format!("thinking:{entry}"), &turn, What::Thinking { text: thinking, model: named.clone() });
                }
                let text = texts(&m["content"], "text");
                if !text.is_empty() {
                    let id = message_id(role, &m["timestamp"]).unwrap_or(entry.clone());
                    add(id, &turn, What::Message { text: text.clone(), model: named });
                }
                calls.extend(
                    m["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|b| b["type"] == "toolCall")
                        .map(|b| (s(b, "id").to_string(), b["arguments"].clone())),
                );
                let ended = matches!(s(m, "stopReason"), "stop" | "length" | "error" | "aborted");
                let failed = matches!(s(m, "stopReason"), "error" | "aborted");
                if let Some(u) = usage(&m["usage"], &model).filter(|u| !(failed && u.tokens.total() == 0)) {
                    add(format!("usage:{entry}"), &turn, What::Usage(u));
                }
                // a reply that failed may be tried again
                let next = rows[i + 1..].iter().find(|(_, j)| j["type"] == "message").map(|(_, j)| &j["message"]);
                if ended && next.is_none_or(|m| m["role"] == "user") {
                    let status = (s(m, "stopReason") != "stop").then(|| s(m, "stopReason").to_string());
                    let id = m["timestamp"].as_u64().map_or(entry, |t| t.to_string());
                    add(format!("stop:{id}"), &turn, What::Stop { status });
                }
            }
            ("message", "toolResult") => {
                let id = s(m, "toolCallId").to_string();
                let input = calls.iter().rposition(|(c, _)| *c == id).map_or(Value::Null, |i| calls.remove(i).1);
                let tool = s(m, "toolName").to_string();
                let summary = tool_summary(&tool, &input);
                let output = output(&m["content"], m["isError"] == true);
                let what = What::Tool { tool, input, output, call: Some(id.clone()), summary };
                add(tool_id(turn.as_deref(), &id), &turn, what);
                // a tool that asked a model itself; Pi does not say which
                if let Some(u) = usage(&m["usage"], UNKNOWN_MODEL) {
                    add(format!("usage:{entry}"), &turn, What::Usage(u));
                }
            }
            ("usage", _) => {
                if let Some(u) = usage(&j["usage"], s(j, "model")) {
                    add(format!("usage:{entry}"), &turn, What::Usage(u));
                }
            }
            // made by the model of the session
            ("compaction" | "branch_summary", _) => {
                if let Some(u) = usage(&j["usage"], &model) {
                    add(format!("usage:{entry}"), &turn, What::Usage(u));
                }
            }
            _ => {}
        }
    }
    h
}

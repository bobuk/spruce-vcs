//! OpenAI Codex CLI: hooks in `.codex/hooks.json` (trusted projects) or `$CODEX_HOME/hooks.json`.
//! Events and payloads follow Claude Code's (`session_id`, `cwd`, `tool_name`, `tool_input`,
//! `tool_response`, `last_assistant_message`, …) and add `turn_id`; timeouts are in seconds.
//!
//! Intermediate replies, tool calls whose hook did not run and token counts are in the rollout
//! (`$CODEX_HOME/sessions/…/rollout-*.jsonl`). Codex does not promise that its format stays: what [`history`] does not
//! know it passes over.

use super::history::{History, Item, UNKNOWN_MODEL, Usage, What, counter};
use super::{Adapter, Hook, Layout, claude_like_step, dot_dir, opt_id, opt_path, s, tool_summary};
use serde_json::{Value, json};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal::sanitize_session;
use spruce_vcs_core::usage::Tokens;
use std::path::{Path, PathBuf};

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
    identities: true,
    history: true,
    note: "Codex runs new hooks only after you review and trust them: open /hooks in Codex (project hooks also need \
           the project to be trusted)",
};

/// `<repo>/.codex`, or `$CODEX_HOME` (default `~/.codex`).
fn config_dir(project: Option<&Path>) -> Result<PathBuf> {
    if project.is_none()
        && let Some(d) = std::env::var_os("CODEX_HOME").filter(|d| !d.is_empty())
    {
        return Ok(PathBuf::from(d));
    }
    dot_dir(project, ".codex")
}

/// `apply_patch` carries the whole patch in `command`: name the files instead.
fn summary(v: &Value) -> String {
    summary_of(v["tool_name"].as_str().unwrap_or("tool"), &v["tool_input"])
}

fn summary_of(tool: &str, input: &Value) -> String {
    if tool == "apply_patch" {
        let files: Vec<&str> = match (input["command"].as_str().or(input["input"].as_str()), &input["changes"]) {
            (Some(patch), _) => patch
                .lines()
                .filter_map(|l| {
                    ["*** Add File: ", "*** Update File: ", "*** Delete File: "].iter().find_map(|p| l.strip_prefix(p))
                })
                .collect(),
            (None, Value::Object(changes)) => changes.keys().map(String::as_str).collect(),
            _ => vec![],
        };
        if !files.is_empty() {
            return spruce_vcs_core::util::one_line(&format!("apply_patch {}", files.join(", ")), 120);
        }
    }
    tool_summary(tool, input)
}

fn parse(v: &Value) -> Hook {
    let ev = v["hook_event_name"].as_str().unwrap_or("?");
    let mut h = Hook::new(
        ev,
        &sanitize_session(v["session_id"].as_str().unwrap_or("unknown")),
        claude_like_step(v, READ_ONLY_TOOLS, summary),
    );
    h.cwd = opt_path(v, "cwd");
    h.transcript_file = opt_path(v, "transcript_path");
    h.turn = opt_id(v, "turn_id");
    if ev == "Stop" {
        h.source_id = h.turn.as_deref().map(stop_id);
    }
    h
}

fn stop_id(turn: &str) -> String {
    format!("stop:{turn}")
}

// ---- the rollout ----

pub fn is_record(j: &Value) -> bool {
    let kind = j["type"].as_str().unwrap_or("");
    kind == "session_meta"
        || matches!(kind, "event_msg" | "response_item" | "turn_context" | "token_usage_record" | "compacted")
            && j["payload"].is_object()
}

/// Where the records of the thread itself begin: a forked thread (most subagents) starts with a copy of its parent's
/// history, which the parent's journal has.
fn own_start(rows: &[(usize, Value)]) -> usize {
    let meta = |j: &Value| (j["type"] == "session_meta").then(|| j["payload"]["id"].clone());
    let Some(own) = rows.first().and_then(|(_, j)| meta(j)) else { return 0 };
    if !rows.iter().filter_map(|(_, j)| meta(j)).any(|id| id != own) {
        return 0;
    }
    if let Some(i) = rows.iter().position(|(_, j)| own.is_string() && j["payload"]["thread_id"] == own) {
        return i;
    }
    // no thread ids (older versions): the copy is written at once, when the thread is made
    let ms = |j: &Value| j["timestamp"].as_str().map_or(0, spruce_vcs_core::util::ts_ms);
    let made = ms(&rows[0].1);
    rows.iter().position(|(_, j)| ms(j) > made + 1000).unwrap_or(rows.len())
}

/// Codex counts for the whole thread; what is counted already is taken off.
#[derive(Default)]
struct Counted {
    tokens: Tokens,
}

fn tokens_of(u: &Value) -> (Tokens, Vec<String>) {
    let mut missing = vec![];
    // the input includes what was read from the cache and written to it
    let input = counter(u, "input_tokens", "input", &mut missing);
    let output = counter(u, "output_tokens", "output", &mut missing);
    let cache_read = counter(u, "cached_input_tokens", "cache_read", &mut missing);
    let cache_write = counter(u, "cache_write_input_tokens", "cache_write", &mut missing);
    let input = input.saturating_sub(cache_read).saturating_sub(cache_write);
    (Tokens { input, output, cache_write, cache_read, ..Default::default() }, missing)
}

impl Counted {
    /// The usage since the last count, when `total` says there was any; `last` is the request it came from.
    fn next(&mut self, total: &Value, last: &Value, model: &str, fast: bool) -> Option<Usage> {
        if !total.is_object() {
            return None;
        }
        let (now, missing) = tokens_of(total);
        let (request, _) = tokens_of(last);
        if now == self.tokens {
            return None;
        }
        let c = &self.tokens;
        let fell = now.input < c.input
            || now.output < c.output
            || now.cache_read < c.cache_read
            || now.cache_write < c.cache_write;
        let mut tokens = match (fell, last.is_object()) {
            (false, _) => now.take_new(&mut self.tokens.clone()),
            // the counter began anew
            (true, true) => request,
            (true, false) => now,
        };
        self.tokens = now;
        if tokens == Tokens::default() {
            return None;
        }
        tokens.requests = 1;
        let request = if last.is_object() { request } else { tokens };
        let model = if model.is_empty() { UNKNOWN_MODEL } else { model }.to_string();
        Some(Usage { model, fast, tokens, request, missing })
    }
}

fn texts(content: &Value) -> String {
    let parts: Vec<&str> = content.as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
    parts.join("\n")
}

/// `["bash", "-lc", "ls"]` → `ls`: what the hook of the call has.
fn command_of(v: &Value) -> Value {
    match v {
        Value::Array(a) if a.len() == 3 && a[1].as_str().is_some_and(|f| f.starts_with('-')) => a[2].clone(),
        Value::Array(a) => json!(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        v => v.clone(),
    }
}

/// A finished step of a rollout with `history_mode` "paginated" (since 0.14x): each has an id, the one its hook has.
fn item(it: &Value) -> Option<What> {
    let tool = |tool: &str, input: Value, output: Value| What::Tool {
        tool: tool.into(),
        summary: summary_of(tool, &input),
        input,
        output,
        call: opt_id(it, "id"),
    };
    Some(match it["type"].as_str()? {
        "UserMessage" => What::Prompt(texts(&it["content"])),
        "AgentMessage" => What::Message { text: texts(&it["content"]), model: None },
        "Reasoning" => {
            let parts: Vec<&str> = it["summary_text"].as_array()?.iter().filter_map(Value::as_str).collect();
            What::Thinking { text: parts.join("\n"), model: None }
        }
        "CommandExecution" => {
            tool("Bash", json!({ "command": command_of(&it["command"]) }), it["aggregated_output"].clone())
        }
        "FileChange" => tool("apply_patch", json!({ "changes": it["changes"] }), it["stdout"].clone()),
        "McpToolCall" => tool(
            &format!("mcp__{}__{}", s(it, "server"), s(it, "tool")),
            it["arguments"].clone(),
            if it["result"].is_null() { it["error"].clone() } else { it["result"].clone() },
        ),
        "WebSearch" => tool("web_search", json!({ "query": it["query"] }), Value::Null),
        "Extension" if it["kind"] == "web.search" => {
            tool("web_search", json!({ "query": it["query"] }), it["results"].clone())
        }
        "Extension" if it["kind"] == "image_gen.generation" => {
            tool("image_generation", json!({ "prompt": it["revisedPrompt"] }), it["savedPath"].clone())
        }
        "ImageView" => tool("view_image", json!({ "path": it["path"] }), Value::Null),
        _ => return None,
    })
}

/// The call of a tool in a rollout without items. `None`: a script of code mode, whose calls have hooks of their own
/// under ids the rollout does not have.
fn call(p: &Value) -> Option<(String, Value)> {
    let name = s(p, "name");
    let args = match (&p["arguments"], &p["input"]) {
        (Value::String(a), _) => serde_json::from_str(a).unwrap_or_else(|_| json!({ "input": a })),
        (_, Value::String(i)) => json!({ "command": i }),
        _ => Value::Null,
    };
    match name {
        "" => None,
        "exec" if p["type"] == "custom_tool_call" => None,
        "exec_command" | "shell" | "shell_command" | "local_shell" => {
            let cmd = if args["cmd"].is_null() { &args["command"] } else { &args["cmd"] };
            Some(("Bash".into(), json!({ "command": command_of(cmd) })))
        }
        name => Some((name.into(), args)),
    }
}

pub fn history(lines: &[&str]) -> History {
    let mut rows: Vec<(usize, Value)> = vec![];
    let mut paginated = false;
    for (i, l) in lines.iter().enumerate() {
        // the model's own view of the conversation: most of the file, and the items tell the same
        if paginated && l.contains("\"type\":\"response_item\"") && !l.contains("\"type\":\"event_msg\"") {
            continue;
        }
        let Ok(j) = serde_json::from_str::<Value>(l) else { continue };
        if j["type"] == "session_meta" && rows.is_empty() {
            paginated = j["payload"]["history_mode"] == "paginated";
        }
        rows.push((i, j));
    }
    let mut h = History {
        session: rows.first().and_then(|(_, j)| j["payload"]["id"].as_str()).map(String::from),
        ..Default::default()
    };
    let (mut turn, mut model, mut fast): (Option<String>, String, bool) = (None, String::new(), false);
    let mut counted = Counted::default();
    // calls that have no result yet: (call id, tool, input)
    let mut open: Vec<(String, String, Value)> = vec![];
    let mut calls: Vec<String> = vec![];
    for (line, j) in &rows[own_start(&rows)..] {
        let p = &j["payload"];
        let time = j["timestamp"].as_str().map(String::from);
        let mut add = |id: String, turn: &Option<String>, what: What| {
            h.items.push(Item { line: *line, at: *line as u64, id, turn: turn.clone(), time: time.clone(), what });
        };
        let by_line = || format!("line:{line}");
        match (j["type"].as_str().unwrap_or(""), p["type"].as_str().unwrap_or("")) {
            ("turn_context", _) => {
                turn = opt_id(p, "turn_id").or(turn);
                model = p["model"].as_str().map_or(model, String::from);
            }
            ("token_usage_record", _) => {
                let model = p["model"].as_str().unwrap_or(&model);
                if let Some(u) = counted.next(&p["thread_token_usage"], &p["usage"], model, fast) {
                    let turn = opt_id(p, "turn_id").or(turn.clone());
                    add(opt_id(p, "response_id").unwrap_or_else(by_line), &turn, What::Usage(u));
                }
            }
            ("event_msg", "token_count") => {
                let info = &p["info"];
                if let Some(u) = counted.next(&info["total_token_usage"], &info["last_token_usage"], &model, fast) {
                    add(by_line(), &turn, What::Usage(u));
                }
            }
            ("event_msg", "thread_settings_applied") => {
                let set = &p["thread_settings"];
                fast = matches!(set["service_tier"].as_str(), Some("fast" | "priority"));
                model = set["model"].as_str().map_or(model, String::from);
            }
            ("event_msg", "task_started") => turn = opt_id(p, "turn_id").or(turn),
            ("event_msg", kind @ ("task_complete" | "turn_aborted")) => {
                let turn_id = opt_id(p, "turn_id").or(turn.clone());
                for (id, tool, input) in open.drain(..) {
                    let what = What::Tool {
                        summary: summary_of(&tool, &input),
                        tool,
                        input,
                        output: Value::Null,
                        call: Some(id.clone()),
                    };
                    add(id, &turn_id, what);
                }
                let status = (kind == "turn_aborted").then(|| p["reason"].as_str().unwrap_or("aborted").to_string());
                add(turn_id.as_deref().map_or_else(by_line, stop_id), &turn_id, What::Stop { status });
            }
            ("event_msg", "item_completed") => {
                if let Some(mut what) = item(&p["item"]) {
                    if let What::Message { model: m, .. } | What::Thinking { model: m, .. } = &mut what {
                        *m = (!model.is_empty()).then(|| model.clone());
                    }
                    let turn = opt_id(p, "turn_id").or(turn.clone());
                    add(opt_id(&p["item"], "id").unwrap_or_else(by_line), &turn, what);
                }
            }
            // rollouts without items
            ("event_msg", "user_message") if !paginated => {
                add(by_line(), &turn, What::Prompt(s(p, "message").into()));
            }
            ("event_msg", "agent_message") if !paginated => {
                let model = (!model.is_empty()).then(|| model.clone());
                add(by_line(), &turn, What::Message { text: s(p, "message").into(), model });
            }
            ("event_msg", "agent_reasoning") if !paginated => {
                let model = (!model.is_empty()).then(|| model.clone());
                add(by_line(), &turn, What::Thinking { text: s(p, "text").into(), model });
            }
            // a patch run through the shell has no call of its own
            ("event_msg", "patch_apply_end") if !paginated => {
                let id = opt_id(p, "call_id").unwrap_or_else(by_line);
                if !calls.contains(&id) {
                    let input = json!({ "changes": p["changes"] });
                    let summary = summary_of("apply_patch", &input);
                    let (tool, output) = ("apply_patch".into(), p["stdout"].clone());
                    add(id.clone(), &turn, What::Tool { tool, input, output, call: Some(id), summary });
                }
            }
            ("response_item", "function_call" | "custom_tool_call") if !paginated => {
                let id = opt_id(p, "call_id").unwrap_or_else(by_line);
                calls.push(id.clone());
                if let Some((tool, input)) = call(p) {
                    open.push((id, tool, input));
                }
            }
            ("response_item", "function_call_output" | "custom_tool_call_output") if !paginated => {
                if let Some(i) = open.iter().position(|(id, ..)| p["call_id"] == *id) {
                    let (id, tool, input) = open.remove(i);
                    let summary = summary_of(&tool, &input);
                    let output = p["output"].clone();
                    add(id.clone(), &turn, What::Tool { tool, input, output, call: Some(id), summary });
                }
            }
            _ => {}
        }
    }
    h
}

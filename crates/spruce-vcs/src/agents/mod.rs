//! Journal adapters for coding agents other than Claude Code (Codex CLI, Gemini CLI, Cursor).
//!
//! Each adapter turns its agent's hook payload into a [`Hook`] with an agent-independent [`Step`]; the
//! journal logic shared with Claude Code (`agent::handle_step`) records it. Installation merges spruce
//! hooks into the agent's JSON config (backing it up) and puts the spruce skill into `.agents/skills/`,
//! which all three agents read.

pub mod codex;
pub mod cursor;
pub mod gemini;

use crate::agent::{SKILL, load_settings, save_settings};
use serde_json::{Value, json};
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::output::Out;
use spruce_vcs_core::util::one_line;
use std::path::{Path, PathBuf};

/// One agent step in agent-independent form.
pub enum Step {
    SessionStart {
        source: Value,
        model: Value,
    },
    /// A user prompt (starts the turn, plans the lazy branch start).
    Prompt(String),
    /// A tool about to run.
    ToolCall {
        tool: Value,
        input: Value,
        id: Value,
        summary: String,
    },
    /// A tool that ran; `writes` = it may have changed files (snapshot, lazy branch start).
    Tool {
        tool: Value,
        input: Value,
        output: Value,
        id: Value,
        summary: String,
        writes: bool,
    },
    /// An agent reply reported by the hook itself (agents without a readable transcript).
    Message(String),
    Thinking(String),
    SubagentStop {
        transcript: Value,
    },
    Compact {
        trigger: Value,
    },
    Notification(String),
    /// End of a turn: checkpoint, push. `reply` is the agent's last message when the hook carries it.
    Stop {
        reply: Option<String>,
        data: Value,
    },
    SessionEnd {
        reason: String,
    },
    Other {
        kind: String,
        data: Value,
    },
    Ignore,
}

/// A parsed hook call.
pub struct Hook {
    /// The agent's own event name (for the hook log).
    pub event: String,
    pub session: String,
    pub cwd: Option<PathBuf>,
    /// Claude Code transcript to import prompts and replies from (Claude-format JSONL only).
    pub transcript: Option<PathBuf>,
    /// The agent's transcript file to attach at the end of the session (any format).
    pub transcript_file: Option<PathBuf>,
    pub step: Step,
}

impl Hook {
    pub fn new(event: &str, session: &str, step: Step) -> Hook {
        Hook { event: event.into(), session: session.into(), cwd: None, transcript: None, transcript_file: None, step }
    }
}

/// Where hooks live in an agent's config file.
#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    /// `{"hooks": {Event: [{"matcher": .., "hooks": [{"type": "command", "command": .., "timeout": ..}]}]}}`
    /// (Claude Code, Codex, Gemini CLI).
    Nested,
    /// `{"version": 1, "hooks": {event: [{"command": .., "timeout": ..}]}}` (Cursor).
    Flat,
}

pub struct Adapter {
    /// CLI name: `spruce agent hook <name>`.
    pub name: &'static str,
    /// The `agent` field of journal events.
    pub agent: &'static str,
    pub title: &'static str,
    /// (event, matcher, timeout in the agent's unit)
    pub events: &'static [(&'static str, Option<&'static str>, u64)],
    pub layout: Layout,
    /// Extra fields for each hook definition (e.g. Gemini's `name`).
    pub extra: &'static [(&'static str, &'static str)],
    /// The agent's config directory: project (`<repo>/.codex`) or user (`~/.codex`).
    pub config_dir: fn(global: bool) -> Result<PathBuf>,
    pub file: &'static str,
    pub parse: fn(&Value) -> Hook,
    /// What to print on stdout for an event (some agents expect JSON).
    pub response: fn(&str) -> Option<&'static str>,
    pub note: &'static str,
}

pub const ADAPTERS: [&Adapter; 3] = [&codex::ADAPTER, &gemini::ADAPTER, &cursor::ADAPTER];

pub fn find(name: &str) -> Option<&'static Adapter> {
    ADAPTERS.iter().copied().find(|a| a.name == name)
}

pub fn supported() -> String {
    std::iter::once("claude").chain(ADAPTERS.iter().map(|a| a.name)).collect::<Vec<_>>().join(", ")
}

pub fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| Error::new(USAGE, "no_home", "HOME is not set"))
}

/// `<repo>/<dir>` or `~/<dir>`.
pub fn dot_dir(global: bool, dir: &str) -> Result<PathBuf> {
    Ok(if global { home()?.join(dir) } else { crate::open_repo()?.root.join(dir) })
}

impl Adapter {
    pub fn config_path(&self, global: bool) -> Result<PathBuf> {
        Ok((self.config_dir)(global)?.join(self.file))
    }

    fn needle(&self) -> String {
        format!("agent hook {}", self.name)
    }

    fn is_ours(&self, entry: &Value) -> bool {
        let needle = self.needle();
        let ours = |h: &Value| h["command"].as_str().is_some_and(|c| c.contains(&needle));
        match self.layout {
            Layout::Flat => ours(entry),
            Layout::Nested => entry["hooks"].as_array().is_some_and(|hs| hs.iter().any(ours)),
        }
    }

    pub fn has_our_hooks(&self, settings: &Value) -> bool {
        settings["hooks"]
            .as_object()
            .is_some_and(|h| h.values().filter_map(Value::as_array).flatten().any(|e| self.is_ours(e)))
    }

    /// Whether spruce hooks for this agent are installed at the given level.
    pub fn installed(&self, global: bool) -> bool {
        self.config_path(global).ok().and_then(|p| load_settings(&p).ok()).is_some_and(|v| self.has_our_hooks(&v))
    }

    fn entry(&self, cmd: &str, matcher: Option<&str>, timeout: u64) -> Value {
        let mut h = json!({ "type": "command", "command": cmd, "timeout": timeout });
        for (k, v) in self.extra {
            h[*k] = json!(v);
        }
        let mut e = match self.layout {
            Layout::Flat => h,
            Layout::Nested => json!({ "hooks": [h] }),
        };
        if let Some(m) = matcher {
            e["matcher"] = json!(m);
        }
        e
    }
}

/// `.agents/skills/spruce` at the project or user level (read by Codex, Gemini CLI and Cursor).
fn skill_dir(global: bool) -> Result<PathBuf> {
    Ok(dot_dir(global, ".agents")?.join("skills/spruce"))
}

pub fn install(a: &Adapter, global: bool, absolute: bool) -> Result<Out> {
    let path = a.config_path(global)?;
    let cmd = if absolute || global {
        format!("'{}' agent hook {}", std::env::current_exe()?.display(), a.name)
    } else {
        format!("spruce agent hook {}", a.name)
    };
    let mut settings = load_settings(&path)?;
    let obj = settings.as_object_mut().expect("object");
    if a.layout == Layout::Flat && !obj.contains_key("version") {
        obj.insert("version".into(), json!(1));
    }
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().ok_or_else(|| Error::new(USAGE, "bad_settings", "\"hooks\" is not an object"))?;
    let mut added = vec![];
    for (ev, matcher, timeout) in a.events {
        let arr = hooks.entry(*ev).or_insert_with(|| json!([]));
        let Some(arr) = arr.as_array_mut() else { continue };
        if arr.iter().any(|e| a.is_ours(e)) {
            continue;
        }
        arr.push(a.entry(&cmd, *matcher, *timeout));
        added.push(*ev);
    }
    let backup = if added.is_empty() { None } else { save_settings(&path, &settings)? };
    let skill = skill_dir(global)?.join("SKILL.md");
    let skill_written = std::fs::read_to_string(&skill).ok().as_deref() != Some(SKILL);
    if skill_written {
        std::fs::create_dir_all(skill.parent().expect("parent"))?;
        std::fs::write(&skill, SKILL)?;
    }
    // Hooks at both levels would record every step twice.
    let duplicate = a.config_path(!global).ok().filter(|p| *p != path && a.installed(!global));
    let mut human = format!("{} hooks: {} ({} added)", a.title, path.display(), added.len());
    if let Some(b) = &backup {
        human.push_str(&format!("\nbackup: {}", b.display()));
    }
    if skill_written {
        human.push_str(&format!("\nskill: {}", skill.display()));
    }
    if !a.note.is_empty() {
        human.push('\n');
        human.push_str(a.note);
    }
    if global {
        human.push_str("\nhooks act only in repositories set up with spruce");
    }
    if let Some(d) = &duplicate {
        human.push_str(&format!("\nwarning: spruce hooks are also in {}; steps will be recorded twice", d.display()));
    }
    let out = Out::new(
        human,
        json!({ "agent": a.name, "settings": path, "added": added, "backup": backup, "skill": skill,
                "skill_written": skill_written, "duplicate": duplicate }),
    );
    Ok(if global { out } else { out.next("spruce commit") })
}

pub fn uninstall(a: &Adapter, global: bool) -> Result<Out> {
    let path = a.config_path(global)?;
    let mut settings = load_settings(&path)?;
    let mut removed = 0;
    if let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
        let needle = a.needle();
        let ours = |h: &Value| h["command"].as_str().is_some_and(|c| c.contains(&needle));
        for arr in hooks.values_mut().filter_map(Value::as_array_mut) {
            match a.layout {
                Layout::Flat => {
                    let before = arr.len();
                    arr.retain(|e| !ours(e));
                    removed += before - arr.len();
                }
                Layout::Nested => {
                    for e in arr.iter_mut() {
                        if let Some(hs) = e.get_mut("hooks").and_then(Value::as_array_mut) {
                            let before = hs.len();
                            hs.retain(|h| !ours(h));
                            removed += before - hs.len();
                        }
                    }
                    arr.retain(|e| e["hooks"].as_array().is_none_or(|hs| !hs.is_empty()));
                }
            }
        }
        hooks.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
    }
    if settings["hooks"].as_object().is_some_and(|h| h.is_empty()) {
        settings.as_object_mut().expect("object").remove("hooks");
    }
    let backup = if removed > 0 { save_settings(&path, &settings)? } else { None };
    // the skill is shared by all adapters at this level: keep it while another one is installed
    let shared = ADAPTERS.iter().any(|o| o.name != a.name && o.installed(global));
    let dir = skill_dir(global)?;
    let skill_removed = !shared
        && std::fs::read_to_string(dir.join("SKILL.md")).is_ok_and(|s| s.starts_with("---\nname: spruce\n"))
        && std::fs::remove_dir_all(&dir).is_ok();
    Ok(Out::new(
        format!(
            "removed {removed} spruce hook(s) from {}{}",
            path.display(),
            if skill_removed { " and the skill" } else { "" }
        ),
        json!({ "agent": a.name, "settings": path, "removed": removed, "backup": backup,
                "skill_removed": skill_removed }),
    ))
}

// ---- payload helpers shared by the adapters ----

pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

pub fn opt_path(v: &Value, k: &str) -> Option<PathBuf> {
    v[k].as_str().filter(|p| !p.is_empty()).map(PathBuf::from)
}

/// `<tool> <its most telling argument>`.
pub fn tool_summary(tool: &str, input: &Value) -> String {
    let arg = [
        "file_path",
        "command",
        "pattern",
        "url",
        "path",
        "description",
        "query",
        "prompt",
        "absolute_path",
        "dir_path",
        "target_file",
    ]
    .iter()
    .find_map(|k| match &input[*k] {
        Value::String(s) => Some(s.clone()),
        // e.g. Codex `command: ["bash", "-lc", "…"]`
        Value::Array(a) => Some(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    })
    .unwrap_or_default();
    one_line(&format!("{tool} {arg}"), 120)
}

/// Mapping for agents whose hooks follow Claude Code's event names and fields (Claude Code, Codex).
pub fn claude_like_step(v: &Value, read_only: &[&str], summary: fn(&Value) -> String) -> Step {
    let tool = |writes: Option<bool>| {
        let (tool, input, id) = (v["tool_name"].clone(), v["tool_input"].clone(), v["tool_use_id"].clone());
        match writes {
            None => Step::ToolCall { tool, input, id, summary: summary(v) },
            Some(writes) => {
                Step::Tool { tool, input, id, output: v["tool_response"].clone(), summary: summary(v), writes }
            }
        }
    };
    match s(v, "hook_event_name") {
        "SessionStart" => Step::SessionStart { source: v["source"].clone(), model: v["model"].clone() },
        "UserPromptSubmit" => Step::Prompt(s(v, "prompt").into()),
        "PreToolUse" => tool(None),
        "PostToolUse" => tool(Some(!read_only.contains(&s(v, "tool_name")))),
        "SubagentStop" => Step::SubagentStop { transcript: v["agent_transcript_path"].clone() },
        "PreCompact" => Step::Compact { trigger: v["trigger"].clone() },
        "Notification" => Step::Notification(s(v, "message").into()),
        "Stop" => Step::Stop { reply: v["last_assistant_message"].as_str().map(String::from), data: json!({}) },
        "SessionEnd" => Step::SessionEnd { reason: s(v, "reason").into() },
        other => Step::Other { kind: other.to_lowercase(), data: v.clone() },
    }
}

/// File name for an attached transcript: `transcript.<ext of the original>`.
pub fn transcript_name(path: &Path) -> String {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) => format!("transcript.{e}"),
        None => "transcript".into(),
    }
}

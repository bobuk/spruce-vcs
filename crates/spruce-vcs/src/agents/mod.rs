//! Journal adapters for coding agents other than Claude Code (Codex CLI, Antigravity, Pi, Cursor, Gemini CLI).
//!
//! Each adapter turns its agent's hook payload into a [`Hook`] with an agent-independent [`Step`]; the
//! journal logic shared with Claude Code (`agent::handle_step`) records it, completed from the agent's own session
//! history where spruce can read that ([`history`]). Installation merges spruce hooks into the agent's JSON config
//! (backing it up), or writes its extension, and puts the spruce skill where the agent reads it.

pub mod antigravity;
pub mod codex;
pub mod cursor;
pub mod gemini;
pub mod history;
pub mod pi;

use crate::agent::{LANDING_NOTE, SKILL, load_settings, save_settings};
use serde_json::{Map, Value, json};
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
    /// The agent's transcript file to attach at the end of the session (any format), and to complete the journal from
    /// ([`Adapter::history`]).
    pub transcript_file: Option<PathBuf>,
    /// What the agent calls the turn the step belongs to.
    pub turn: Option<String>,
    /// What tells this step from every other one of the session, as the agent's history has it ([`history::Item::id`]).
    pub source_id: Option<String>,
    /// The model that wrote a reply.
    pub model: Option<String>,
    pub step: Step,
}

impl Hook {
    pub fn new(event: &str, session: &str, step: Step) -> Hook {
        Hook {
            event: event.into(),
            session: session.into(),
            cwd: None,
            transcript: None,
            transcript_file: None,
            turn: None,
            source_id: None,
            model: None,
            step,
        }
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
    /// `{<name>: {Event: [{"type": "command", "command": .., "timeout": ..}]}}`, tool events as in `Nested`
    /// (Antigravity).
    Named(&'static str),
    /// No config: a module with this source, which calls the hook itself (Pi).
    Extension(&'static str),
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
    /// The agent's config directory: of the project with this root (`<repo>/.codex`), or the user's (`~/.codex`).
    pub config_dir: fn(project: Option<&Path>) -> Result<PathBuf>,
    pub file: &'static str,
    pub parse: fn(&Value) -> Hook,
    /// What to print on stdout for an event (some agents expect JSON).
    pub response: fn(&str) -> Option<&'static str>,
    /// Its hooks name turns and calls: a step delivered twice is recorded once, the same words said twice are two.
    pub identities: bool,
    /// The journal is completed from the agent's session history ([`history::Format`]).
    pub history: bool,
    /// How the hooks become active.
    pub note: &'static str,
}

pub const ADAPTERS: [&Adapter; 5] =
    [&codex::ADAPTER, &antigravity::ADAPTER, &pi::ADAPTER, &cursor::ADAPTER, &gemini::ADAPTER];

pub fn find(name: &str) -> Option<&'static Adapter> {
    ADAPTERS.iter().copied().find(|a| a.name == name)
}

/// The adapter whose journal events have this `agent`.
pub fn of_journal(agent: &str) -> Option<&'static Adapter> {
    ADAPTERS.iter().copied().find(|a| a.agent == agent)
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
pub fn dot_dir(project: Option<&Path>, dir: &str) -> Result<PathBuf> {
    Ok(match project {
        Some(root) => root.join(dir),
        None => home()?.join(dir),
    })
}

/// The root of the project here, for a setup that is not `global`.
fn project_of(global: bool) -> Result<Option<PathBuf>> {
    Ok(if global { None } else { Some(crate::open_repo()?.root) })
}

/// A hook of spruce's in an agent's config, as it is there.
pub struct Own {
    pub event: String,
    pub matcher: Option<String>,
    pub command: String,
    pub timeout: Option<u64>,
}

impl Adapter {
    pub fn config_path(&self, global: bool) -> Result<PathBuf> {
        self.config_path_in(project_of(global)?.as_deref())
    }

    /// The file with the hooks: of the project with this root, or the user's.
    pub fn config_path_in(&self, project: Option<&Path>) -> Result<PathBuf> {
        Ok((self.config_dir)(project)?.join(self.file))
    }

    /// Spruce's hooks for this agent in `settings`, in the order of the file.
    pub fn own_hooks(&self, settings: &Value) -> Vec<Own> {
        let mut found = vec![];
        for (event, entries) in self.tables(settings).into_iter().flatten() {
            for e in entries.as_array().into_iter().flatten().filter(|e| self.is_ours(e)) {
                let hooks = e["hooks"].as_array().map_or_else(|| vec![e], |hs| hs.iter().collect());
                for h in hooks.into_iter().filter(|h| self.is_ours(h)) {
                    found.push(Own {
                        event: event.clone(),
                        matcher: e["matcher"].as_str().map(String::from),
                        command: h["command"].as_str().unwrap_or_default().to_string(),
                        timeout: h["timeout"].as_u64(),
                    });
                }
            }
        }
        found
    }

    fn is_ours(&self, entry: &Value) -> bool {
        let needle = format!("agent hook {}", self.name);
        let ours = |h: &Value| h["command"].as_str().is_some_and(|c| c.contains(&needle));
        ours(entry) || entry["hooks"].as_array().is_some_and(|hs| hs.iter().any(ours))
    }

    /// The tables `{event: [entry, …]}` of a config.
    fn tables<'a>(&self, settings: &'a Value) -> Vec<&'a Map<String, Value>> {
        match self.layout {
            Layout::Named(_) => settings.as_object().into_iter().flatten().filter_map(|(_, v)| v.as_object()).collect(),
            _ => settings["hooks"].as_object().into_iter().collect(),
        }
    }

    fn has_hook(&self, settings: &Value, event: &str) -> bool {
        let entries = |t: &&Map<String, Value>| t.get(event).and_then(Value::as_array).cloned().unwrap_or_default();
        self.tables(settings).iter().flat_map(entries).any(|e| self.is_ours(&e))
    }

    pub fn has_our_hooks(&self, settings: &Value) -> bool {
        self.tables(settings)
            .iter()
            .flat_map(|t| t.values())
            .filter_map(Value::as_array)
            .flatten()
            .any(|e| self.is_ours(e))
    }

    /// Whether spruce hooks for this agent are installed at the given level.
    pub fn installed(&self, global: bool) -> bool {
        project_of(global).is_ok_and(|p| self.installed_in(p.as_deref()))
    }

    /// The same for the project with this root, or the user.
    fn installed_in(&self, project: Option<&Path>) -> bool {
        let Ok(path) = self.config_path_in(project) else { return false };
        match self.layout {
            Layout::Extension(_) => std::fs::read_to_string(path).is_ok_and(|t| t.starts_with(pi::MARK)),
            _ => load_settings(&path).is_ok_and(|v| self.has_our_hooks(&v)),
        }
    }

    fn entry(&self, cmd: &str, matcher: Option<&str>, timeout: u64) -> Value {
        let mut h = json!({ "type": "command", "command": cmd, "timeout": timeout });
        for (k, v) in self.extra {
            h[*k] = json!(v);
        }
        let mut e = match self.layout {
            Layout::Nested => json!({ "hooks": [h] }),
            Layout::Named(_) if matcher.is_some() => json!({ "hooks": [h] }),
            _ => h,
        };
        if let Some(m) = matcher {
            e["matcher"] = json!(m);
        }
        e
    }

    fn skill_dir(&self, global: bool) -> Result<PathBuf> {
        self.skill_dir_in(project_of(global)?.as_deref())
    }

    /// Where the agent reads skills: `.agents/skills` in the project; `~/.agents/skills`, but Antigravity
    /// `~/.gemini/config/skills`; Claude Code next to its settings.
    pub fn skill_dir_in(&self, project: Option<&Path>) -> Result<PathBuf> {
        let base = match self.layout {
            Layout::Named(_) if project.is_none() => (self.config_dir)(None)?,
            _ if self.name == crate::agent::CLAUDE.name => (self.config_dir)(project)?,
            _ => dot_dir(project, ".agents")?,
        };
        Ok(base.join("skills/spruce"))
    }

    /// Another adapter that is installed there and reads the same instructions: they stay when this one is uninstalled.
    pub fn shares_skill_with(&self, project: Option<&Path>) -> Option<&'static Adapter> {
        let dir = self.skill_dir_in(project).ok()?;
        let shares = |o: &&Adapter| o.name != self.name && o.skill_dir_in(project).is_ok_and(|d| d == dir);
        ADAPTERS.iter().copied().filter(shares).find(|o| o.installed_in(project))
    }

    /// Add what is missing of the hooks to `settings`; the events they were added for.
    pub fn add_hooks(&self, settings: &mut Value, cmd: &str) -> Result<Vec<&'static str>> {
        let missing: Vec<_> = self.events.iter().filter(|(ev, ..)| !self.has_hook(settings, ev)).collect();
        let obj = settings.as_object_mut().expect("object");
        if self.layout == Layout::Flat && !obj.contains_key("version") {
            obj.insert("version".into(), json!(1));
        }
        if missing.is_empty() {
            return Ok(vec![]);
        }
        let key = match self.layout {
            Layout::Named(name) => name,
            _ => "hooks",
        };
        let table = obj.entry(key).or_insert_with(|| json!({}));
        let table = table
            .as_object_mut()
            .ok_or_else(|| Error::new(USAGE, "bad_settings", format!("\"{key}\" is not an object")))?;
        let mut added = vec![];
        for (ev, matcher, timeout) in missing {
            if let Some(arr) = table.entry(*ev).or_insert_with(|| json!([])).as_array_mut() {
                arr.push(self.entry(cmd, *matcher, *timeout));
                added.push(*ev);
            }
        }
        Ok(added)
    }

    /// Take spruce's hooks out of `settings`, and what is empty without them; how many there were.
    fn remove_hooks(&self, settings: &mut Value) -> usize {
        let mut removed = 0;
        let mut clean = |table: &mut Map<String, Value>| {
            let before = removed;
            for arr in table.values_mut().filter_map(Value::as_array_mut) {
                arr.retain_mut(|e| {
                    if !self.is_ours(e) {
                        return true;
                    }
                    let Some(hs) = e.get_mut("hooks").and_then(Value::as_array_mut) else {
                        removed += 1;
                        return false;
                    };
                    let n = hs.len();
                    hs.retain(|h| !self.is_ours(h));
                    removed += n - hs.len();
                    !hs.is_empty()
                });
            }
            if removed > before {
                table.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
            }
            removed > before && table.is_empty()
        };
        let Some(obj) = settings.as_object_mut() else { return 0 };
        match self.layout {
            Layout::Named(_) => obj.retain(|_, v| !v.as_object_mut().is_some_and(&mut clean)),
            _ => {
                if obj.get_mut("hooks").and_then(Value::as_object_mut).is_some_and(&mut clean) {
                    obj.remove("hooks");
                }
            }
        }
        removed
    }
}

/// `<name>.spruce-backup-<time>` next to a file that is about to change.
pub fn back_up(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S");
    let named = |n: u32| match n {
        0 => format!("{name}.spruce-backup-{stamp}"),
        n => format!("{name}.spruce-backup-{stamp}-{n}"),
    };
    // a backup of the same second is not written over
    let free = (0..1000).map(|n| path.with_file_name(named(n))).find(|b| std::fs::symlink_metadata(b).is_err());
    let b = free.ok_or_else(|| Error::new(USAGE, "backup", format!("too many backups of {}", path.display())))?;
    std::fs::copy(path, &b)?;
    Ok(b)
}

/// Replace a file whole or not at all; one that was there keeps its permissions.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.spruce-tmp-{}", std::process::id()));
    let done = (|| {
        std::fs::write(&tmp, bytes)?;
        if let Ok(m) = std::fs::metadata(path) {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(done?)
}

/// The extension's file: the text there is, if it is one of spruce's.
fn own_extension(path: &Path) -> Result<Option<String>> {
    if !path.exists() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path)?;
    if !text.starts_with(pi::MARK) {
        let why = format!("{} was not written by spruce: move it away first", path.display());
        return Err(Error::new(USAGE, "not_ours", why));
    }
    Ok(Some(text))
}

/// Write the extension unless it is there as it should be: whether it was written, and the backup of the one before.
fn write_extension(path: &Path, source: &str, program: &str) -> Result<(bool, Option<PathBuf>)> {
    // (a JSON string is a TypeScript one)
    let text = source.replace("\"__SPRUCE__\"", &serde_json::to_string(program)?);
    let before = own_extension(path)?;
    if before.as_deref() == Some(&text) {
        return Ok((false, None));
    }
    let backup = before.map(|_| back_up(path)).transpose()?;
    std::fs::create_dir_all(path.parent().expect("parent"))?;
    // whole or not at all: Pi may be starting
    spruce_vcs_core::journal::write_atomic(path, text.as_bytes())?;
    Ok((true, backup))
}

pub fn install(a: &Adapter, global: bool, absolute: bool) -> Result<Out> {
    let path = a.config_path(global)?;
    let exe = (absolute || global).then(std::env::current_exe).transpose()?;
    let (added, backup) = if let Layout::Extension(source) = a.layout {
        let program = exe.map_or("spruce".into(), |e| e.display().to_string());
        let (written, backup) = write_extension(&path, source, &program)?;
        (if written { a.events.iter().map(|(ev, ..)| *ev).collect() } else { vec![] }, backup)
    } else {
        let cmd = match exe {
            Some(e) => format!("'{}' agent hook {}", e.display(), a.name),
            None => format!("spruce agent hook {}", a.name),
        };
        let mut settings = load_settings(&path)?;
        let added = a.add_hooks(&mut settings, &cmd)?;
        let backup = if added.is_empty() { None } else { save_settings(&path, &settings)? };
        (added, backup)
    };
    let skill = a.skill_dir(global)?.join("SKILL.md");
    let skill_written = std::fs::read_to_string(&skill).ok().as_deref() != Some(SKILL);
    if skill_written {
        std::fs::create_dir_all(skill.parent().expect("parent"))?;
        std::fs::write(&skill, SKILL)?;
    }
    // Hooks at both levels run twice for every step.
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
    human.push('\n');
    human.push_str(LANDING_NOTE);
    if global {
        human.push_str("\nhooks act only in repositories set up with spruce");
    }
    if let Some(d) = &duplicate {
        let twice = if a.identities {
            "every hook runs twice (steps are still recorded once)"
        } else {
            "steps will be recorded twice"
        };
        human.push_str(&format!("\nwarning: spruce hooks are also in {}; {twice}", d.display()));
    }
    let out = Out::new(
        human,
        json!({ "agent": a.name, "settings": path, "added": added, "backup": backup, "skill": skill,
                "skill_written": skill_written, "duplicate": duplicate, "activation": a.note }),
    );
    Ok(if global { out } else { out.next("spruce commit") })
}

pub fn uninstall(a: &Adapter, global: bool) -> Result<Out> {
    let path = a.config_path(global)?;
    let (removed, backup) = if let Layout::Extension(source) = a.layout {
        match own_extension(&path) {
            Ok(Some(text)) => {
                // everything but the line with the program is as spruce wrote it: nothing of the user's is lost
                let rest = |t: &str| -> Vec<String> {
                    t.lines().filter(|l| !l.starts_with("const SPRUCE = ")).map(String::from).collect()
                };
                let backup = if rest(&text) == rest(source) { None } else { Some(back_up(&path)?) };
                std::fs::remove_file(&path)?;
                (a.events.len(), backup)
            }
            _ => (0, None),
        }
    } else {
        let mut settings = load_settings(&path)?;
        let removed = a.remove_hooks(&mut settings);
        (removed, if removed > 0 { save_settings(&path, &settings)? } else { None })
    };
    // the skill is shared by the adapters that read it there: keep it while another one is installed
    let dir = a.skill_dir(global)?;
    let shared = a.shares_skill_with(project_of(global)?.as_deref()).is_some();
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

/// A text that names something; an empty one does not.
pub fn opt_id(v: &Value, k: &str) -> Option<String> {
    v[k].as_str().filter(|p| !p.is_empty()).map(String::from)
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
        // Antigravity
        "CommandLine",
        "Path",
        "Query",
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

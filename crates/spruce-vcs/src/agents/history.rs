//! The agents' own session histories in agent-independent form: what `spruce agent flush`, the hooks and
//! `spruce journal resync` complete the journal from (`crate::native`). Each adapter reads its own format; Claude
//! Code's transcript has an importer of its own (`agent::read_transcript`).

use super::{antigravity, codex, pi};
use serde_json::Value;
use spruce_vcs_core::usage::Tokens;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Claude,
    /// `$CODEX_HOME/sessions/…/rollout-*.jsonl`
    Codex,
    /// `…/brain/<conversation>/.system_generated/logs/transcript_full.jsonl`
    Antigravity,
    /// `~/.pi/agent/sessions/…/*.jsonl`
    Pi,
}

impl Format {
    /// The format of a history, told by its first records (`None`: none that spruce reads).
    pub fn of(lines: &[&str]) -> Option<Format> {
        lines.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).take(50).find_map(|j| {
            let kind = j["type"].as_str().unwrap_or("");
            if codex::is_record(&j) {
                Some(Format::Codex)
            } else if kind == "session" && j["id"].is_string() && j["version"].is_u64() {
                Some(Format::Pi)
            } else if j["step_index"].is_u64() && !kind.is_empty() {
                Some(Format::Antigravity)
            } else if j["sessionId"].is_string()
                || j["leafUuid"].is_string()
                || matches!(kind, "user" | "assistant") && j["message"].is_object()
            {
                Some(Format::Claude)
            } else {
                None
            }
        })
    }

    /// The `agent` field of the journal events of its sessions.
    pub fn agent(self) -> &'static str {
        match self {
            Format::Claude => "claude-code",
            Format::Codex => codex::ADAPTER.agent,
            Format::Antigravity => antigravity::ADAPTER.agent,
            Format::Pi => pi::ADAPTER.agent,
        }
    }

    /// Read a history (`None`: Claude Code's, which is not read here).
    pub fn read(self, path: &Path, lines: &[&str]) -> Option<History> {
        match self {
            Format::Claude => None,
            Format::Codex => Some(codex::history(lines)),
            Format::Antigravity => Some(antigravity::history(path, lines)),
            Format::Pi => Some(pi::history(lines)),
        }
    }
}

/// The file to read for a history an agent names: Antigravity's `transcript.jsonl` has its texts cut short, the whole
/// one is next to it.
pub fn best_file(path: &Path) -> PathBuf {
    let full = path.with_file_name("transcript_full.jsonl");
    let short = path.file_name().is_some_and(|n| n == "transcript.jsonl") && path.to_string_lossy().contains("brain");
    if short && full.exists() { full } else { path.to_path_buf() }
}

/// One session as its agent recorded it, in the order of the file.
#[derive(Default, Debug)]
pub struct History {
    /// The session the file says it is of.
    pub session: Option<String>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub struct Item {
    /// The line it was read from (0-based).
    pub line: usize,
    /// Its place in the session where hooks tell theirs (Antigravity's step index), else the line.
    pub at: u64,
    /// What tells it from every other step of the session, also from one with the same text.
    pub id: String,
    pub turn: Option<String>,
    pub time: Option<String>,
    pub what: What,
}

#[derive(Debug, Clone)]
pub enum What {
    Prompt(String),
    Message {
        text: String,
        model: Option<String>,
    },
    Thinking {
        text: String,
        model: Option<String>,
    },
    /// A tool that ran.
    Tool {
        tool: String,
        input: Value,
        output: Value,
        /// The id of the call, as the hook of it has it.
        call: Option<String>,
        summary: String,
    },
    /// The end of a turn; `status` when it did not end by itself.
    Stop {
        status: Option<String>,
    },
    Usage(Usage),
}

impl What {
    /// The type of the journal event (`None`: it is counted, not recorded as a step).
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            What::Prompt(_) => Some("prompt"),
            What::Message { .. } => Some("message"),
            What::Thinking { .. } => Some("thinking"),
            What::Tool { .. } => Some("tool"),
            What::Stop { .. } => Some("stop"),
            What::Usage(_) => None,
        }
    }
}

/// What one model request used.
#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub model: String,
    pub fast: bool,
    pub tokens: Tokens,
    /// The tokens of this one request, for the price tier, where `tokens` is a difference of counters.
    pub request: Tokens,
    /// Counters the agent did not report (`input`, `output`, `cache_write`, `cache_read`): unknown, not zero.
    pub missing: Vec<String>,
}

/// The number at the first of `keys` there is, else its counter is missing.
pub fn counter(v: &Value, key: &str, name: &str, missing: &mut Vec<String>) -> u64 {
    v[key].as_u64().unwrap_or_else(|| {
        missing.push(name.to_string());
        0
    })
}

/// The label of requests whose model the history does not name.
pub const UNKNOWN_MODEL: &str = "unknown";

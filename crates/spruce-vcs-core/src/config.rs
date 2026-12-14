use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DEFAULT_CONFIG: &str = r#"# spruce configuration. Personal overrides go to .git/spruce/config.toml (not committed).

main = "remote"             # remote: main lives only on the remote, merges push it | local: main is a local branch

[checkpoint]
message = ""                # message of checkpoint commits; empty = no message, like Oak

[journal]
enabled = true              # record every agent step into refs/spruce/journal/<session>
push = "all"                # all | metadata (events without tool output, thinking, transcript, snapshots) | none
fetch = "all"               # all | none: fetch teammates' journals (whatever they push) on every fetch and clone
snapshots = true            # snapshot the working tree after each step (enables `spruce restore --step N`)
# folders never snapshotted unless committed (on top of .gitignore); the default list:
# snapshot_ignore = ["__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".venv", "node_modules",
#                    "dist", ".next", "target", "vendor"]
record_messages = true      # agent text replies
record_thinking = false     # agent reasoning blocks
record_tool_output = true   # tool results (truncated to max_output_bytes)
max_output_bytes = 16384
redact = true               # mask things that look like secrets
redact_patterns = []        # extra regexes to mask; a (?P<secret>...) group masks only that part
attach_transcript = true    # store the full session transcript at session end
auto_start = true           # start a branch when an agent gets a prompt outside of a branch
checkpoint_on_stop = true   # checkpoint and push at the end of every agent turn
warn_conflicts = true       # tell an agent right after an edit that would conflict with another open task

[worktree]
dir = "../{repo}-{branch}"   # where `spruce start --worktree` / `spruce agent run` put worktrees (relative to the main one)
rules = []                  # how to prepare a new worktree: uv, pip, node, bundler, go, cargo; [] = detect from files
prepare = ""                # a command run in every new worktree after the rules (for anything else)
copy = []                   # more ignored folders to clone copy-on-write from the main worktree into new ones
fsmonitor = true            # enable git's file-system monitor and untracked cache (fast status and snapshots)
auto_pull = true            # after `spruce merge` and at the end of every agent turn, merge a new main into task worktrees when clean

[merge]
structural = "builtin"      # source files both sides changed: builtin (merge by declarations, see `spruce merge-driver code`) | mergiraf (if installed) | off

[locks]
required = []               # paths that need `spruce lock` before a branch may change them, e.g. ["*.png", "assets/**"]

# [pricing."<model>"]         # `spruce usage`: USD per million tokens, over the built-in table
# input = 4.0
# output = 20.0
"#;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Config {
    /// `"remote"` (default): main lives on the remote; `"local"`: main is a local branch (no remote needed).
    pub main: String,
    pub checkpoint: Checkpoint,
    pub journal: Journal,
    pub worktree: Worktree,
    pub locks: Locks,
    pub merge: Merge,
    /// `[pricing."<model>"]`: USD per million tokens, over the caller's built-in table (see usage.rs)
    pub pricing: std::collections::BTreeMap<String, crate::usage::PriceOverride>,
    /// The whole merged config, for sections that programs using spruce-vcs-core define themselves.
    #[serde(skip)]
    pub raw: toml::Table,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Merge {
    /// `builtin` | `mergiraf` | `off`: how `spruce merge-driver code` merges source files a line merge cannot.
    pub structural: String,
}

impl Default for Merge {
    fn default() -> Self {
        Merge { structural: "builtin".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Locks {
    /// Globs of paths a branch must hold a lock on (`spruce lock`) to change.
    pub required: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Worktree {
    pub dir: String,
    /// Preparation rules (`prepare::Rule` names); empty: detect from the files.
    pub rules: Vec<String>,
    /// A command run in every new worktree after the rules.
    pub prepare: String,
    /// Extra ignored folders cloned from the main worktree (the rules clone `target` and `node_modules`).
    pub copy: Vec<String>,
    pub fsmonitor: bool,
    pub auto_pull: bool,
}

impl Default for Worktree {
    fn default() -> Self {
        Worktree {
            dir: "../{repo}-{branch}".into(),
            rules: vec![],
            prepare: String::new(),
            copy: vec![],
            fsmonitor: true,
            auto_pull: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Checkpoint {
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Journal {
    pub enabled: bool,
    pub push: String,
    pub fetch: String,
    pub snapshots: bool,
    /// Folders (any depth) left out of snapshots unless the branch tracks files in them.
    pub snapshot_ignore: Vec<String>,
    pub record_messages: bool,
    pub record_thinking: bool,
    pub record_tool_output: bool,
    pub max_output_bytes: usize,
    pub redact: bool,
    pub redact_patterns: Vec<String>,
    pub attach_transcript: bool,
    pub auto_start: bool,
    pub checkpoint_on_stop: bool,
    /// Right after an agent changes a file, tell it when another open task's version would conflict with it.
    pub warn_conflicts: bool,
}

impl Default for Journal {
    fn default() -> Self {
        Journal {
            enabled: true,
            push: "all".into(),
            fetch: "all".into(),
            snapshots: true,
            snapshot_ignore: crate::prepare::SNAPSHOT_IGNORE.iter().map(|s| s.to_string()).collect(),
            record_messages: true,
            record_thinking: false,
            record_tool_output: true,
            max_output_bytes: 16384,
            redact: true,
            redact_patterns: vec![],
            attach_transcript: true,
            auto_start: true,
            checkpoint_on_stop: true,
            warn_conflicts: true,
        }
    }
}

impl Config {
    /// Repo config (`.spruce/config.toml` in the worktree) overlaid with personal config
    /// (`<common git dir>/spruce/config.toml`).
    pub fn load(root: &Path, common_dir: &Path) -> Result<Config> {
        let mut merged = toml::Value::Table(Default::default());
        for p in [root.join(".spruce/config.toml"), common_dir.join("spruce/config.toml")] {
            if p.exists() {
                let v: toml::Value = toml::from_str(&std::fs::read_to_string(&p)?)?;
                merge(&mut merged, v);
            }
        }
        let mut c: Config = merged.clone().try_into()?;
        if let toml::Value::Table(t) = merged {
            c.raw = t;
        }
        Ok(c)
    }

    /// A section of the merged config parsed as `T` (defaults for a missing section).
    pub fn section<T: serde::de::DeserializeOwned + Default>(&self, name: &str) -> Result<T> {
        match self.raw.get(name) {
            Some(v) => Ok(v.clone().try_into()?),
            None => Ok(T::default()),
        }
    }
}

fn merge(a: &mut toml::Value, b: toml::Value) {
    match b {
        toml::Value::Table(bt) if a.is_table() => {
            let at = a.as_table_mut().expect("table");
            for (k, v) in bt {
                if let Some(x) = at.get_mut(&k) {
                    merge(x, v)
                } else {
                    at.insert(k, v);
                }
            }
        }
        other => *a = other,
    }
}

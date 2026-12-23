use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The repository's config file, from its root.
pub const PATH: &str = ".spruce/config.toml";

pub const DEFAULT_CONFIG: &str = r#"# spruce configuration. Personal overrides go to .git/spruce/config.toml (not committed).

main = "remote"             # remote: main lives only on the remote, merges push it | local: main is a local branch
records = "remote"          # tasks, reviews, marks and locks: remote: shared through the remote | local: only in this clone
# safe = true               # refuse secrets, unknown binaries and oversized files before anything is written, pushed or
                            # merged; also --safe. Rules: [safe_rules], [[safe_exceptions]] (README, "Safe mode")

[checkpoint]
message = ""                # message of checkpoint commits; empty = no message, like Oak

[journal]
enabled = true              # record every agent step (where: see `mode`)
mode = "normal"             # where journals are kept:
                            #   normal: in this repository's git objects (refs/spruce/journal/<session>), `push` and
                            #           `fetch` exchange them with the project's remote
                            #   local:  ordinary files in .git/spruce/journal-local/, never sent anywhere
                            #   remote: a git database of its own in .git/spruce/journal-remotes/, `push` and `fetch`
                            #           exchange it with the private repository `remote` names, never with the project's
# remote = "git@github.com:<you>/<private-journal>.git"
#                           # only read from the personal .git/spruce/config.toml: an absolute path, SSH or HTTPS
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
fsmonitor = "auto"          # git's file-system monitor and untracked cache (fast status and snapshots): auto (repositories with 20000+ files) | true | false
auto_pull = true            # after `spruce merge` and at the end of every agent turn, merge a new main into task worktrees when clean
prune_after = "24h"         # remove a worktree spruce made this long after its task was merged or closed (clean, nothing unpushed, untouched since); "0" = never

[git]
timeout_secs = 20           # a git command that may wait on the fsmonitor daemon (status, add, commit, ...) and runs longer is taken for a stuck daemon: stopped, the daemon too, run again without fsmonitor; 0 = never
fetch_fresh_secs = 5        # commands that only show things (status, log, branch list, ...) do not fetch again this soon after a fetch; 0 = always fetch

[merge]
structural = "builtin"      # source files both sides changed: builtin (merge by declarations, see `spruce merge-driver code`) | mergiraf (if installed) | off
required_approvals = 0      # reviewers who must approve the very commit that lands (`spruce review --approve`, or on its PR);
                            # a personal config can only raise it
agent = true                # agents registered in .spruce/people.toml (role = "agent", on_behalf_of a person there) may land
                            # verified work with `spruce merge --agent`; false: only people land. Only main's own file
                            # allows it, a personal config can only say false

[paths]
rules = []                  # "<class> <pattern>", first match wins, before the built-in rules (`spruce explain PATH`):
                            # cache (cloned into new worktrees) | local (copied, never snapshotted) | hidden | source;
                            # a pattern is a .gitignore glob or `secret` (.env*, *.pem, id_rsa, .npmrc, .aws/, ...)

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
    /// Safe mode (see `safe.rs`): on when the caller, the repository's or the personal config turns it on.
    pub safe: bool,
    pub checkpoint: Checkpoint,
    pub journal: Journal,
    pub worktree: Worktree,
    pub locks: Locks,
    pub merge: Merge,
    pub git: GitSection,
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
    /// Reviewers who must approve the commit a landing takes (see `policy.rs`); the higher of the two config files.
    pub required_approvals: u64,
}

impl Default for Merge {
    fn default() -> Self {
        Merge { structural: "builtin".into(), required_approvals: 0 }
    }
}

/// `[git]`: how spruce runs git.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct GitSection {
    /// Seconds a git command that may wait on the fsmonitor daemon may run before the daemon is taken for stuck
    /// (see `Git::output`); 0: no deadline.
    pub timeout_secs: u64,
    /// Seconds after a good fetch in which commands that only read do not fetch again; 0: they always fetch.
    pub fetch_fresh_secs: u64,
}

impl Default for GitSection {
    fn default() -> Self {
        GitSection { timeout_secs: crate::git::DEFAULT_TIMEOUT.as_secs(), fetch_fresh_secs: 5 }
    }
}

impl GitSection {
    pub fn timeout(&self) -> Option<std::time::Duration> {
        (self.timeout_secs > 0).then(|| std::time::Duration::from_secs(self.timeout_secs))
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
    /// Extra ignored folders cloned from the main worktree (the rules clone `target` and `node_modules`). Old: it is
    /// read as `cache /<name>` path rules (see `paths.rs`).
    pub copy: Vec<String>,
    /// `auto` (on for repositories with `fsmonitor::AUTO_FILES` tracked files or more), `true`, `false`.
    pub fsmonitor: crate::fsmonitor::Mode,
    pub auto_pull: bool,
}

impl Default for Worktree {
    fn default() -> Self {
        Worktree {
            dir: "../{repo}-{branch}".into(),
            rules: vec![],
            prepare: String::new(),
            copy: vec![],
            fsmonitor: crate::fsmonitor::Mode::Auto,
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
    /// Where journals are kept: `normal` (the project's git objects), `local` (ordinary files) or `remote` (a git
    /// database of its own, exchanged with [`Journal::remote`]). See [`crate::journal_store`]; an unknown value is
    /// refused when something is recorded or exchanged.
    pub mode: String,
    /// `mode = "remote"`: the journal repository (an absolute path, SSH or HTTPS). Taken from the personal config
    /// only: a value in `.spruce/config.toml` is ignored (see [`Journal::remote_ignored`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// `.spruce/config.toml` names a `journal.remote`, which is not used.
    #[serde(skip)]
    pub remote_ignored: bool,
    pub push: String,
    pub fetch: String,
    pub snapshots: bool,
    /// Folders (any depth) left out of snapshots unless the branch tracks files in them. Old: when the config sets
    /// it, it is also read as `hidden <name>/` path rules (see `paths.rs`).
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
            mode: "normal".into(),
            remote: None,
            remote_ignored: false,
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
    /// (`<common git dir>/spruce/config.toml`). `journal.remote` counts only in the personal one: whoever can change
    /// the project's files must not choose where a person's journals go.
    pub fn load(root: &Path, common_dir: &Path) -> Result<Config> {
        Config::load_with(root, common_dir, false)
    }

    /// [`Config::load`] with safe mode turned on by the caller (`safe`): on when the caller or either file says so,
    /// whatever the other says. The lists of `[safe_rules]` and `[[safe_exceptions]]` of both files are joined; every
    /// other key follows the usual overlay. A policy that cannot be read is an error, never "off".
    pub fn load_with(root: &Path, common_dir: &Path, safe: bool) -> Result<Config> {
        let mut merged = toml::Value::Table(Default::default());
        let (mut safe, mut remote_ignored) = (safe, false);
        let mut joined: Vec<(&str, Option<&str>, Vec<toml::Value>)> = vec![
            ("safe_exceptions", None, vec![]),
            ("safe_rules", Some("paths"), vec![]),
            ("safe_rules", Some("contents"), vec![]),
            ("safe_rules", Some("blocked_formats"), vec![]),
        ];
        let mut approvals: Option<u64> = None;
        let names = [PATH, "the personal spruce/config.toml in the git directory"];
        let files = [(root.join(PATH), false), (common_dir.join("spruce/config.toml"), true)];
        for ((p, personal), name) in files.iter().zip(names) {
            use std::io::ErrorKind::{NotADirectory, NotFound};
            let text = match std::fs::read_to_string(p) {
                Ok(t) => t,
                Err(e) if matches!(e.kind(), NotFound | NotADirectory) => continue,
                Err(e) => {
                    return Err(crate::error::Error::new(
                        crate::error::GENERAL,
                        "config",
                        format!("cannot read {name}: {}", e.kind()),
                    )
                    .data(serde_json::json!({ "safe_policy": "unreadable" })));
                }
            };
            let mut v: toml::Value = match toml::from_str(&text) {
                Ok(v) => v,
                Err(e) if safe || text.contains("safe") => return Err(unreadable(name, &text, &e)),
                Err(e) => return Err(e.into()),
            };
            match v.get("safe") {
                None => {}
                Some(toml::Value::Boolean(on)) => safe |= on,
                Some(_) => {
                    return Err(crate::error::Error::new(
                        crate::error::USAGE,
                        "bad_safe_policy",
                        format!("safe mode policy: safe in {name} is neither true nor false"),
                    ));
                }
            }
            // each file by itself: merged, a good value of the other one would cover a mistake
            if v.get("safe_rules").is_some() || v.get("safe_exceptions").is_some() {
                let raw = v.as_table().cloned().unwrap_or_default();
                crate::safe::Policy::from_config(&Config { raw, ..Config::default() })?;
            }
            approvals = approvals.max(required_approvals(&v, name)?);
            agent_landing(&v, name)?;
            for (section, key, list) in &mut joined {
                let part = v.get(*section).and_then(|s| key.map_or(Some(s), |k| s.get(k)));
                list.extend(part.and_then(|l| l.as_array()).into_iter().flatten().cloned());
            }
            if !personal && let Some(j) = v.get_mut("journal").and_then(|j| j.as_table_mut()) {
                remote_ignored = j.remove("remote").is_some();
            }
            merge(&mut merged, v);
        }
        for (section, key, list) in joined.into_iter().filter(|(_, _, l)| !l.is_empty()) {
            // a value of another type stays as it is: the policy refuses it
            let at = match (merged.get_mut(section), key) {
                (Some(s), Some(k)) => s.get_mut(k),
                (s, _) => s,
            };
            if let Some(toml::Value::Array(a)) = at {
                *a = list;
            }
        }
        if let (Some(n), Some(toml::Value::Table(m))) = (approvals, merged.get_mut("merge")) {
            m.insert("required_approvals".into(), toml::Value::Integer(n as i64));
        }
        if let toml::Value::Table(t) = &mut merged
            && (safe || t.contains_key("safe"))
        {
            t.insert("safe".into(), toml::Value::Boolean(safe));
        }
        let mut c: Config = merged.clone().try_into().map_err(|e: toml::de::Error| {
            if safe {
                // serde quotes the value it did not expect
                crate::error::Error::new(
                    crate::error::GENERAL,
                    "config",
                    "a value in the spruce config has a wrong type",
                )
            } else {
                e.into()
            }
        })?;
        c.journal.remote_ignored = remote_ignored;
        if let toml::Value::Table(t) = merged {
            c.raw = t;
        }
        // a malformed policy stops everything, also while safe mode is off: turning it on must not be a surprise
        if c.safe || c.raw.contains_key("safe_rules") || c.raw.contains_key("safe_exceptions") {
            crate::safe::Policy::from_config(&c)?;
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

/// `merge.required_approvals` of one config file (`name`): a whole number, 0 or more.
pub(crate) fn required_approvals(config: &toml::Value, name: &str) -> Result<Option<u64>> {
    let Some(v) = config.get("merge").and_then(|m| m.get("required_approvals")) else { return Ok(None) };
    match v.as_integer().and_then(|n| u64::try_from(n).ok()) {
        Some(n) => Ok(Some(n)),
        None => Err(crate::error::Error::new(
            crate::error::USAGE,
            "bad_merge_policy",
            format!("merge.required_approvals in {name} must be a whole number, 0 or more"),
        )),
    }
}

/// `merge.agent` of one config file (`name`): whether agents may land. Only the file on main allows it, so it is no field
/// of [`Merge`], which has the files of this clone (see [`crate::agent_landing`]).
pub(crate) fn agent_landing(config: &toml::Value, name: &str) -> Result<Option<bool>> {
    match config.get("merge").and_then(|m| m.get("agent")) {
        None => Ok(None),
        Some(toml::Value::Boolean(on)) => Ok(Some(*on)),
        Some(_) => Err(crate::error::Error::new(
            crate::error::USAGE,
            "bad_merge_policy",
            format!("merge.agent in {name} is neither true nor false"),
        )),
    }
}

/// A config that is no TOML, said without the line toml quotes.
fn unreadable(name: &str, text: &str, e: &toml::de::Error) -> crate::error::Error {
    let line = e.span().and_then(|s| text.get(..s.start)).map(|t| t.matches('\n').count() + 1);
    let at = line.map(|l| format!(" (line {l})")).unwrap_or_default();
    crate::error::Error::new(crate::error::GENERAL, "config", format!("{name} is not valid TOML{at}"))
        .data(serde_json::json!({ "safe_policy": "unreadable" }))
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

/// Where git may keep the files outside the repository it reads config and attributes from, found without asking
/// git (no process): `Repo::open` watches the config files to know when its kept copy of the config is stale, the
/// snapshot reads the attribute files. The system files are where git builds put them: `/etc`, the git install's
/// own `etc` and `share/git-core`, Homebrew's `etc`; every candidate is listed, existing or not (a file that
/// appears is then noticed).
#[derive(Debug, Default)]
pub(crate) struct GitPaths {
    /// The system config files (none with `GIT_CONFIG_NOSYSTEM`; only `GIT_CONFIG_SYSTEM` when set).
    pub config_system: Vec<std::path::PathBuf>,
    /// The global config files (the XDG one, then `~/.gitconfig`; or `GIT_CONFIG_GLOBAL`).
    pub config_global: Vec<std::path::PathBuf>,
    /// The system attributes files (none with `GIT_ATTR_NOSYSTEM`).
    pub attr_system: Vec<std::path::PathBuf>,
}

/// [`GitPaths`] for the environment of `git`.
pub(crate) fn git_paths(git: &crate::git::Git) -> GitPaths {
    use std::path::{Path, PathBuf};
    static PREFIXES: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    let prefixes = PREFIXES.get_or_init(|| {
        let mut p = vec![PathBuf::from("/"), PathBuf::from("/opt/homebrew"), PathBuf::from("/usr/local")];
        // the git that runs: `<prefix>/libexec/git-core/git` or `<prefix>/lib/git-core/git`
        let exec = Path::new(crate::git::program());
        let exec = exec.canonicalize().unwrap_or_else(|_| exec.to_path_buf());
        if let Some(s) = exec.parent().map(|d| d.to_string_lossy().into_owned())
            && let Some(prefix) = s.strip_suffix("/libexec/git-core").or_else(|| s.strip_suffix("/lib/git-core"))
        {
            p.push(PathBuf::from(prefix));
        }
        p
    });
    let usual = |name: &str| -> Vec<PathBuf> {
        let mut c = vec![];
        for p in prefixes {
            c.push(p.join("etc").join(name));
            c.push(p.join("share/git-core").join(name));
        }
        c.dedup();
        c
    };
    let set = |k: &str| {
        git.env_value(k).is_some_and(|v| !matches!(v.to_ascii_lowercase().as_str(), "" | "0" | "false" | "no" | "off"))
    };
    let mut paths = GitPaths::default();
    if !set("GIT_CONFIG_NOSYSTEM") {
        paths.config_system = match git.env_value("GIT_CONFIG_SYSTEM") {
            Some(f) => vec![PathBuf::from(f)],
            None => usual("gitconfig"),
        };
    }
    if !set("GIT_ATTR_NOSYSTEM") {
        paths.attr_system = usual("gitattributes");
    }
    match git.env_value("GIT_CONFIG_GLOBAL") {
        Some(g) => paths.config_global.push(PathBuf::from(g)),
        None => {
            let home = git.env_value("HOME").filter(|h| !h.is_empty());
            match git.env_value("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
                Some(x) => paths.config_global.push(Path::new(&x).join("git/config")),
                None => paths.config_global.extend(home.iter().map(|h| Path::new(h).join(".config/git/config"))),
            }
            paths.config_global.extend(home.iter().map(|h| Path::new(h).join(".gitconfig")));
        }
    }
    paths
}

/// What tells that a file changed: device, inode, size, modification and change times (ns). `None`: no file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime_ns: i128,
    ctime_ns: i128,
}

impl Stamp {
    /// The file's stamp now; a folder only by its device and inode (its times change with every file in it).
    pub(crate) fn of(p: &std::path::Path) -> Option<Stamp> {
        let m = std::fs::metadata(p).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if m.is_dir() {
                return Some(Stamp { dev: m.dev(), ino: m.ino(), size: 0, mtime_ns: 0, ctime_ns: 0 });
            }
            let ns = |s: i64, n: i64| s as i128 * 1_000_000_000 + n as i128;
            Some(Stamp {
                dev: m.dev(),
                ino: m.ino(),
                size: m.size(),
                mtime_ns: ns(m.mtime(), m.mtime_nsec()),
                ctime_ns: ns(m.ctime(), m.ctime_nsec()),
            })
        }
        #[cfg(not(unix))]
        {
            let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as i128;
            Some(Stamp { dev: 0, ino: 0, size: m.len(), mtime_ns: t, ctime_ns: t })
        }
    }

    /// Changed long enough before `read` (ns since the epoch) that a later write in the same clock tick, with the
    /// same size, cannot hide: 20 ms on a file system with fine times, 2 s where times are whole seconds.
    pub(crate) fn settled_before(&self, read: i128) -> bool {
        let fine = self.mtime_ns % 1_000_000_000 != 0;
        let margin: i128 = if fine { 20_000_000 } else { 2_000_000_000 };
        self.mtime_ns.max(self.ctime_ns) + margin < read
    }
}

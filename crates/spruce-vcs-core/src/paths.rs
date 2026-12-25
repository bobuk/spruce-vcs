//! Path classes (decision d-0015): one ordered list of rules gives every path of a worktree a class.
//!
//! | Class | A new worktree | Journal snapshots |
//! |---|---|---|
//! | `cache` | cloned copy-on-write from the main worktree (ignored build and dependency folders) | left out |
//! | `local` | copied from the main worktree (ignored files of this machine: `.env`, keys) | left out |
//! | `hidden` | not copied | left out |
//! | `source` | what git checks out | as usual |
//!
//! A rule is `"<class> <pattern>"`; the pattern is a `.gitignore` glob or the predicate `secret`. The list is, in
//! order: `[paths] rules` of the config, then the old keys (`worktree.copy` names as `cache /<name>`,
//! `journal.snapshot_ignore` names as `hidden <name>/`, or `cache` where a built-in rule says so), then the built-in
//! rules ([`BUILT_IN`]). The first rule that matches wins. As in `.gitignore`, a path is looked at from the top: the
//! first folder on the way whose rule is not `source` gives its class to everything below it; else the path's own
//! first matching rule; else `source`.
//!
//! A path git tracks is always source for copying (git has it); a rule that matches a tracked path is left out of
//! journal snapshots (as `journal.snapshot_ignore` names always were), and `spruce doctor` warns about a tracked
//! path whose class is `local`.

use crate::config::Config;
use crate::error::{Error, Result, USAGE};
use gix_glob::Pattern;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Cache,
    Local,
    Hidden,
    Source,
}

impl Class {
    pub fn parse(s: &str) -> Option<Class> {
        Some(match s {
            "cache" => Class::Cache,
            "local" => Class::Local,
            "hidden" => Class::Hidden,
            "source" => Class::Source,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Class::Cache => "cache",
            Class::Local => "local",
            Class::Hidden => "hidden",
            Class::Source => "source",
        }
    }

    /// Copied from the main worktree into a new one (when git does not track it).
    pub fn copied(self) -> bool {
        matches!(self, Class::Cache | Class::Local)
    }

    /// Kept in journal snapshots.
    pub fn snapshotted(self) -> bool {
        self == Class::Source
    }
}

/// Where a rule comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    BuiltIn,
    /// `[paths] rules` of a config file; `line` is found by [`PathRules::locate`] (1-based).
    Config {
        file: PathBuf,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    /// An old key turned into a rule: `worktree.copy` or `journal.snapshot_ignore`.
    OldKey {
        key: String,
    },
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Origin::BuiltIn => write!(f, "built-in"),
            Origin::Config { file, line: Some(l) } => write!(f, "{} line {l}", file.display()),
            Origin::Config { file, line: None } => write!(f, "{}", file.display()),
            Origin::OldKey { key } => write!(f, "old key {key}"),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PathRule {
    pub class: Class,
    pub pattern: String,
    pub origin: Origin,
    #[serde(skip)]
    matcher: Matcher,
}

#[derive(Clone, Debug)]
enum Matcher {
    Glob(Pattern),
    Secret,
}

/// The built-in rules, after the project's own and the old keys.
pub const BUILT_IN: &[&str] = &[
    "local secret",
    "hidden .venv/",
    "hidden .env/",
    "hidden __pycache__/",
    "hidden .pytest_cache/",
    "hidden .mypy_cache/",
    "hidden .ruff_cache/",
    "hidden .tox/",
    "hidden .DS_Store",
    "hidden Thumbs.db",
    "cache target/",
    "cache node_modules/",
    "cache .gradle/",
    "cache .next/",
    "cache dist/",
    "cache vendor/",
];

/// Files the predicate `secret` names (any depth): environment files, private keys and key stores, credentials of
/// package managers and tools.
const SECRET_FILES: &[&str] = &[
    ".env",
    ".env.*",
    "*.env",
    ".envrc",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.jks",
    "*.keystore",
    "id_rsa*",
    "id_dsa*",
    "id_ecdsa*",
    "id_ed25519*",
    ".npmrc",
    ".pypirc",
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".htpasswd",
    "credentials.json",
];

/// Folders the predicate `secret` names (any depth).
const SECRET_DIRS: &[&str] = &[".aws", ".ssh", ".gnupg"];

/// Names the predicate `secret` leaves out although a pattern above matches them: examples and templates meant to
/// be committed (`.env.example`), public keys.
const NOT_SECRET: &[&str] = &["*.example", "*.sample", "*.template", "*.dist", "*.pub"];

fn globs(list: &[&str]) -> Vec<Pattern> {
    list.iter().filter_map(|p| Pattern::from_bytes(p.as_bytes())).collect()
}

fn glob_matches(p: &Pattern, path: &[u8], is_dir: bool) -> bool {
    let base = path.iter().rposition(|&b| b == b'/').map(|i| i + 1);
    p.matches_repo_relative_path(
        path.into(),
        base,
        Some(is_dir),
        gix_glob::pattern::Case::Sensitive,
        gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
    )
}

/// The predicate `secret`: `path` (relative to the root) is a file or folder of secrets by its name.
pub fn is_secret(path: &[u8], is_dir: bool) -> bool {
    static LISTS: OnceLock<(Vec<Pattern>, Vec<Pattern>, Vec<Pattern>)> = OnceLock::new();
    let (files, dirs, not) = LISTS.get_or_init(|| (globs(SECRET_FILES), globs(SECRET_DIRS), globs(NOT_SECRET)));
    let named = if is_dir { dirs } else { files };
    named.iter().any(|p| glob_matches(p, path, is_dir)) && !not.iter().any(|p| glob_matches(p, path, is_dir))
}

/// The pattern that names the ordinary `*.env` file `path` (relative to the root) and nothing else: `/<path>`. The
/// only kind of secret name safe mode lets a rule of the project take back (see `safe.rs`). `None`: another kind of
/// secret name too (`.env`, `.env.*`, a key, below `.ssh`, ..., in any case), or a path that no pattern says literally.
pub(crate) fn exact_env_pattern(path: &str) -> Option<String> {
    let literal = !path.chars().any(|c| matches!(c, '*' | '?' | '[' | ']' | '\\' | '\u{fffd}') || c.is_control());
    if !literal || !path.ends_with(".env") || path.split('/').any(|c| matches!(c, "" | "." | "..")) {
        return None;
    }
    let lower = path.to_ascii_lowercase();
    let lower = lower.as_bytes();
    let below_secret = lower.iter().enumerate().any(|(i, c)| *c == b'/' && is_secret(&lower[..i], true));
    static OTHERS: OnceLock<Vec<Pattern>> = OnceLock::new();
    let others =
        OTHERS.get_or_init(|| globs(&SECRET_FILES.iter().copied().filter(|p| *p != "*.env").collect::<Vec<_>>()));
    let other = others.iter().any(|p| glob_matches(p, lower, false));
    (!below_secret && !other).then(|| format!("/{path}"))
}

impl PathRule {
    /// `"<class> <pattern>"`.
    pub fn parse(text: &str, origin: Origin) -> std::result::Result<PathRule, String> {
        let text = text.trim();
        let (class, pattern) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let class = Class::parse(class)
            .ok_or_else(|| format!("rule '{text}': the class is one of cache, local, hidden, source"))?;
        let pattern = pattern.trim();
        let matcher = match pattern {
            "" => return Err(format!("rule '{text}': no pattern after the class")),
            "secret" => Matcher::Secret,
            p if p.starts_with('!') => {
                return Err(format!("rule '{text}': no negation; put a rule with another class before it"));
            }
            p => Matcher::Glob(Pattern::from_bytes(p.as_bytes()).ok_or_else(|| format!("rule '{text}': no pattern"))?),
        };
        Ok(PathRule { class, pattern: pattern.to_string(), origin, matcher })
    }

    /// The rule as it is written.
    pub fn text(&self) -> String {
        format!("{} {}", self.class.name(), self.pattern)
    }

    /// This rule matches `path` itself (relative to the root, no `/` at either end), not looking at its folders.
    pub fn matches(&self, path: &[u8], is_dir: bool) -> bool {
        match &self.matcher {
            Matcher::Glob(p) => glob_matches(p, path, is_dir),
            Matcher::Secret => is_secret(path, is_dir),
        }
    }
}

/// `[paths]` of the config.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Section {
    rules: Vec<String>,
}

/// `[paths] rules` of one config file; none when they are not a list of texts, as for [`PathRules::lenient`].
pub(crate) fn own_rules(config: &toml::Value) -> Vec<String> {
    let section = config.get("paths").and_then(|v| v.clone().try_into::<Section>().ok());
    section.unwrap_or_default().rules
}

/// What decided a path's class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub class: Class,
    /// The index of the deciding rule in [`PathRules::rules`]; `None`: no rule matched (source).
    pub rule: Option<usize>,
    /// The path the rule matched: the path itself or one of its folders.
    pub at: String,
}

/// The ordered rules of a worktree.
#[derive(Clone, Debug, Default)]
pub struct PathRules {
    pub rules: Vec<PathRule>,
    /// Paths (files or folders, relative to the root) that are `source` whatever the rules say: for snapshots, the
    /// tracked ones the rules would leave out (see [`PathRules::tracked_exceptions`]).
    pub exempt: std::collections::HashSet<Vec<u8>>,
}

impl PathRules {
    /// The built-in rules alone.
    pub fn built_in() -> PathRules {
        static RULES: OnceLock<Vec<PathRule>> = OnceLock::new();
        let rules = RULES.get_or_init(|| {
            BUILT_IN.iter().map(|r| PathRule::parse(r, Origin::BuiltIn).expect("a built-in rule parses")).collect()
        });
        PathRules { rules: rules.clone(), exempt: Default::default() }
    }

    /// The rules `config` gives: `[paths] rules`, the old keys, the built-in rules. A rule that does not parse is an
    /// error (`bad_path_rule`).
    pub fn from_config(config: &Config) -> Result<PathRules> {
        let (rules, bad) = Self::read(config);
        match bad.first() {
            Some(e) => Err(Error::new(USAGE, "bad_path_rule", e.clone()).next("spruce explain PATH")),
            None => Ok(rules),
        }
    }

    /// Like [`PathRules::from_config`], leaving out the rules that do not parse: where a typo must not stop the work
    /// (new worktrees, snapshots).
    pub fn lenient(config: &Config) -> PathRules {
        Self::read(config).0
    }

    fn read(config: &Config) -> (PathRules, Vec<String>) {
        let (mut rules, mut bad) = (vec![], vec![]);
        let own: Section = config.section("paths").unwrap_or_else(|e| {
            bad.push(format!("[paths]: {e}"));
            Section::default()
        });
        for r in &own.rules {
            let origin = Origin::Config { file: PathBuf::from(".spruce/config.toml"), line: None };
            match PathRule::parse(r, origin) {
                Ok(rule) => rules.push(rule),
                Err(e) => bad.push(e),
            }
        }
        let built_in = Self::built_in();
        for name in &config.worktree.copy {
            let name = name.trim().trim_start_matches("./").trim_end_matches('/');
            if name.is_empty() {
                continue;
            }
            let origin = Origin::OldKey { key: "worktree.copy".into() };
            match PathRule::parse(&format!("cache /{name}"), origin) {
                Ok(rule) => rules.push(rule),
                Err(e) => bad.push(e),
            }
        }
        // only when the config sets it: its default list is in the built-in rules
        let set = config.raw.get("journal").and_then(|j| j.get("snapshot_ignore")).is_some();
        for name in config.journal.snapshot_ignore.iter().filter(|_| set) {
            let name = name.trim();
            if name.is_empty() || name.contains('/') {
                continue;
            }
            let class = match built_in.classify(name, true).class {
                Class::Cache => "cache",
                _ => "hidden",
            };
            let origin = Origin::OldKey { key: "journal.snapshot_ignore".into() };
            match PathRule::parse(&format!("{class} {name}/"), origin) {
                Ok(rule) => rules.push(rule),
                Err(e) => bad.push(e),
            }
        }
        rules.extend(built_in.rules);
        (PathRules { rules, exempt: Default::default() }, bad)
    }

    /// These rules with `own` in the place of those of `[paths] rules`.
    pub(crate) fn with_own(&self, own: &[String]) -> PathRules {
        let origin = || Origin::Config { file: PathBuf::from(crate::config::PATH), line: None };
        let own = own.iter().filter_map(|r| PathRule::parse(r, origin()).ok());
        let rest = self.rules.iter().filter(|r| !matches!(r.origin, Origin::Config { .. })).cloned();
        PathRules { rules: own.chain(rest).collect(), exempt: self.exempt.clone() }
    }

    /// The rule that decides the class of the file `path` is `source <pattern>` of `[paths] rules`, exactly.
    pub(crate) fn decided_by_source(&self, path: &str, pattern: &str) -> bool {
        self.classify(path, false).rule.map(|r| &self.rules[r]).is_some_and(|r| {
            r.class == Class::Source && r.pattern == pattern && matches!(r.origin, Origin::Config { .. })
        })
    }

    /// No folder on the way to `path` has a class other than `source`: a rule for the path itself can count.
    pub(crate) fn reaches(&self, path: &str) -> bool {
        path.rsplit_once('/').is_none_or(|(dir, _)| self.classify(dir, true).class == Class::Source)
    }

    /// Fill in the config lines the project's rules are on: the first line of `.spruce/config.toml` under `root`, or
    /// of the personal `<common dir>/spruce/config.toml` (merged over it), that holds the rule as a TOML string.
    pub fn locate(&mut self, root: &Path, common_dir: &Path) {
        let files = [(common_dir.join("spruce/config.toml"), true), (root.join(".spruce/config.toml"), false)];
        let texts: Vec<(PathBuf, bool, String)> = files
            .into_iter()
            .filter_map(|(f, personal)| std::fs::read_to_string(&f).ok().map(|t| (f, personal, t)))
            .collect();
        for rule in &mut self.rules {
            let Origin::Config { file, line } = &mut rule.origin else { continue };
            let raw = format!("{} {}", rule.class.name(), rule.pattern);
            for (f, personal, text) in &texts {
                let found = text.lines().position(|l| {
                    let l = l.split(" #").next().unwrap_or(l);
                    l.contains(&format!("\"{raw}\"")) || l.contains(&format!("'{raw}'"))
                });
                if let Some(n) = found {
                    *line = Some(n + 1);
                    if *personal {
                        *file = f.clone();
                    }
                    break;
                }
            }
        }
    }

    /// The index of the first rule that matches `path` itself.
    pub fn first(&self, path: &[u8], is_dir: bool) -> Option<usize> {
        self.rules.iter().position(|r| r.matches(path, is_dir))
    }

    /// `path` itself (not its folders) is left out: not exempt, and its first matching rule has a class other than
    /// `source`.
    pub fn leaves_out(&self, path: &[u8], is_dir: bool) -> bool {
        !self.exempt.contains(path) && self.first(path, is_dir).is_some_and(|i| self.rules[i].class != Class::Source)
    }

    /// The class of `path` (relative to the root; `/` at either end is ignored), folder by folder from the top.
    pub fn classify(&self, path: &str, is_dir: bool) -> Verdict {
        let p = path.trim_matches('/');
        let b = p.as_bytes();
        for (i, _) in b.iter().enumerate().filter(|(_, c)| **c == b'/') {
            if let Some(r) = self.first(&b[..i], true)
                && self.rules[r].class != Class::Source
                && !self.exempt.contains(&b[..i])
            {
                return Verdict { class: self.rules[r].class, rule: Some(r), at: p[..i].to_string() };
            }
        }
        match self.first(b, is_dir) {
            Some(_) if self.exempt.contains(b) => Verdict { class: Class::Source, rule: None, at: p.to_string() },
            Some(r) => Verdict { class: self.rules[r].class, rule: Some(r), at: p.to_string() },
            None => Verdict { class: Class::Source, rule: None, at: p.to_string() },
        }
    }

    /// The rules as written, one per line, then the exempt paths: what tells two lists apart.
    pub fn signature(&self) -> String {
        let mut exempt: Vec<String> = self.exempt.iter().map(|p| String::from_utf8_lossy(p).into_owned()).collect();
        exempt.sort();
        let rules = self.rules.iter().map(|r| r.text());
        rules.chain(exempt.into_iter().map(|p| format!("exempt {p}"))).collect::<Vec<_>>().join("\n")
    }

    /// The paths of `tracked` (relative to the root), or their folders, that these rules would leave out: what a
    /// journal snapshot keeps all the same (git has them). Each is where the rules decide, the highest folder first:
    /// a tracked `vendor/` folder of class `cache` is one path, not every file in it.
    pub fn tracked_exceptions(&self, tracked: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let mut found: Vec<Vec<u8>> = vec![];
        let mut seen: std::collections::HashSet<&[u8]> = std::collections::HashSet::new();
        for path in tracked {
            let dirs = path.iter().enumerate().filter(|(_, c)| **c == b'/').map(|(i, _)| (&path[..i], true));
            for (level, is_dir) in dirs.chain(std::iter::once((path.as_slice(), false))) {
                if is_dir && !seen.insert(level) {
                    continue;
                }
                if self.leaves_out(level, is_dir) {
                    found.push(level.to_vec());
                }
            }
        }
        found
    }

    /// These rules with `paths` exempt.
    pub fn with_exempt(&self, paths: impl IntoIterator<Item = Vec<u8>>) -> PathRules {
        let mut r = self.clone();
        r.exempt.extend(paths);
        r
    }
}

#[cfg(test)]
mod tests;

//! Safe mode: nothing that looks like a secret, no unknown binary file and no oversized file gets into the object
//! store or to a remote through spruce.
//!
//! It is on when any of these says so: [`Options::safe`](crate::Options::safe) (the CLI's `--safe`), `safe = true` at
//! the root of `.spruce/config.toml` or of `<common git dir>/spruce/config.toml`. Nothing turns it off again: a
//! `false` is only "not turned on here". The rules are `[safe_rules]`, the exceptions `[[safe_exceptions]]`, in both
//! files.
//!
//! How a write is refused before it starts:
//!
//! - Every operation gives a [`Batch`] the exact bytes it is about to store (files as git will keep them, messages,
//!   metadata, events, attachments) and writes only when the whole batch is clean.
//! - Below that, the two object writers ([`Git`](crate::git::Git) and [`Odb`](crate::git::Odb)) carry the [`Guard`]:
//!   they check what reaches them again (checked bytes are remembered, so this costs a lookup), and git commands that
//!   would write objects by themselves or publish refs are refused unless they come from here ([`Git::vetted`]).
//! - The objects of an operation wait outside the store until a ref is about to name them ([`hold`]): refused at its
//!   last step, it leaves nothing.
//! - What only git can compute (what it stages, merges) is computed in a temporary object directory outside the object
//!   store ([`quarantine`]), checked there, and the checked bytes are then written.
//! - Before refs are published or land, the history they would add is walked: every commit, message, tree entry and
//!   blob ([`history`]).
//!
//! What the compiler does not ask of a new write path:
//!
//! - A `Git` or an `Odb` made for a store gets the guard (`Git::with_guard`, `Repo::guarded`): without it nothing that
//!   goes through is checked. A store beside the project's objects is a [`hold::Target`] of its own.
//! - [`Git::vetted`] is for a command whose bytes went through a [`Batch`], or that neither stores nor publishes.
//! - An operation of several steps asks before the first one what the last one would be refused for: once a ref has
//!   moved, its objects are in the store. What a step writes or sends has a question of its own
//!   (`meta::check_next` for a task's record, `locks::check_release`, `journal_sync::check`, `stage::check_changes`,
//!   `Repo::check_push`), and so have steps that merge (`work::check_pull`, `merge::check_landings`). The test
//!   `a_refused_operation_has_changed_nothing` tries the operations one by one: a new one belongs there.
//!
//! [`Git::vetted`]: crate::git::Git::vetted

mod ahead;
pub(crate) mod audit;
pub(crate) mod detect;
pub(crate) mod history;
pub(crate) mod hold;
pub(crate) mod quarantine;
pub(crate) mod stage;

use crate::config::Config;
use crate::error::{Error, GENERAL, INTEGRITY, Result, USAGE};
use crate::paths::{Class, Origin, PathRules, exact_env_pattern, is_secret};
use detect::{Format, Found};
use gix_glob::Pattern;
use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

pub use audit::Audit;
pub use detect::DETECTOR_VERSION;

/// The environment variable that carries an explicit activation to the processes an operation starts (agents, merge
/// drivers, background spruce). The library reads it only from [`Options::git_env`](crate::Options), never from the
/// process; the CLI reads it from its own environment.
pub const ENV: &str = "SPRUCE_SAFE";

/// `max_file_bytes` when `[safe_rules]` does not set it.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// The slug of a refusal: something forbidden was found.
pub const BLOCKED: &str = "safe_blocked";
/// The slug of a refusal: something could not be inspected.
pub const NOT_INSPECTED: &str = "safe_not_inspected";

/// The rule for names that hold secrets.
const SECRET_NAME: &str = "path/secret-file";

/// A value of [`ENV`] that turns safe mode on.
pub fn truthy(v: &str) -> bool {
    !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "false" | "no" | "off")
}

/// Whether `envs` (extra environment of git commands) carries an activation.
pub(crate) fn asked(envs: &[(String, String)]) -> bool {
    envs.iter().any(|(k, v)| k == ENV && truthy(v))
}

/// This error is a refusal of safe mode: callers that carry on after other failures must pass it up.
pub fn is_refusal(e: &Error) -> bool {
    e.slug == BLOCKED || e.slug == NOT_INSPECTED
}

/// `r` with every error but a refusal of safe mode dropped: for the places that ignore failures on purpose.
pub(crate) fn only_refusal<T>(r: Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if is_refusal(&e) => Err(e),
        Err(_) => Ok(None),
    }
}

/// `text` with everything the built-in rules recognise replaced: for messages shown while safe mode is on.
pub fn scrub(text: &str) -> String {
    scrub_with(text, &[])
}

fn scrub_with(text: &str, extra: &[(String, Regex)]) -> String {
    let mut spots: Vec<_> = detect::ranges(text, extra).into_iter().map(|(r, _)| r).collect();
    if spots.is_empty() {
        return text.to_string();
    }
    spots.sort_by_key(|r| (r.start, r.end));
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for r in spots {
        if r.start >= at {
            out.push_str(&text[at..r.start]);
            out.push_str(crate::redact::MASK);
        }
        at = at.max(r.end);
    }
    out.push_str(&text[at..]);
    out
}

/// [`scrub`] on every string of a JSON document (names of object members too).
pub fn scrub_json(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::String(s) => Value::String(scrub(s)),
        Value::Array(a) => Value::Array(a.iter().map(scrub_json).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (scrub(k), scrub_json(v))).collect()),
        other => other.clone(),
    }
}

/// [`scrub`] on everything an error says.
pub fn scrub_error(mut e: Error) -> Error {
    e.message = scrub(&e.message);
    e.data = scrub_json(&e.data);
    e.next = e.next.iter().map(|n| scrub(n)).collect();
    if let crate::ErrorKind::Git { stderr, .. } = &mut e.kind {
        *stderr = scrub(stderr);
    }
    if let crate::ErrorKind::MergePolicy { blockers } = &mut e.kind {
        for b in blockers {
            b.message = scrub(&b.message);
            b.next = b.next.iter().map(|n| scrub(n)).collect();
            b.checks = b.checks.iter().map(|n| scrub(n)).collect();
            if let Some(o) = &mut b.path_owners {
                o.scrub();
            }
        }
    }
    e
}

/// Git commands that neither write objects nor publish refs, or only fetch what others wrote.
const HARMLESS: [&str; 46] = [
    "archive",
    "blame",
    "branch",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-ref-format",
    "clean",
    "clone",
    "config",
    "count-objects",
    "describe",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "fetch",
    "for-each-ref",
    "fsmonitor--daemon",
    "grep",
    "init",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "name-rev",
    "read-tree",
    "reflog",
    "remote",
    "reset",
    "rev-list",
    "rev-parse",
    "rm",
    "shortlog",
    "show",
    "show-ref",
    "sparse-checkout",
    "status",
    "stripspace",
    "submodule",
    "symbolic-ref",
    "update-ref",
    "var",
    "version",
    "worktree",
];

/// Whether an unchecked git command may run in safe mode. Refused: everything that stores objects or publishes refs,
/// and everything not known here.
pub(crate) fn allow(args: &[&str]) -> Result<()> {
    let cmd = crate::fsmonitor::subcommand(args);
    let has = |list: &[&str]| args.iter().any(|a| list.contains(a));
    let ok = match cmd {
        "" => true, // `git --exec-path`, `--version`
        "checkout" | "switch" => !has(&["-m", "--merge"]),
        "restore" => !has(&["-m", "--merge"]),
        "hash-object" => !has(&["-w"]),
        "merge" => has(&["--abort", "--quit"]),
        "merge-file" => !has(&["--object-id"]),
        "merge-tree" => has(&["--trivial-merge"]),
        "revert" | "cherry-pick" | "rebase" => has(&["--abort", "--quit"]),
        "tag" => has(&["-l", "--list", "-d", "--delete"]),
        "update-index" => {
            has(&[
                "--index-info",
                "--refresh",
                "--cacheinfo",
                "--force-remove",
                "--skip-worktree",
                "--no-skip-worktree",
            ]) && !has(&["--add"])
        }
        "submodule" => has(&["status"]),
        "reflog" => !has(&["expire", "delete"]),
        c => HARMLESS.contains(&c),
    };
    if ok {
        return Ok(());
    }
    Err(cannot("command", &format!("git {cmd}"), "git would store or publish what was not checked"))
}

// ---- policy ----------------------------------------------------------------------------------------------------

struct NameRule {
    id: String,
    pattern: Pattern,
}

#[derive(PartialEq, Eq, Hash)]
struct Exception {
    /// A path from the root of the worktree, or a record.
    record: bool,
    name: String,
    rule: String,
    sha256: String,
}

/// `[safe_rules]` and `[[safe_exceptions]]`, checked and compiled.
pub(crate) struct Policy {
    max_file_bytes: u64,
    names: Vec<NameRule>,
    contents: Vec<(String, Regex)>,
    blocked: BTreeSet<Format>,
    exceptions: HashSet<Exception>,
    /// The project's own `local` path rules: files of one machine, never to be shared.
    local: PathRules,
    /// All path rules in force.
    paths: PathRules,
    /// The same with only the project's file asked for `[paths] rules`, when the personal config has others: these.
    project: Option<PathRules>,
    version: [u8; 32],
}

fn bad(what: impl std::fmt::Display) -> Error {
    Error::new(USAGE, "bad_safe_policy", format!("safe mode policy: {what}"))
}

const TOP_KEYS: [&str; 4] = ["max_file_bytes", "blocked_formats", "paths", "contents"];

impl Policy {
    /// The policy of a merged config ([`Config::load`] joined the lists of both files). Messages name the place, not
    /// the text there: a config may hold a secret by mistake.
    pub(crate) fn from_config(config: &Config) -> Result<Policy> {
        Self::with_detector(config, DETECTOR_VERSION)
    }

    /// `detector`: the version of the built-in rules, a part of the policy's own.
    fn with_detector(config: &Config, detector: u32) -> Result<Policy> {
        let mut max_file_bytes = MAX_FILE_BYTES;
        let mut blocked: BTreeSet<Format> = Format::ALL.into_iter().filter(|f| !f.is_image()).collect();
        let (mut names, mut contents) = (vec![], vec![]);
        if let Some(rules) = config.raw.get("safe_rules") {
            let t = rules.as_table().ok_or_else(|| bad("[safe_rules] is not a table"))?;
            if t.keys().any(|k| !TOP_KEYS.contains(&k.as_str())) {
                return Err(bad(format!("[safe_rules] has an unknown key; it takes {}", TOP_KEYS.join(", "))));
            }
            if let Some(v) = t.get("max_file_bytes") {
                max_file_bytes = v
                    .as_integer()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| bad("safe_rules.max_file_bytes is not a positive number"))?
                    as u64;
            }
            if let Some(v) = t.get("blocked_formats") {
                let list = v.as_array().ok_or_else(|| bad("safe_rules.blocked_formats is not a list"))?;
                for (i, f) in list.iter().enumerate() {
                    let f = f.as_str().and_then(Format::parse).ok_or_else(|| {
                        let known: Vec<&str> = Format::ALL.iter().map(|f| f.name()).collect();
                        bad(format!("safe_rules.blocked_formats entry {} is none of {}", i + 1, known.join(", ")))
                    })?;
                    blocked.insert(f);
                }
            }
            let mut ids = HashSet::new();
            for (id, pattern, at) in Self::patterns(t, "paths")? {
                if !ids.insert(id.clone()) {
                    return Err(bad(format!("{at}: the id is used twice")));
                }
                let text = pattern.strip_prefix('/').map_or(pattern.clone(), |p| format!("/{p}"));
                let p = Pattern::from_bytes(text.as_bytes())
                    .filter(|p| !p.is_negative())
                    .ok_or_else(|| bad(format!("{at}: the pattern is not a .gitignore glob (no negation)")))?;
                names.push(NameRule { id: format!("custom/{id}"), pattern: p });
            }
            for (id, pattern, at) in Self::patterns(t, "contents")? {
                if !ids.insert(id.clone()) {
                    return Err(bad(format!("{at}: the id is used twice")));
                }
                let re =
                    Regex::new(&pattern).map_err(|_| bad(format!("{at}: the pattern is not a regular expression")))?;
                if re.is_match("") {
                    return Err(bad(format!("{at}: the pattern matches an empty text")));
                }
                contents.push((format!("custom/{id}"), re));
            }
        }
        let mut exceptions = HashSet::new();
        if let Some(list) = config.raw.get("safe_exceptions") {
            let list = list.as_array().ok_or_else(|| bad("safe_exceptions is not a list of tables"))?;
            for (i, e) in list.iter().enumerate() {
                exceptions
                    .insert(Self::exception(e).map_err(|why| bad(format!("safe_exceptions entry {}: {why}", i + 1)))?);
            }
        }
        // the project's own rules only: the built-in `local secret` is `path/secret-file`
        let paths = PathRules::lenient(config);
        let own = crate::paths::own_rules(&toml::Value::Table(config.raw.clone()));
        let project = (own != config.project_path_rules).then(|| paths.with_own(&config.project_path_rules));
        let mut local = paths.clone();
        local.rules.retain(|r| matches!(r.origin, Origin::Config { .. }) && r.pattern != "secret");
        let mut h = Sha256::new();
        h.update(format!("spruce-safe {detector} {max_file_bytes}\n"));
        for f in &blocked {
            h.update(format!("format {}\n", f.name()));
        }
        for n in &names {
            h.update(format!("path {} {:?}\n", n.id, n.pattern));
        }
        for (id, re) in &contents {
            h.update(format!("content {id} {}\n", re.as_str()));
        }
        let version = h.finalize().into();
        Ok(Policy { max_file_bytes, names, contents, blocked, exceptions, local, paths, project, version })
    }

    /// (id, pattern, where it stands) of the entries of `[[safe_rules.<key>]]`.
    fn patterns(t: &toml::Table, key: &str) -> Result<Vec<(String, String, String)>> {
        let Some(v) = t.get(key) else { return Ok(vec![]) };
        let list = v.as_array().ok_or_else(|| bad(format!("safe_rules.{key} is not a list of tables")))?;
        list.iter()
            .enumerate()
            .map(|(i, e)| {
                let at = format!("safe_rules.{key} entry {}", i + 1);
                let e = e.as_table().ok_or_else(|| bad(format!("{at}: not a table with id and pattern")))?;
                if e.keys().any(|k| k != "id" && k != "pattern") {
                    return Err(bad(format!("{at}: it takes id and pattern, nothing else")));
                }
                let id = e.get("id").and_then(|v| v.as_str()).filter(|id| {
                    (1..=64).contains(&id.len())
                        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                });
                let id = id.ok_or_else(|| bad(format!("{at}: id must be 1 to 64 of a-z, 0-9 and -")))?;
                let pattern = e.get("pattern").and_then(|v| v.as_str()).filter(|p| !p.trim().is_empty());
                let pattern = pattern.ok_or_else(|| bad(format!("{at}: no pattern")))?;
                Ok((id.to_string(), pattern.to_string(), at))
            })
            .collect()
    }

    fn exception(e: &toml::Value) -> std::result::Result<Exception, &'static str> {
        let t = e.as_table().ok_or("not a table")?;
        if t.keys().any(|k| !["path", "record", "rule", "sha256", "reason"].contains(&k.as_str())) {
            return Err("it takes path or record, rule, sha256 and reason, nothing else");
        }
        let get = |k: &str| t.get(k).map(|v| v.as_str().filter(|s| !s.trim().is_empty()));
        let (record, name) = match (get("path"), get("record")) {
            (Some(Some(p)), None) => (false, p),
            (None, Some(Some(r))) => (true, r),
            _ => return Err("it needs either path or record"),
        };
        let rule = get("rule").flatten().ok_or("no rule id")?;
        if rule == detect::UNREADABLE {
            return Err("the rule is about what could not be inspected, which no exception covers");
        }
        let sha = get("sha256").flatten().ok_or("no sha256")?;
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("sha256 is not 64 hexadecimal digits");
        }
        get("reason").flatten().ok_or("no reason")?;
        Ok(Exception { record, name: name.into(), rule: rule.into(), sha256: sha.to_ascii_lowercase() })
    }

    /// The rule of the project that says of exactly this `*.env` file that it is source: `source /<path>`, deciding in
    /// the project's file alone and among the rules in force. The personal config can take that away, not give it.
    fn source_rule(&self, path: &[u8]) -> Option<String> {
        let path = std::str::from_utf8(path).ok()?;
        let pattern = exact_env_pattern(path)?;
        let decides = |r: &PathRules| r.decided_by_source(path, &pattern);
        (decides(&self.paths) && self.project.as_ref().is_none_or(decides)).then(|| format!("source {pattern}"))
    }

    /// What would let the refused name `path` through, when a rule can (see [`Policy::source_rule`]).
    fn source_advice(&self, path: &str) -> Option<String> {
        let pattern = exact_env_pattern(path)?;
        if !self.paths.reaches(path) || self.project.as_ref().is_some_and(|p| !p.reaches(path)) {
            return None;
        }
        // (quoted as TOML writes it too)
        let rule = serde_json::Value::from(format!("source {pattern}"));
        let too = if self.project.is_some() { ", and in those of the personal config, which replace them" } else { "" };
        Some(format!(
            "or, when {path} holds nothing secret, put {rule} first in [paths] rules of {}{too}: its content is still \
             checked",
            crate::config::PATH
        ))
    }

    /// The rules the name of a file breaks, whatever it holds.
    fn name_rules(&self, path: &[u8]) -> Vec<String> {
        self.judge_name(path).0
    }

    /// [`Policy::name_rules`], and the rule of the project without which `path/secret-file` would be one of them.
    fn judge_name(&self, path: &[u8]) -> (Vec<String>, Option<String>) {
        let mut found = BTreeSet::new();
        let mut source = None;
        let lower = path.to_ascii_lowercase();
        let dirs = || path.iter().enumerate().filter(|(_, c)| **c == b'/').map(|(i, _)| i);
        if is_secret(path, false)
            || is_secret(&lower, false)
            || dirs().any(|i| is_secret(&path[..i], true) || is_secret(&lower[..i], true))
        {
            source = self.source_rule(path);
            if source.is_none() {
                found.insert(SECRET_NAME.to_string());
            }
        }
        let text = String::from_utf8_lossy(path);
        let verdict = self.local.classify(&text, false);
        if verdict.class == Class::Local {
            found.insert("path/local-rule".to_string());
        }
        for r in &self.names {
            if matches(&r.pattern, path, false) || dirs().any(|i| matches(&r.pattern, &path[..i], true)) {
                found.insert(r.id.clone());
            }
        }
        let base = text.rsplit('/').next().unwrap_or_default();
        for f in Format::of_name(base) {
            if self.blocked.contains(&f) {
                found.insert(format!("format/{}", f.name()));
            }
        }
        // a secret written into the name itself
        found.extend(detect::secrets(&text, &self.contents).into_iter().map(|(_, r)| r));
        (found.into_iter().collect(), source)
    }

    fn excepts(&self, record: bool, name: &str, rule: &str, sha256: &str) -> bool {
        !self.exceptions.is_empty()
            && self.exceptions.contains(&Exception {
                record,
                name: name.into(),
                rule: rule.into(),
                sha256: sha256.into(),
            })
    }

    /// Some exception names this path and rule (its content must still match).
    fn may_except(&self, record: bool, name: &str, rule: &str) -> bool {
        self.exceptions.iter().any(|e| e.record == record && e.name == name && e.rule == rule)
    }
}

fn matches(p: &Pattern, path: &[u8], is_dir: bool) -> bool {
    p.matches_repo_relative_path(
        path.into(),
        path.iter().rposition(|&b| b == b'/').map(|i| i + 1),
        Some(is_dir),
        gix_glob::pattern::Case::Sensitive,
        gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
    )
}

// ---- results ---------------------------------------------------------------------------------------------------

/// Something forbidden. It never holds the value found, a part of it, or a name that contains one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Finding {
    /// The file, from the root of the worktree; parts of the name that look like a secret are `[hidden]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Or the record: `commit-message`, `branch.toml#description`, `event.json#data.input.command`, …
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// The stable id of the rule, as exceptions name it.
    pub rule: String,
    /// The commit (or tag) of the history that has it; `<session>:<step>` in the journal source `local`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The journal source that has it (`local`, `remote-<hash>`), when it is not in the project's git database.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub remediation: String,
}

/// A file whose name `path/secret-file` would refuse, but for the project's own rule for exactly this file. Only the
/// name was let through: what else is wrong with the file is a [`Finding`] all the same.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct SourceExemption {
    /// The file, from the root of the worktree, masked as [`Finding::path`] is.
    pub path: String,
    /// The rule as `[paths] rules` has it: `source /release.env`; masked like the path.
    pub rule: String,
    /// The config file with the rule, from the root of the worktree: `.spruce/config.toml`.
    pub config: String,
}

/// Something that could not be looked at: never taken for clean, never excepted.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Failure {
    /// The path, record or ref.
    pub what: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// As in [`Finding::source`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Clean,
    Findings,
    InspectionFailed,
}

/// What an inspection found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub failures: Vec<Failure>,
}

impl Report {
    pub fn status(&self) -> Status {
        // a failure hides an unknown number of findings: it decides
        if !self.failures.is_empty() {
            Status::InspectionFailed
        } else if !self.findings.is_empty() {
            Status::Findings
        } else {
            Status::Clean
        }
    }

    fn sorted(mut self) -> Report {
        self.findings.sort();
        self.findings.dedup();
        self.failures.sort();
        self.failures.dedup();
        self
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({ "status": self.status(), "findings": self.findings, "failures": self.failures })
    }

    /// One line for each finding and failure.
    pub fn lines(&self) -> Vec<String> {
        let at = |source: &Option<String>, rev: &Option<String>| {
            let id = |r: &str| r.bytes().all(|b| b.is_ascii_hexdigit());
            let rev = rev.as_deref().map(|r| if id(r) { crate::util::short(r) } else { r });
            let at: Vec<&str> = source.as_deref().into_iter().chain(rev).collect();
            if at.is_empty() { String::new() } else { format!(" in {}", at.join(":")) }
        };
        let found = self.findings.iter().map(|f| {
            let name = f.path.as_deref().or(f.record.as_deref()).unwrap_or("?");
            let line = f.line.map(|l| format!(":{l}")).unwrap_or_default();
            format!("{name}{line}{}: {}; {}", at(&f.source, &f.revision), f.rule, f.remediation)
        });
        let failed = self.failures.iter();
        let failed = failed.map(|f| format!("{}{}: not inspected: {}", f.what, at(&f.source, &f.revision), f.reason));
        found.chain(failed).collect()
    }

    /// `Ok` when clean, else the refusal of `what` ("commit", "push", ...).
    pub(crate) fn refuse(self, what: &str) -> Result<()> {
        let (slug, code, why) = match self.status() {
            Status::Clean => return Ok(()),
            Status::Findings => (BLOCKED, GENERAL, "forbidden content"),
            Status::InspectionFailed => (NOT_INSPECTED, INTEGRITY, "something could not be inspected"),
        };
        let lines = self.lines();
        let mut shown: Vec<String> = lines.iter().take(20).map(|l| format!("  {l}")).collect();
        if lines.len() > 20 {
            shown.push(format!("  … and {} more", lines.len() - 20));
        }
        Err(Error::new(
            code,
            slug,
            format!("safe mode refused the {what}: {why}; nothing was written\n{}", shown.join("\n")),
        )
        .data(serde_json::json!({ "safe": self.json() }))
        .next("spruce safe check"))
    }
}

/// `advice`: another way out for this very file.
fn remediation(rule: &str, history: bool, advice: Option<String>) -> String {
    let now = match rule.split_once('/').map_or(rule, |(g, _)| g) {
        _ if rule == detect::UNREADABLE => "save the picture again without its compressed text, which cannot be read",
        "path" => "keep the file out of git (.gitignore) and share an example without values instead",
        "format" => "keep binary files out of the repository, or add a [[safe_exceptions]] entry for this content",
        "limit" => "keep the file out of the repository, or raise safe_rules.max_file_bytes",
        _ => "remove the value and read it from the environment or a secret store",
    };
    let now = advice.map_or(now.to_string(), |a| format!("{now}; {a}"));
    if history {
        return format!("revoke the credential if it is one; history keeps it until it is rewritten; then {now}");
    }
    now
}

/// A refusal for a reason that is no finding: git or a file did not let the exact bytes be checked first.
pub(crate) fn cannot(what: &str, label: &str, reason: impl Into<String>) -> Error {
    let failure = Failure { what: label.into(), reason: reason.into(), revision: None, source: None };
    let r = Report { findings: vec![], failures: vec![failure] };
    r.refuse(what).expect_err("a failure is a refusal")
}

// ---- the guard -------------------------------------------------------------------------------------------------

/// Work done by checks since the repository was opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    /// Bytes given to the detectors.
    pub bytes_inspected: u64,
    pub contents_inspected: u64,
    /// Checks answered by an earlier one (this process or the cache file).
    pub checks_reused: u64,
}

type Key = [u8; 32];

#[derive(Default)]
struct Known {
    /// Clean contents, objects and records by key.
    clean: HashSet<Key>,
    /// Those not in the cache file yet.
    fresh: Vec<Key>,
    /// Contents let through by an exception, for the write that follows (never stored).
    excepted: HashSet<Key>,
    /// Names let through by an exception, for the trees that follow.
    names: HashSet<Vec<u8>>,
}

/// The policy and what is known to pass it; shared by every `Git` and `Odb` of a repository opened in safe mode.
pub(crate) struct Guard {
    policy: Policy,
    /// `<common git dir>/spruce/safe/<policy version>`; `None`: nothing is added to it (audits only read it).
    cache: Option<PathBuf>,
    /// The cache file was cut short or altered: the next write starts it anew.
    broken: std::sync::atomic::AtomicBool,
    /// The common git directory: its `spruce/` holds the scratch folders.
    common_dir: PathBuf,
    held: Mutex<Vec<hold::Held>>,
    known: Mutex<Known>,
    bytes: AtomicU64,
    inspected: AtomicU64,
    reused: AtomicU64,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Guard")
    }
}

/// One record of the cache file: a key and its check.
const RECORD: usize = 40;

impl Guard {
    /// `persist`: keep what turns out clean in the cache file.
    pub(crate) fn new(policy: Policy, common_dir: &Path, persist: bool) -> Guard {
        let name: String = policy.version[..12].iter().map(|b| format!("{b:02x}")).collect();
        let cache = common_dir.join("spruce/safe").join(name);
        let mut known = Known::default();
        let mut broken = false;
        if let Ok(data) = std::fs::read(&cache) {
            match Self::parse(&policy, &data) {
                Some(keys) => known.clean = keys,
                // everything is checked again
                None => broken = true,
            }
        }
        Guard {
            policy,
            cache: persist.then_some(cache),
            broken: broken.into(),
            common_dir: common_dir.to_path_buf(),
            held: Mutex::new(vec![]),
            known: Mutex::new(known),
            bytes: AtomicU64::new(0),
            inspected: AtomicU64::new(0),
            reused: AtomicU64::new(0),
        }
    }

    /// The guard of a repository worked on without [`Repo::open`](crate::Repo::open), or `None` when safe mode is off
    /// there. `root`: its worktree (none: a bare one). `env`: what git commands get, which may ask for safe mode.
    ///
    /// A config of the worktree that cannot be read counts as asking for it: the file may be about to be replaced, so
    /// it must not stop the work for good, and then the personal config says what is forbidden.
    pub(crate) fn of_dirs(
        root: Option<&Path>,
        common_dir: &Path,
        env: &[(String, String)],
    ) -> Result<Option<std::sync::Arc<Guard>>> {
        // no `.spruce/config.toml` is ever there
        let nowhere = common_dir.join("spruce/no-worktree");
        let bad = |e: &Error| matches!(e.slug.as_str(), "config" | "bad_safe_policy");
        let config = match Config::load_with(root.unwrap_or(&nowhere), common_dir, asked(env)) {
            Err(e) if bad(&e) && root.is_some() => Config::load_with(&nowhere, common_dir, true)?,
            c => c?,
        };
        if !config.safe {
            return Ok(None);
        }
        Ok(Some(std::sync::Arc::new(Guard::new(Policy::from_config(&config)?, common_dir, true))))
    }

    fn tag(policy: &Policy, key: &[u8]) -> [u8; 8] {
        let h = Sha256::new().chain_update(b"spruce-safe-cache").chain_update(policy.version).chain_update(key);
        h.finalize()[..8].try_into().expect("8 bytes")
    }

    fn parse(policy: &Policy, data: &[u8]) -> Option<HashSet<Key>> {
        let (records, rest) = data.as_chunks::<RECORD>();
        if !rest.is_empty() {
            return None;
        }
        records
            .iter()
            .map(|r| (Self::tag(policy, &r[..32]) == r[32..]).then(|| r[..32].try_into().expect("32 bytes")))
            .collect()
    }

    /// Append what was found clean to the cache file. A failure only costs the next check its speed.
    fn flush(&self) {
        let Some(cache) = &self.cache else { return };
        let fresh = match self.known.lock() {
            Ok(mut k) => std::mem::take(&mut k.fresh),
            Err(_) => return,
        };
        if fresh.is_empty() {
            return;
        }
        let mut data = Vec::with_capacity(fresh.len() * RECORD);
        for k in fresh {
            data.extend_from_slice(&k);
            data.extend_from_slice(&Self::tag(&self.policy, &k));
        }
        use std::io::Write;
        if let Some(dir) = cache.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if self.broken.swap(false, Ordering::Relaxed) {
            let _ = std::fs::remove_file(cache);
        }
        // (one write: records of processes running at the same time do not mix)
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(cache).and_then(|mut f| f.write_all(&data));
    }

    pub(crate) fn stats(&self) -> Stats {
        Stats {
            bytes_inspected: self.bytes.load(Ordering::Relaxed),
            contents_inspected: self.inspected.load(Ordering::Relaxed),
            checks_reused: self.reused.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn scrub(&self, text: &str) -> String {
        scrub_with(text, &self.policy.contents)
    }

    fn key(kind: &str, data: &[u8]) -> Key {
        Sha256::new().chain_update(kind).chain_update(b"\0").chain_update(data).finalize().into()
    }

    fn is_clean(&self, key: &Key) -> bool {
        let yes = self.known.lock().is_ok_and(|k| k.clean.contains(key));
        if yes {
            self.reused.fetch_add(1, Ordering::Relaxed);
        }
        yes
    }

    fn set_clean(&self, key: Key) {
        if let Ok(mut k) = self.known.lock()
            && k.clean.insert(key)
        {
            k.fresh.push(key);
        }
    }

    /// What is forbidden in a content, by itself (no name, no exceptions).
    fn content(&self, bytes: &[u8]) -> Vec<Found> {
        let key = Self::key("content", bytes);
        if self.is_clean(&key) {
            return vec![];
        }
        self.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.inspected.fetch_add(1, Ordering::Relaxed);
        let mut found = detect::scan(bytes, &self.policy.blocked, &self.policy.contents);
        // (with no escapes the text is what it says, and was read as such)
        if bytes.contains(&b'\\') {
            found.extend(self.escaped(bytes).into_iter().map(|rule| Found { line: None, rule }));
        }
        if found.is_empty() {
            self.set_clean(key);
        }
        found
    }

    /// The name breaks a rule for files, or would but for a rule of the project: it matters whether it is a file's or
    /// a record's.
    fn name_matters(&self, path: &[u8]) -> bool {
        let (rules, source) = self.policy.judge_name(path);
        !rules.is_empty() || source.is_some()
    }

    /// Nothing is forbidden in this text, by itself.
    pub(crate) fn passes(&self, text: &str) -> bool {
        self.content(text.as_bytes()).is_empty()
    }

    /// The rules broken by the strings of a JSON or TOML document as a program reads them (`\n` and `\/` hide
    /// nothing), without what the text shows as it stands. An exception for what it shows must not cover them unseen.
    fn escaped(&self, bytes: &[u8]) -> BTreeSet<String> {
        let mut read: BTreeSet<(String, String)> = BTreeSet::new();
        for doc in json_documents(bytes).iter().chain(&toml_document(bytes)) {
            strings(doc, &mut |s| {
                let s = detect::unescaped(s);
                let found = detect::ranges(&s, &self.policy.contents);
                read.extend(found.into_iter().map(|(at, rule)| (rule, s[at].to_string())));
            });
        }
        if !read.is_empty() {
            let text = String::from_utf8_lossy(bytes);
            for shown in [detect::unescaped(&text), Cow::Borrowed(&*text)] {
                for (at, rule) in detect::ranges(&shown, &self.policy.contents) {
                    let value = &shown[at];
                    let value = serde_json::from_str(&format!("\"{value}\"")).unwrap_or_else(|_| value.to_string());
                    read.remove(&(rule, value));
                }
            }
        }
        read.into_iter().map(|(rule, _)| rule).collect()
    }

    /// An object of the store was checked before as `kind` (`file`, `record`, `commit`) and is clean by itself. An id
    /// names one content in a repository.
    fn object_is_clean(&self, kind: &str, id: &str) -> bool {
        self.is_clean(&Self::key(kind, id.as_bytes()))
    }

    fn object_set_clean(&self, kind: &str, id: &str) {
        self.set_clean(Self::key(kind, id.as_bytes()));
    }

    /// Start checking what one operation is about to write.
    pub(crate) fn batch(&self) -> Batch<'_> {
        let (report, exempt) = (Report::default(), BTreeSet::new());
        Batch { guard: self, report, exempt, revision: None, source: None, files: vec![] }
    }

    /// A name for a finding: control characters escaped, the parts that hold a secret hidden.
    pub(crate) fn label(&self, path: &[u8]) -> String {
        let text = String::from_utf8_lossy(path);
        let dirty = |s: &str| !detect::ranges(s, &self.policy.contents).is_empty();
        let plain = |s: &str| -> String {
            s.chars().flat_map(|c| if c.is_control() { c.escape_default().collect() } else { vec![c] }).collect()
        };
        if !dirty(&text) {
            return crate::util::truncate(&plain(&text), 400);
        }
        let parts: Vec<String> =
            text.split('/').map(|p| if dirty(p) { "[hidden]".to_string() } else { plain(p) }).collect();
        let joined = parts.join("/");
        // a secret over several parts (an address with credentials): nothing of it is shown
        if parts.iter().all(|p| p != "[hidden]") || dirty(&joined) { "[hidden]".into() } else { joined }
    }

    /// The last check, in the object writers: `data` as an object of `kind` may be stored.
    pub(crate) fn object(&self, kind: &str, data: &[u8]) -> Result<()> {
        let mut b = self.batch();
        match kind {
            "blob" => {
                let key = Self::key("content", data);
                if !self.known.lock().is_ok_and(|k| k.excepted.contains(&key)) {
                    let found = self.content(data);
                    b.found(true, "object", found, || Self::sha(data));
                }
            }
            "tree" => {
                for (_, name) in tree_entries(data).ok_or_else(|| cannot("write", "tree", "not a tree object"))? {
                    let ok = self.known.lock().is_ok_and(|k| k.names.contains(&name));
                    if !ok && !detect::secrets(&String::from_utf8_lossy(&name), &self.policy.contents).is_empty() {
                        b.file_name(&name, None);
                    }
                }
            }
            _ => {
                b.commit(data);
            }
        }
        b.done("write")
    }

    fn sha(data: &[u8]) -> String {
        hex(&Sha256::digest(data))
    }
}

pub(crate) fn hex(b: &[u8]) -> String {
    // (thousands of ids for each commit: no formatting for every byte)
    let digit = |n: u8| char::from(b"0123456789abcdef"[n as usize]);
    b.iter().flat_map(|b| [digit(b >> 4), digit(b & 15)]).collect()
}

/// (mode, name) of the entries of a raw SHA-1 or SHA-256 tree object.
fn tree_entries(data: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let read = |id_len: usize| -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
        let (mut at, mut out) = (0, vec![]);
        while at < data.len() {
            let space = at + data[at..].iter().position(|&b| b == b' ')?;
            if !data[at..space].iter().all(|b| b.is_ascii_digit()) || !(5..=6).contains(&(space - at)) {
                return None;
            }
            let nul = space + data[space..].iter().position(|&b| b == 0)?;
            data.get(nul + 1..nul + 1 + id_len)?;
            out.push((data[at..space].to_vec(), data[space + 1..nul].to_vec()));
            at = nul + 1 + id_len;
        }
        Some(out)
    };
    read(20).or_else(|| read(32))
}

/// Everything one operation is about to write or publish, checked together: nothing may be written before
/// [`Batch::done`] says so.
pub(crate) struct Batch<'a> {
    guard: &'a Guard,
    report: Report,
    /// The files whose names only a rule of the project let through.
    exempt: BTreeSet<SourceExemption>,
    /// The commit being looked at, in a walk of history.
    revision: Option<String>,
    /// The journal source being looked at, when it is not the project's git database.
    source: Option<String>,
    /// Folders of ordinary files (a journal store), which have contents that git does not see.
    files: Vec<crate::git::Odb>,
}

impl Batch<'_> {
    pub(crate) fn guard(&self) -> &Guard {
        self.guard
    }

    /// Contents git does not have may be in the journal store `odb` (one of ordinary files; for others, git is told).
    pub(crate) fn also_in(&mut self, odb: &crate::git::Odb) {
        if odb.is_plain() && !self.files.iter().any(|f| f.dir == odb.dir) {
            self.files.push(odb.clone());
        }
    }

    /// A content of the stores [`Batch::also_in`] named, as long as it is what its name says.
    fn in_files(&self, id: &str) -> Option<Vec<u8>> {
        self.files.iter().find_map(|f| f.read_checked("blob", id))
    }

    /// How many findings and failures there are.
    pub(crate) fn found_so_far(&self) -> usize {
        self.report.findings.len() + self.report.failures.len()
    }

    pub(crate) fn at(&mut self, revision: Option<&str>) {
        self.revision = revision.map(String::from);
    }

    /// What follows is in this journal source.
    pub(crate) fn within(&mut self, source: Option<&str>) {
        self.source = source.map(String::from);
        self.revision = None;
    }

    /// Add findings that no exception covers. `true`: something passed only by an exception.
    fn found(&mut self, record: bool, name: &str, found: Vec<Found>, sha: impl Fn() -> String) -> bool {
        if found.is_empty() {
            return false;
        }
        let policy = &self.guard.policy;
        let sha = found.iter().any(|f| policy.may_except(record, name, &f.rule)).then(sha);
        let (mut excepted, mut label) = (false, None);
        for f in found {
            if sha.as_ref().is_some_and(|s| policy.excepts(record, name, &f.rule, s)) {
                excepted = true;
                continue;
            }
            let label = label.get_or_insert_with(|| self.guard.label(name.as_bytes())).clone();
            let (path, rec) = if record { (None, Some(label)) } else { (Some(label), None) };
            // (a name that is not shown as it is is not repeated in an advice either)
            let shown = path.as_deref().filter(|p| f.rule == SECRET_NAME && *p == name);
            let advice = shown.and_then(|p| policy.source_advice(p));
            let remediation = remediation(&f.rule, self.revision.is_some(), advice);
            let (line, rule, revision, source) = (f.line, f.rule, self.revision.clone(), self.source.clone());
            self.report.findings.push(Finding { path, record: rec, line, rule, revision, source, remediation });
        }
        excepted
    }

    fn approve(&self, path: &[u8], bytes: Option<&[u8]>) {
        if let Ok(mut k) = self.guard.known.lock() {
            if let Some(b) = bytes {
                k.excepted.insert(Guard::key("content", b));
            }
            k.names.extend(path.split(|&b| b == b'/').map(<[u8]>::to_vec));
        }
    }

    /// The name of a file; `bytes`: its content, when an exception may need it.
    pub(crate) fn file_name(&mut self, path: &[u8], bytes: Option<&[u8]>) {
        let (found, source) = self.guard.policy.judge_name(path);
        if source.is_some() {
            let label = self.guard.label(path);
            let (rule, config) = (format!("source /{label}"), crate::config::PATH.to_string());
            self.exempt.insert(SourceExemption { path: label, rule, config });
        }
        let found = found.into_iter().map(|rule| Found { line: None, rule }).collect();
        let sha = || bytes.map(Guard::sha).unwrap_or_default();
        if self.found(false, &String::from_utf8_lossy(path), found, sha) {
            self.approve(path, bytes);
        }
    }

    /// See [`Guard::name_matters`].
    pub(crate) fn name_matters(&self, path: &[u8]) -> bool {
        self.guard.name_matters(path)
    }

    /// The files let through so far by a rule of the project for their names.
    pub(crate) fn source_exemptions(&self) -> Vec<SourceExemption> {
        self.exempt.iter().cloned().collect()
    }

    /// What is said of a file `path` is not what is said of a record with this name: a rule for names is about it, or
    /// an exception is for the record.
    pub(crate) fn record_or_file(&self, path: &[u8]) -> bool {
        // (records are at the top of their trees)
        let excepted = |e: &Exception| e.record && e.name.split('#').next().map(str::as_bytes) == Some(path);
        !path.contains(&b'/') && (self.guard.policy.exceptions.iter().any(excepted) || self.name_matters(path))
    }

    /// The name breaks a rule for which an exception on this path exists: the content must be read to tell.
    pub(crate) fn name_needs_content(&self, path: &[u8]) -> bool {
        let policy = &self.guard.policy;
        if policy.exceptions.is_empty() {
            return false;
        }
        let name = String::from_utf8_lossy(path);
        policy.name_rules(path).iter().any(|r| policy.may_except(false, &name, r))
    }

    pub(crate) fn over_limit(&self, size: u64) -> bool {
        size > self.guard.policy.max_file_bytes
    }

    /// A file of `size` bytes is over the limit and no exception names it: a finding, and there is no need to read it.
    pub(crate) fn too_big(&mut self, path: &[u8], size: u64) -> bool {
        let name = String::from_utf8_lossy(path);
        let rule = "limit/file-size";
        if size <= self.guard.policy.max_file_bytes || self.guard.policy.may_except(false, &name, rule) {
            return false;
        }
        self.found(false, &name, vec![Found { line: None, rule: rule.into() }], String::new);
        true
    }

    /// A file exactly as git will keep it (or keeps it).
    pub(crate) fn file(&mut self, path: &[u8], bytes: &[u8]) {
        let id = crate::git::object_id("blob", bytes);
        self.file_name(path, Some(bytes));
        self.file_content(path, bytes, Some(&id));
    }

    /// The content of a file whose name was checked. `id`: its object id, remembered when the content is clean.
    pub(crate) fn file_content(&mut self, path: &[u8], bytes: &[u8], id: Option<&str>) {
        if self.too_big(path, bytes.len() as u64) {
            return;
        }
        let mut found = self.guard.content(bytes);
        if bytes.len() as u64 > self.guard.policy.max_file_bytes {
            found.push(Found { line: None, rule: "limit/file-size".into() });
        } else if found.is_empty()
            && let Some(id) = id
        {
            self.guard.object_set_clean("file", id);
        }
        if self.found(false, &String::from_utf8_lossy(path), found, || Guard::sha(bytes)) {
            self.approve(path, Some(bytes));
        }
    }

    /// A text spruce puts into a record or a message, as it was given (before any masking). `true`: it passed only
    /// by an exception.
    pub(crate) fn text(&mut self, record: &str, text: &str) -> bool {
        let found = self.guard.content(text.as_bytes());
        // a text shorter than a file: control characters in it are not a binary format
        let found = found.into_iter().filter(|f| f.rule != "format/unknown-binary").collect();
        let excepted = self.found(true, record, found, || Guard::sha(text.as_bytes()));
        if excepted {
            self.approve(b"", Some(text.as_bytes()));
        }
        excepted
    }

    /// The name of a file in one of spruce's own commits. An event's attachments are named by who records them; the
    /// other names are spruce's.
    pub(crate) fn record_name(&mut self, name: &[u8]) {
        self.text("event.json#attachment", &String::from_utf8_lossy(name));
    }

    /// A stored record: the bytes of a file spruce writes. JSON and TOML are checked value by value (an exception
    /// names one: `branch.toml#description`), then as a whole without the excepted values.
    pub(crate) fn record(&mut self, name: &str, bytes: &[u8]) {
        let key = Guard::key(&format!("record {}", name.rsplit('.').next().unwrap_or_default()), bytes);
        if self.guard.is_clean(&key) {
            return;
        }
        let before = self.report.findings.len();
        let mut excepted = false;
        for doc in documents(name, bytes) {
            let mut doc = doc;
            let mut passed = vec![];
            walk(&mut doc, &mut String::new(), &mut |at, s| {
                let found = self.guard.content(s.as_bytes());
                if found.is_empty() {
                    return;
                }
                let n = self.report.findings.len();
                let label = format!("{name}#{at}");
                self.found(true, &label, found, || Guard::sha(s.as_bytes()));
                if self.report.findings.len() == n {
                    passed.push(at.to_string());
                }
            });
            if !passed.is_empty() {
                excepted = true;
                walk(&mut doc, &mut String::new(), &mut |at, s| {
                    if passed.iter().any(|p| p == at) {
                        s.clear();
                    }
                });
                let rest = self.guard.content(doc.to_string().as_bytes());
                self.found(true, name, rest, || Guard::sha(bytes));
            }
        }
        if self.report.findings.len() == before && !excepted {
            let found = self.guard.content(bytes);
            excepted = self.found(true, name, found, || Guard::sha(bytes));
        }
        if self.report.findings.len() == before {
            if excepted {
                self.approve(b"", Some(bytes));
            } else {
                self.guard.set_clean(key);
            }
        }
    }

    /// The raw commit (or tag) object: its header lines and its message.
    pub(crate) fn commit(&mut self, data: &[u8]) -> bool {
        let split = data.windows(2).position(|w| w == b"\n\n").unwrap_or(data.len());
        let head: Vec<&[u8]> = data[..split]
            .split(|&b| b == b'\n')
            .filter(|l| !l.starts_with(b"tree ") && !l.starts_with(b"parent ") && !l.starts_with(b"object "))
            .collect();
        let head = self.text("commit-header", &String::from_utf8_lossy(&head.join(&b'\n')));
        self.text("commit-message", &String::from_utf8_lossy(data.get(split + 2..).unwrap_or_default())) || head
    }

    /// Something could not be read: the operation is refused, no exception helps.
    pub(crate) fn failed(&mut self, what: &[u8], reason: impl Into<String>) {
        let (what, reason) = (self.guard.label(what), self.guard.scrub(&reason.into()));
        let (revision, source) = (self.revision.clone(), self.source.clone());
        self.report.failures.push(Failure { what, reason, revision, source });
    }

    pub(crate) fn report(self) -> Report {
        self.guard.flush();
        self.report.sorted()
    }

    /// Everything passed, or the refusal of `what`.
    pub(crate) fn done(self, what: &str) -> Result<()> {
        self.report().refuse(what)
    }
}

/// The documents of a JSON, JSON Lines or TOML record; none for other texts, or when it does not parse (it is then
/// checked as plain text only).
fn documents(name: &str, bytes: &[u8]) -> Vec<serde_json::Value> {
    if name.ends_with(".toml") { toml_document(bytes).into_iter().collect() } else { json_documents(bytes) }
}

fn toml_document(bytes: &[u8]) -> Option<serde_json::Value> {
    toml::from_str(std::str::from_utf8(bytes).ok()?).ok()
}

fn json_documents(bytes: &[u8]) -> Vec<serde_json::Value> {
    if !matches!(bytes.trim_ascii_start().first(), Some(b'{' | b'[')) {
        return vec![];
    }
    match serde_json::from_slice(bytes) {
        Ok(v) => vec![v],
        Err(_) => bytes.split(|&b| b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect(),
    }
}

/// Every string of a document, the names of its members too.
fn strings(v: &serde_json::Value, f: &mut dyn FnMut(&str)) {
    use serde_json::Value;
    match v {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter().for_each(|x| strings(x, f)),
        Value::Object(o) => o.iter().for_each(|(k, x)| {
            f(k);
            strings(x, f);
        }),
        _ => {}
    }
}

/// Every value of a document that is a string, with its place (`data.input.command`, `comments[2].body`).
fn walk(v: &mut serde_json::Value, at: &mut String, f: &mut dyn FnMut(&str, &mut String)) {
    use serde_json::Value;
    let len = at.len();
    match v {
        Value::String(s) => f(at, s),
        Value::Array(a) => {
            for (i, x) in a.iter_mut().enumerate() {
                at.push_str(&format!("[{i}]"));
                walk(x, at, f);
                at.truncate(len);
            }
        }
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if !at.is_empty() {
                    at.push('.');
                }
                at.push_str(k);
                walk(x, at, f);
                at.truncate(len);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_detector_knows_nothing_of_the_old_checks() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load_with(dir.path(), dir.path(), true).unwrap();
        let guard = |detector| Guard::new(Policy::with_detector(&config, detector).unwrap(), dir.path(), true);
        let inspected = |detector| {
            let g = guard(detector);
            let mut b = g.batch();
            b.file(b"a.txt", b"a line\n");
            b.done("test").unwrap();
            g.flush();
            g.stats().contents_inspected
        };
        assert_eq!((inspected(DETECTOR_VERSION), inspected(DETECTOR_VERSION)), (1, 0));
        assert_eq!((inspected(DETECTOR_VERSION + 1), inspected(DETECTOR_VERSION + 1)), (1, 0));
        // a file of checks put in the place of another version's is not taken for it
        let g = [guard(DETECTOR_VERSION), guard(DETECTOR_VERSION + 1)].map(|g| g.cache.unwrap());
        assert_ne!(g[0], g[1]);
        std::fs::copy(&g[0], &g[1]).unwrap();
        assert_eq!(inspected(DETECTOR_VERSION + 1), 1);
    }
}

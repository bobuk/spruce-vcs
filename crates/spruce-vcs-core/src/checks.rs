//! Results of the checks of a task: which command or CI job looked at which commit, and what it found.
//!
//! They are kept in `checks.toml`, next to the review in the task's metadata commit, and only ever appended: the last
//! recorded result of a name at a commit is the one that counts, the earlier ones stay as history. A result belongs to
//! one task and one full commit id. `[merge] required_checks` names those a landing needs (see `policy.rs`).
//!
//! Spruce never decides by itself that something was checked, and runs nothing for a landing: `spruce run --check`
//! records the exit status of a command, `spruce check record` and [`Repo::record_check`] what a caller says. The actor
//! is whoever recorded it by their own word (git's `user.name`): a record, not a proof.
//!
//! What is stored was redacted first (the rules of the journal and `journal.redact_patterns`). A result is a summary:
//! the output of a check is stored only when the caller gives it, in this clone
//! (`<common dir>/spruce/check-output/<id>`), never in a ref: it is published nowhere, and the shared record does not
//! say that there is some. Public copies of records have no checks at all (see `record_public.rs`).

use crate::error::{Error, GENERAL, INTEGRITY, Result, USAGE};
use crate::git::Git;
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::redact::{MASK, Redactor};
use crate::repo::{RefUpdate, Repo};
use crate::util::{now, one_line, rand_hex, sh_quote, short};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The file in a task's metadata commit.
pub const FILE: &str = "checks.toml";
const FORMAT: u32 = 1;

/// The longest name of a check, in characters.
pub const MAX_NAME: usize = 100;
/// The longest link that is stored, in bytes.
const MAX_LINK: usize = 2048;
/// How much of an output is kept: its end, where commands say what went wrong.
pub const MAX_OUTPUT: usize = 16 * 1024;
const TRIES: u32 = 10;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failure,
}

impl Outcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Success => "success",
            Outcome::Failure => "failure",
        }
    }
}

/// A result to record; everything but the name and the outcome has a default.
#[derive(Clone, Debug)]
pub struct NewCheck {
    pub name: String,
    pub outcome: Outcome,
    /// Default: the task checked out here.
    pub task: Option<String>,
    /// A revision; its full commit id is what is recorded. Default: `HEAD`.
    pub commit: Option<String>,
    /// When the check ended, RFC 3339. Default: now.
    pub completed_at: Option<String>,
    /// Where more can be read (`http` or `https`). Stored without credentials and secrets, and shared with the result.
    pub link: Option<String>,
    /// What the check printed. Stays in this clone, redacted, at most its last [`MAX_OUTPUT`] bytes.
    pub output: Option<String>,
}

impl NewCheck {
    pub fn new(name: impl Into<String>, outcome: Outcome) -> NewCheck {
        let name = name.into();
        NewCheck { name, outcome, task: None, commit: None, completed_at: None, link: None, output: None }
    }
}

/// A recorded result.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Check {
    pub id: String,
    pub task: String,
    /// The full id of the commit that was checked.
    pub commit: String,
    pub name: String,
    pub outcome: Outcome,
    /// When the check ended.
    pub time: String,
    /// Who recorded it.
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The output this clone has of it. Not part of the record: whatever is written into one leaves it out.
    #[serde(skip)]
    pub output: Option<String>,
}

impl Check {
    pub fn passed(&self) -> bool {
        self.outcome == Outcome::Success
    }

    /// As the JSON output has it: `output` only where this clone has some.
    pub fn json(&self) -> Value {
        let mut v = json!({ "id": self.id, "task": self.task, "commit": self.commit, "name": self.name,
                            "outcome": self.outcome.as_str(), "time": self.time, "actor": self.actor,
                            "link": self.link });
        if let Some(o) = &self.output {
            v["output"] = json!(o);
        }
        v
    }

    /// `test: success at 0123456789, <time> by <actor>  <link>`.
    pub fn human(&self) -> String {
        let link = self.link.as_deref().map(|l| format!("  {}", plain(l))).unwrap_or_default();
        format!(
            "{}: {} at {}, {} by {}{link}",
            plain(&self.name),
            self.outcome.as_str(),
            plain(short(&self.commit)),
            plain(&self.time),
            plain(&self.actor)
        )
    }
}

/// Records come from others too: nothing in them may talk to the terminal.
fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

#[derive(Serialize, Deserialize, Default, Debug)]
struct Record {
    #[serde(default)]
    format: u32,
    #[serde(default, rename = "check")]
    checks: Vec<Check>,
}

// ---------- reading ----------

fn parse(commit: &str, bytes: Option<&[u8]>) -> Result<Vec<Check>> {
    let Some(bytes) = bytes else { return Ok(vec![]) };
    let bad = || Error::new(INTEGRITY, "bad_checks", format!("{FILE} in {} cannot be read", short(commit)));
    let text = std::str::from_utf8(bytes).map_err(|_| bad())?;
    // the format first: a later one may have values this version has no words for
    let format = toml::from_str::<toml::Table>(text).map_err(|_| bad())?;
    let format = format.get("format").and_then(|f| f.as_integer()).and_then(|f| u32::try_from(f).ok());
    crate::util::check_format("the record of checks", short(commit), format.unwrap_or_default(), FORMAT)?;
    Ok(toml::from_str::<Record>(text).map_err(|_| bad())?.checks)
}

/// All results in the metadata commit `commit`, oldest first.
pub(crate) fn read_at(git: &Git, commit: &str) -> Result<Vec<Check>> {
    let found = git.read_many(&[format!("{commit}:{FILE}")])?;
    parse(commit, found.first().and_then(|b| b.as_deref()))
}

/// The last result of each name at `head`, by name.
fn current<'a>(all: &'a [Check], task: &str, head: &str) -> BTreeMap<&'a str, &'a Check> {
    let mut last = BTreeMap::new();
    for c in all.iter().filter(|c| c.task == task && c.commit == head) {
        last.insert(c.name.as_str(), c);
    }
    last
}

/// What a landing of `task` at `head` lacks: required names without a result there, and those whose last one failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lack {
    pub missing: Vec<String>,
    pub failed: Vec<Check>,
    /// The last results, at other commits, of the missing ones.
    pub stale: Vec<Check>,
}

pub(crate) fn lack(all: &[Check], task: &str, head: &str, required: &[String]) -> Lack {
    let now = current(all, task, head);
    let mut l = Lack::default();
    for name in required {
        match now.get(name.as_str()) {
            Some(c) if c.passed() => {}
            Some(c) => l.failed.push((*c).clone()),
            None => {
                l.missing.push(name.clone());
                l.stale.extend(all.iter().rev().find(|c| c.task == task && &c.name == name).cloned());
            }
        }
    }
    l
}

/// Where the checks of a task stand at one commit, for what is shown.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Checks {
    /// The commit they are looked at for.
    pub head: String,
    /// What a landing needs (`[merge] required_checks`); empty for a task that is not open.
    pub required: Vec<String>,
    /// The last result of each name at `head`, by name.
    pub current: Vec<Check>,
    /// Required names without a result at `head`.
    pub missing: Vec<String>,
    /// Required names whose last result at `head` is a failure.
    pub failed: Vec<String>,
    /// The last result of each name that has some, but none at `head`.
    pub stale: Vec<Check>,
    /// Every result of the task, newest first.
    pub history: Vec<Check>,
    /// The record cannot be read: nothing in it counts.
    pub error: Option<String>,
}

impl Checks {
    fn of(m: &BranchMeta, head: &str, required: &[String], read: Result<Vec<Check>>) -> Checks {
        let (all, error) = match read {
            Ok(all) => (all, None),
            Err(e) => (vec![], Some(e.message.clone())),
        };
        let required: Vec<String> = if m.status == Status::Open { required.to_vec() } else { vec![] };
        let now = current(&all, &m.name, head);
        let lack = lack(&all, &m.name, head, &required);
        let mut old: BTreeMap<&str, &Check> = BTreeMap::new();
        for c in all.iter().filter(|c| c.task == m.name && !now.contains_key(c.name.as_str())) {
            old.insert(&c.name, c);
        }
        Checks {
            head: head.to_string(),
            current: now.into_values().cloned().collect(),
            missing: lack.missing,
            failed: lack.failed.into_iter().map(|c| c.name).collect(),
            stale: old.into_values().cloned().collect(),
            history: all.iter().rev().filter(|c| c.task == m.name).cloned().collect(),
            required,
            error,
        }
    }

    /// There is nothing to say.
    pub fn is_empty(&self) -> bool {
        self.required.is_empty() && self.history.is_empty() && self.error.is_none()
    }

    /// With `history`, or (in lists) without.
    pub fn json(&self, history: bool) -> Value {
        let list = |l: &[Check]| l.iter().map(Check::json).collect::<Vec<_>>();
        let mut v = json!({ "head": self.head, "required": self.required, "current": list(&self.current),
                            "missing": self.missing, "failed": self.failed, "stale": list(&self.stale),
                            "error": self.error });
        if history {
            v["history"] = json!(list(&self.history));
        }
        v
    }

    /// For one line of a list: `checks: lint ok, test failed; missing e2e`. `None`: nothing to say.
    pub fn summary(&self) -> Option<String> {
        if self.error.is_some() {
            return Some("checks: unreadable".into());
        }
        let results: Vec<String> = self
            .current
            .iter()
            .map(|c| format!("{} {}", plain(&c.name), if c.passed() { "ok" } else { "failed" }))
            .collect();
        let stale = self.stale.iter().filter(|c| !self.missing.contains(&c.name));
        let stale: Vec<String> = stale.map(|c| plain(&c.name)).collect();
        let named = |what: &str, names: String| (!names.is_empty()).then(|| format!("{what}{names}"));
        let parts = [
            named("", results.join(", ")),
            named("missing ", self.missing.join(", ")),
            named("stale ", stale.join(", ")),
        ];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        (!parts.is_empty()).then(|| format!("checks: {}", parts.join("; ")))
    }

    /// Lines for `spruce status`.
    pub fn lines(&self) -> Vec<String> {
        const SHOWN: usize = 10;
        if self.is_empty() {
            return vec![];
        }
        let mut out = vec![format!("checks at {}:", plain(short(&self.head)))];
        if let Some(e) = &self.error {
            out.push(format!("  {e}: no result counts"));
        }
        let need = |n: &String| if self.required.contains(n) { " (required)" } else { "" };
        out.extend(self.current.iter().map(|c| format!("  {}{}", c.human(), need(&c.name))));
        out.extend(self.missing.iter().map(|n| format!("  {n}: missing (required)")));
        out.extend(self.stale.iter().map(|c| format!("  stale, of another commit: {}", c.human())));
        let shown = |c: &&Check| self.current.iter().chain(&self.stale).any(|s| s.id == c.id);
        let earlier: Vec<&Check> = self.history.iter().filter(|c| !shown(c)).collect();
        if !earlier.is_empty() {
            out.push("  earlier results:".into());
            out.extend(earlier.iter().take(SHOWN).map(|c| format!("    {}", c.human())));
            if earlier.len() > SHOWN {
                out.push(format!("    and {} more (--json has them all)", earlier.len() - SHOWN));
            }
        }
        out
    }
}

/// The checks of `m` at `head`, by its metadata commit; with the outputs this clone has.
pub fn of_task(repo: &Repo, m: &BranchMeta, commit: &str, head: &str) -> Checks {
    let required = crate::policy::required_checks(repo, repo.main_head().as_deref());
    let mut all = read_at(&repo.git, commit);
    if let Ok(all) = &mut all {
        for c in all {
            c.output = output(repo, &c.id);
        }
    }
    Checks::of(m, head, &required, all)
}

/// [`of_task`] for many tasks at once (`(task, its metadata commit)`), each at its published head; without outputs.
pub fn of_tasks(repo: &Repo, tasks: &[(&BranchMeta, &str)]) -> Vec<Checks> {
    let required = crate::policy::required_checks(repo, repo.main_head().as_deref());
    let specs: Vec<String> = tasks.iter().map(|(_, c)| format!("{c}:{FILE}")).collect();
    let read = repo.git.read_many(&specs);
    let of = |(i, (m, commit)): (usize, &(&BranchMeta, &str))| {
        let found = match &read {
            Ok(found) => parse(commit, found.get(i).and_then(|b| b.as_deref())),
            Err(e) => Err(e.clone()),
        };
        Checks::of(m, &crate::review::head_of(repo, m), &required, found)
    };
    tasks.iter().enumerate().map(of).collect()
}

/// The command that brings a result of `name`, for the branch `task`.
pub(crate) fn remedy(name: &str, task: &str) -> String {
    format!("spruce run --check {} -- <command>   # on {task}", sh_quote(name))
}

// ---------- names ----------

/// `name` as it is stored: one line of printable text. `what` says in the error where it is from.
pub(crate) fn check_name(name: &str) -> std::result::Result<String, String> {
    let n = name.trim();
    // (characters that show as nothing, or turn the text around, make two names look the same)
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    match n {
        "" => Err("is empty".into()),
        _ if n.chars().count() > MAX_NAME => Err(format!("is longer than {MAX_NAME} characters")),
        _ if n.chars().any(hidden) => Err("must be one line of printable text".into()),
        _ if n.starts_with('-') => Err("must not start with '-'".into()),
        _ => Ok(n.to_string()),
    }
}

/// The name of a new result. One that the redactor would change is refused, not masked: two secrets masked alike would
/// be one name, and a result of the one would count for the other.
fn name_of(repo: &Repo, red: &Redactor, name: &str) -> Result<String> {
    let bad = |what: &str| Error::new(USAGE, "bad_check_name", format!("the name of a check {what}"));
    let n = check_name(name).map_err(|e| bad(&e))?;
    repo.safe_values("check", &[&n], || Ok(vec![format!("{FILE}#check.name")]))?;
    if red.redact(&n) != n {
        return Err(bad("has something in it that is redacted (a secret, or a match of journal.redact_patterns)"));
    }
    Ok(n)
}

/// The task and the name are ones `record_check` takes: for a program that runs the check first. They come back as they
/// will be recorded; `task`: default, the one checked out here.
pub fn precheck(repo: &Repo, task: Option<&str>, name: &str) -> Result<(String, String)> {
    let name = name_of(repo, &redactor(repo)?, name)?;
    let task = match task {
        Some(t) => t.to_string(),
        None => repo.require_branch()?,
    };
    if meta::read(&repo.git, &task)?.is_none() {
        // one that someone else has just published
        repo.fetch_soft()?;
    }
    match meta::read(&repo.git, &task)? {
        Some(_) => Ok((task, name)),
        None => Err(meta::not_found(&task)),
    }
}

// ---------- links ----------

/// Parameters whose values let someone in, whatever they look like.
fn is_key(param: &str) -> bool {
    const PARTS: [&str; 14] = [
        "token", "secret", "passw", "pwd", "auth", "sig", "key", "cred", "session", "jwt", "code", "cookie", "ticket",
        "otp",
    ];
    let p = param.to_ascii_lowercase();
    PARTS.iter().any(|k| p.contains(k))
}

/// `a=1&token=x;y&b=2` → `a=1&token=[REDACTED]&b=2`: all up to the next `&` may belong to the value.
fn without_keys(params: &str) -> String {
    let one = |p: &str| {
        let mut kept: Vec<String> = vec![];
        for part in p.split(';') {
            match part.split_once('=') {
                Some((k, v)) if !v.is_empty() && is_key(&decoded(k)) => {
                    kept.push(format!("{k}={MASK}"));
                    break;
                }
                _ => kept.push(part.to_string()),
            }
        }
        kept.join(";")
    };
    params.split('&').map(one).collect::<Vec<_>>().join("&")
}

/// `s` without percent-encoding, however often it was encoded (it gets shorter each time).
fn decoded(s: &str) -> String {
    let mut s = s.to_string();
    loop {
        let d = crate::journal_dest::percent_decode(&s);
        if d == s {
            return s;
        }
        s = d;
    }
}

/// `http://` or `https://`, and what follows it.
fn split_scheme(link: &str) -> Option<(&'static str, &str)> {
    ["https://", "http://"].into_iter().find_map(|s| {
        let head = link.get(..s.len())?;
        head.eq_ignore_ascii_case(s).then(|| (s, &link[s.len()..]))
    })
}

fn has_host(authority: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || ".-_:[]".contains(c);
    authority.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[') && authority.chars().all(ok)
}

/// Nothing that ends an address in a text, an attribute or a terminal.
fn is_address(link: &str) -> bool {
    link.len() <= MAX_LINK && link.chars().all(|c| c.is_ascii_graphic() && !"\"'<>`\\{}|^".contains(c))
}

/// `link` as it is stored: `http` or `https`, no user or password, no secret in it.
fn link_of(red: &Redactor, link: &str) -> Result<String> {
    let bad = |what: &str| Error::new(USAGE, "bad_link", format!("the link of a check {what}"));
    let link = link.trim();
    if !is_address(link) {
        return Err(bad(&format!("must be an address without spaces and quotes, at most {MAX_LINK} bytes")));
    }
    let (scheme, rest) = split_scheme(link).ok_or_else(|| bad("must start with http:// or https://"))?;
    let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or_default();
    if !has_host(host) {
        return Err(bad("names no host"));
    }
    let (tail, fragment) = tail.split_once('#').map_or((tail, None), |(t, f)| (t, Some(f)));
    let (path, query) = tail.split_once('?').map_or((tail, None), |(p, q)| (p, Some(q)));
    // (`/page;jsessionid=...`: what follows the first `;` of a path is parameters too)
    let (path, matrix) = path.split_once(';').map_or((path, None), |(p, m)| (p, Some(m)));
    let part = |mark: &str, p: Option<&str>| p.map(|p| format!("{mark}{}", without_keys(p))).unwrap_or_default();
    let tail = format!("{path}{}{}{}", part(";", matrix), part("?", query), part("#", fragment));
    let whole = red.redact(&format!("{scheme}{host}{tail}"));
    let read = decoded(&whole);
    if red.redact(&read) == read {
        return Ok(whole);
    }
    // a secret that only shows when it is decoded: where in the address it is cannot be told
    let less = format!("{scheme}{host}/{MASK}");
    Ok(if red.redact(&less) == less { less } else { MASK.to_string() })
}

/// The link, when a page may make a real one of it: records come from others too, whatever wrote them.
pub fn href(link: &str) -> Option<&str> {
    let (_, rest) = split_scheme(link)?;
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    (is_address(link) && has_host(authority) && !link.contains(MASK)).then_some(link)
}

// ---------- output, in this clone only ----------

fn output_file(repo: &Repo, id: &str) -> Option<PathBuf> {
    // an id of another clone's record is a name of a file here
    let plain = id.strip_prefix("c-").is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()));
    plain.then(|| repo.common_dir.join("spruce/check-output").join(id))
}

/// The output this clone has of the result `id`.
fn output(repo: &Repo, id: &str) -> Option<String> {
    std::fs::read_to_string(output_file(repo, id)?).ok()
}

/// Redacted as a whole first, then cut: a secret on the cut would no longer look like one.
fn output_of(red: &Redactor, text: &str) -> String {
    let text = red.redact(text);
    let mut at = text.len().saturating_sub(MAX_OUTPUT);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    match at {
        0 => text,
        n => format!("[{n} bytes before this are left out]\n{}", &text[n..]),
    }
}

fn keep_output(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let failed = |e: std::io::Error| {
        Error::new(GENERAL, "check_output", format!("the output of the check cannot be stored: {e}"))
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(failed)?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).map_err(failed)?;
    f.write_all(text.as_bytes()).inspect_err(|_| drop(std::fs::remove_file(path))).map_err(failed)
}

// ---------- recording ----------

fn redactor(repo: &Repo) -> Result<Redactor> {
    Redactor::new(&repo.config.journal.redact_patterns)
}

/// RFC 3339, as every other time in the records: UTC, whole seconds.
fn time_of(at: Option<&str>) -> Result<String> {
    let Some(at) = at else { return Ok(now()) };
    chrono::DateTime::parse_from_rfc3339(at.trim())
        .map(|t| t.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .map_err(|_| Error::new(USAGE, "bad_time", "the time of a check must be RFC 3339, e.g. 2026-01-31T12:00:00Z"))
}

/// What [`Repo::record_check`] did.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Recorded {
    pub check: Check,
    /// The result went to the project's remote, where others who can read it see it. `false`: it is in this clone only
    /// (records are local, there is no remote, or it is not known to be private).
    pub shared: bool,
}

impl Recorded {
    pub fn json(&self) -> Value {
        let mut v = self.check.json();
        v["shared"] = json!(self.shared);
        v
    }

    pub fn human(&self) -> String {
        let only = if self.shared { "" } else { "\nonly this clone has the result" };
        format!("recorded {} of {}{only}", self.check.human(), plain(&self.check.task))
    }
}

impl Repo {
    /// Record the result of a check of a task at a commit: `spruce check record`, for CI and other programs. Nothing is
    /// run and nothing is asked of who calls. Results are appended: a retry is another call, and the last one counts.
    /// The task may be landed or closed already.
    ///
    /// Errors: `unknown_branch`, `unknown_commit` (this clone does not have it), `bad_check_name`, `bad_link`,
    /// `bad_time`; and those of [`Repo::push`]: the record goes to the remote like a review does.
    pub fn record_check(&self, new: &NewCheck) -> Result<Recorded> {
        let red = redactor(self)?;
        let name = name_of(self, &red, &new.name)?;
        // safe mode looks at what was given, before anything is masked
        let link = new.link.as_deref().map(str::trim).filter(|l| !l.is_empty());
        if let Some(l) = link {
            self.safe_values("check", &[l], || Ok(vec![format!("{FILE}#check.link")]))?;
        }
        let output = new.output.as_deref().filter(|o| !o.trim().is_empty());
        if let Some(o) = output {
            self.safe_texts("check", &[("check-output", o)])?;
        }
        let link = link.map(|l| link_of(&red, l)).transpose()?;
        let time = time_of(new.completed_at.as_deref())?;
        let task = match &new.task {
            Some(t) => t.clone(),
            None => self.require_branch()?,
        };
        let rev = new.commit.as_deref().unwrap_or("HEAD");
        let actor = one_line(&red.redact(&self.user()), 200);
        let mut check = Check {
            id: format!("c-{}", rand_hex(12)),
            task,
            commit: String::new(),
            name,
            outcome: new.outcome,
            time,
            actor,
            link,
            output: output.map(|o| output_of(&red, o)),
        };
        let _publication = self.publication();
        // a task or a commit someone else has just published
        let find = || crate::ops::throwaway::resolve(self, rev);
        if meta::read(&self.git, &check.task)?.is_none() || find().is_err() {
            self.fetch()?;
        }
        if meta::read(&self.git, &check.task)?.is_none() {
            return Err(meta::not_found(&check.task));
        }
        check.commit = find()?;
        let args = [
            "record".to_string(),
            check.task.clone(),
            check.commit.clone(),
            check.name.clone(),
            check.outcome.as_str().into(),
        ];
        let kept = match (&check.output, output_file(self, &check.id)) {
            (Some(text), Some(path)) => {
                keep_output(&path, text)?;
                Some(path)
            }
            _ => None,
        };
        match self.op_noted("check", &args, || append(self, &check)) {
            Ok(()) => Ok(Recorded { shared: shared(self, &check.task), check }),
            Err(e) => {
                if let Some(path) = kept {
                    let _ = std::fs::remove_file(path);
                }
                Err(e)
            }
        }
    }

    /// Every result of `task`, oldest first, with the outputs this clone has. As this clone knows them: no fetch.
    pub fn checks(&self, task: &str) -> Result<Vec<Check>> {
        let (m, commit) = meta::read(&self.git, task)?.ok_or_else(|| meta::not_found(task))?;
        let mut all = read_at(&self.git, &commit)?;
        all.retain(|c| c.task == m.name);
        for c in &mut all {
            c.output = output(self, &c.id);
        }
        Ok(all)
    }
}

/// The record of `task` is on the remote as it is here.
fn shared(repo: &Repo, task: &str) -> bool {
    if repo.local_records() || !repo.has_remote() || !repo.destination().is_private() {
        return false;
    }
    let r = meta_ref(task);
    repo.records_left()
        .is_ok_and(|u| !u.pending.contains(&r) && !u.held.contains(&r) && !u.conflicts.iter().any(|c| c.name == r))
}

fn append(repo: &Repo, check: &Check) -> Result<()> {
    let event = format!("check {}: {}", check.outcome.as_str(), check.name);
    let attempt = || {
        repo.fetch_branch(&check.task)?;
        let (m, old) = meta::read(&repo.git, &check.task)?.ok_or_else(|| meta::not_found(&check.task))?;
        // one that cannot be read is not written over: its history would be gone
        let mut checks = read_at(&repo.git, &old)?;
        // (a push whose answer was lost)
        if checks.iter().any(|c| c.id == check.id) {
            return Ok(());
        }
        checks.push(check.clone());
        let record = toml::to_string(&Record { format: FORMAT, checks })?;
        repo.check_record(FILE, record.as_bytes(), &event)?;
        let blob = repo.git.hash_blob(record.as_bytes())?;
        let parents = [old.clone(), m.head.clone()];
        let new = meta::write_with(&repo.git, &m, &parents, &event, &[(FILE.into(), blob)])?;
        repo.push(&[RefUpdate { src: Some(new), dst: meta_ref(&check.task), expect: Some(old) }])
    };
    let mut n = 0;
    loop {
        match repo.holding(attempt) {
            Err(e) if e.slug == "remote_moved" && n + 1 < TRIES => n += 1,
            done => return done,
        }
        // not all at the same moment again
        let jitter = u64::from_str_radix(&rand_hex(4), 16).unwrap_or(0) % 40;
        std::thread::sleep(std::time::Duration::from_millis(u64::from(n) * 10 + jitter));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(s: &str) -> String {
        link_of(&Redactor::new(&["corp-[0-9]+".into()]).unwrap(), s).unwrap()
    }

    #[test]
    fn links_lose_credentials() {
        assert_eq!(link("https://ci.example/runs/7?attempt=2#step"), "https://ci.example/runs/7?attempt=2#step");
        assert_eq!(link("HTTPS://me:hunter2@ci.example/7"), "https://ci.example/7");
        assert_eq!(
            link("https://ci.example/7?a=1&X-Sig=abc&b=2"),
            format!("https://ci.example/7?a=1&X-Sig={MASK}&b=2")
        );
        assert_eq!(link("https://ci.example/7#access_token=abc"), format!("https://ci.example/7#access_token={MASK}"));
        assert_eq!(
            link("https://ci.example/7?acc%65ss_t%6fken=abc"),
            format!("https://ci.example/7?acc%65ss_t%6fken={MASK}")
        );
        assert_eq!(link("https://ci.example/corp-12/7"), format!("https://ci.example/{MASK}/7"));
        // all that may belong to a value
        assert_eq!(link("https://ci.example/7?sig=ab;c=d?e&b=2"), format!("https://ci.example/7?sig={MASK}&b=2"));
        assert_eq!(link("https://ci.example/7?b=2;token=abc"), format!("https://ci.example/7?b=2;token={MASK}"));
        assert_eq!(
            link("https://ci.example/7;jsessionid=1A?b=2"),
            format!("https://ci.example/7;jsessionid={MASK}?b=2")
        );
        // seen only when decoded, once or twice
        assert_eq!(link("https://ci.example/c%6frp-12/7"), format!("https://ci.example/{MASK}"));
        assert_eq!(link("https://ci.example/c%256frp-12/7"), format!("https://ci.example/{MASK}"));
        assert_eq!(link("https://corp-1.example/7"), format!("https://{MASK}.example/7"));
    }

    #[test]
    fn links_that_are_none() {
        let red = Redactor::new(&[]).unwrap();
        for bad in
            ["javascript:alert(1)", "ftp://a/b", "//a/b", "https://", "https:///x", "https://a/\"onx=", "https://a b"]
        {
            assert_eq!(link_of(&red, bad).unwrap_err().slug, "bad_link", "{bad}");
            assert_eq!(href(bad), None, "{bad}");
        }
        assert_eq!(href("https://me@evil.example/"), None);
        assert_eq!(href(&format!("https://a.example/{MASK}")), None);
        assert_eq!(href("https://a.example:8080/x?y=1"), Some("https://a.example:8080/x?y=1"));
    }

    #[test]
    fn names() {
        assert_eq!(check_name(" unit tests ").unwrap(), "unit tests");
        for bad in ["", "  ", "a\nb", "a\u{1b}[31m", "--help", "a\u{200b}b", &"x".repeat(MAX_NAME + 1)] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn output_keeps_its_end() {
        let red = Redactor::new(&["sentinel-[a-z]+".into()]).unwrap();
        let text = format!("{}sentinel-abc\n{}", "é".repeat(MAX_OUTPUT), "x".repeat(MAX_OUTPUT - 4));
        let kept = output_of(&red, &text);
        assert!(!kept.contains("sentinel") && !kept.contains("abc"), "{}", &kept[..80]);
        assert!(kept.starts_with('[') && kept.ends_with('x') && kept.len() < MAX_OUTPUT + 100);
        assert_eq!(output_of(&red, "short"), "short");
    }

    #[test]
    fn a_later_format_is_not_read() {
        let e = parse("0123456789ab", Some(b"format = 2\n[[check]]\noutcome = \"skipped\"\n")).unwrap_err();
        assert_eq!(e.slug, "newer_format");
        assert_eq!(parse("0123456789ab", Some(b"format = [")).unwrap_err().slug, "bad_checks");
        assert!(parse("0123456789ab", None).unwrap().is_empty());
    }
}

//! Path owners: `.spruce/owners` on main names who must approve changes of which files before they land.
//!
//! ```text
//! # the last matching line wins, as in CODEOWNERS
//! *                 @lead
//! include .github/CODEOWNERS                 # its lines stand here
//! /payments/        Ann Smith <ann@example.com> bob@example.com @cid approvals=2
//! /payments/docs/                            # no owners: not protected
//! ```
//!
//! The file is read from the commit of main a landing goes onto, so a branch that changes it does not land by its own
//! rules. An approval counts for a path when the file (its mode and content, or its removal) that lands is a change the
//! approved commit made too: what else the branch changed since does not matter, another result of the merge does.
//! `policy.rs` asks this of every landing, `landing.rs` of what has landed, by the reviews the landing went by.
//!
//! What cannot be told stops the landing: a line that is not understood, a review whose commit is gone.

use crate::error::{Error, GENERAL, Result};
use crate::git::Git;
use crate::review::{self, Own, Reviewer, Verdict};
use crate::util::short;
use regex::bytes::Regex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// The rules, in the tree of main.
pub const PATH: &str = ".spruce/owners";
/// What `include` may name. By itself it protects nothing in spruce.
pub const CODEOWNERS: &str = ".github/CODEOWNERS";

/// A line that cannot be used; no rule counts then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.message)
    }
}

impl std::error::Error for RuleError {}

#[derive(Clone, Debug)]
enum Owner {
    /// `@login`: the author of a review synced from GitHub.
    Login(String),
    /// Whoever has this address in git.
    Email(String),
    /// `Name <email>`, both as git has them.
    Identity(String, String),
}

impl Owner {
    /// One person has one: two spellings of an owner do not make two approvals possible.
    fn key(&self) -> String {
        match self {
            Owner::Login(l) => Reviewer::login_key(l),
            Owner::Email(e) | Owner::Identity(_, e) => e.to_lowercase(),
        }
    }

    fn is(&self, r: &Reviewer) -> bool {
        match self {
            Owner::Login(l) => r.login.as_ref().is_some_and(|x| x.eq_ignore_ascii_case(l)),
            Owner::Email(e) => r.email.as_ref() == Some(e),
            Owner::Identity(n, e) => r.name == *n && r.email.as_ref() == Some(e),
        }
    }
}

impl std::fmt::Display for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Owner::Login(l) => write!(f, "@{l}"),
            Owner::Email(e) => f.write_str(e),
            Owner::Identity(n, e) => write!(f, "{n} <{e}>"),
        }
    }
}

#[derive(Clone, Debug)]
struct Rule {
    file: &'static str,
    line: usize,
    pattern: String,
    matcher: Regex,
    owners: Vec<Owner>,
    approvals: u64,
}

/// The rules of one version of the file, includes expanded.
#[derive(Clone, Debug, Default)]
pub struct Rules(Vec<Rule>);

impl Rules {
    /// Parse `.spruce/owners`; `codeowners`: `.github/CODEOWNERS` of the same tree, when it has one.
    pub fn parse(text: &str, codeowners: Option<&str>) -> std::result::Result<Rules, RuleError> {
        let mut rules = vec![];
        for (i, line) in text.split('\n').enumerate() {
            let bad = |message: String| RuleError { file: PATH.into(), line: i + 1, message };
            let words = words(line);
            // `include @ann` is about files called `include`
            if words.first() == Some(&"include") && !words.get(1).is_some_and(|w| w.contains('@')) {
                if words[1..] != [CODEOWNERS] {
                    return Err(bad(format!(
                        "only `include {CODEOWNERS}` can be included (a path called include: `/include`)"
                    )));
                }
                let text = codeowners.ok_or_else(|| bad(format!("{CODEOWNERS} is not a file on main")))?;
                for (i, line) in text.split('\n').enumerate() {
                    rules.extend(rule(line, CODEOWNERS, i + 1)?);
                }
            } else {
                rules.extend(rule(line, PATH, i + 1)?);
            }
        }
        Ok(Rules(rules))
    }

    /// The rule a path is protected by: the last one that matches, unless it names nobody. `path` ends with `/` for a
    /// submodule.
    fn of(&self, path: &[u8]) -> Option<&Rule> {
        self.0.iter().rev().find(|r| r.matcher.is_match(path)).filter(|r| !r.owners.is_empty())
    }

    /// Who owns `path` (`/`-separated, from the root) and how many of them must approve; `None`: not protected.
    pub fn owners_of(&self, path: &str) -> Option<(Vec<String>, u64)> {
        self.of(path.as_bytes()).map(|r| (r.owners.iter().map(Owner::to_string).collect(), r.approvals))
    }
}

/// The words of a line up to its comment; `\ ` does not end one.
fn words(line: &str) -> Vec<&str> {
    let mut found = vec![];
    let mut start = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        let space = c.is_ascii_whitespace() && !(escaped && c == ' ');
        escaped = c == '\\' && !escaped;
        match start {
            None if c == '#' => return found,
            None if !space => start = Some(i),
            Some(s) if space => {
                found.push(&line[s..i]);
                start = None;
            }
            _ => {}
        }
    }
    found.extend(start.map(|s| &line[s..]));
    found
}

fn rule(line: &str, file: &'static str, number: usize) -> std::result::Result<Option<Rule>, RuleError> {
    let bad = |message: String| RuleError { file: file.into(), line: number, message };
    let words = words(line);
    let Some((pattern, rest)) = words.split_first() else { return Ok(None) };
    let matcher = matcher(pattern).map_err(bad)?;
    let (mut owners, mut name, mut approvals) = (vec![], vec![], None);
    for w in rest {
        if let Some(n) = w.strip_prefix("approvals=").filter(|_| file == PATH) {
            let n = Some(n).filter(|n| n.bytes().all(|b| b.is_ascii_digit())).and_then(|n| n.parse::<u64>().ok());
            let n = n.filter(|n| *n > 0).ok_or_else(|| bad(format!("{w}: a whole number above 0 is needed")))?;
            if approvals.replace(n).is_some() {
                return Err(bad("approvals= is given twice".into()));
            }
        } else if let Some(email) = w.strip_prefix('<').and_then(|w| w.strip_suffix('>')) {
            if name.is_empty() || !is_email(email) || file != PATH {
                return Err(bad(format!("{w} is not an owner")));
            }
            owners.push(Owner::Identity(name.join(" "), email.into()));
            name.clear();
        } else if !w.contains('@') {
            name.push(*w);
        } else if !name.is_empty() {
            break;
        } else if let Some(login) = w.strip_prefix('@') {
            if login.contains('/') {
                return Err(bad(format!("{w} is a team, and spruce does not look up who is in it: name its members")));
            }
            if login.is_empty() || !login.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) {
                return Err(bad(format!("{w} is not a GitHub login")));
            }
            owners.push(Owner::Login(login.into()));
        } else if is_email(w) {
            owners.push(Owner::Email(w.to_string()));
        } else {
            return Err(bad(format!("{w} is not an owner")));
        }
    }
    if !name.is_empty() {
        let kinds =
            if file == PATH { "@login, an email address or Name <email>" } else { "@login or an email address" };
        return Err(bad(format!("{} is not an owner ({kinds})", name.join(" "))));
    }
    let distinct = owners.iter().map(Owner::key).collect::<HashSet<_>>().len() as u64;
    if approvals.is_some_and(|n| n > distinct) {
        return Err(bad(format!("approvals={} of {distinct} different owner(s)", approvals.unwrap_or_default())));
    }
    let approvals = approvals.unwrap_or(1);
    Ok(Some(Rule { file, line: number, pattern: pattern.to_string(), matcher, owners, approvals }))
}

fn is_email(s: &str) -> bool {
    let odd = |c: char| c.is_control() || "<>()[],;:\"\\".contains(c);
    s.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@')) && !s.contains(odd)
}

/// What a CODEOWNERS pattern matches: a slash at its start or inside ties it to the root, else it is for any folder; it
/// takes in everything below what it matches, but for one that ends with `/*`.
fn matcher(pattern: &str) -> std::result::Result<Regex, String> {
    let plain = pattern.replace("\\ ", " ");
    if plain.starts_with('!') {
        return Err(format!("{pattern}: `!` is not supported (a later line without owners takes files out)"));
    }
    if let Some(c) = plain.chars().find(|c| "[]\\".contains(*c) || c.is_control()) {
        return Err(format!("{pattern}: {c:?} is not supported in a pattern"));
    }
    let (inside, body) = match plain.strip_suffix('/') {
        Some(b) => (true, b),
        None => (false, plain.as_str()),
    };
    let (rooted, body) = match body.strip_prefix('/') {
        Some(b) => (true, b),
        None => (body.contains('/'), body),
    };
    let mut parts: Vec<&str> = body.split('/').collect();
    if parts.iter().any(|p| ["", ".", ".."].contains(p)) {
        return Err(format!("{pattern}: not a path from the root of the repository"));
    }
    // (a submodule comes with a slash after it)
    let end = match (parts.last(), inside) {
        (Some(&"**"), false) => {
            parts.pop();
            "(?s-u:.+)"
        }
        (Some(&"**"), true) => {
            parts.push("*");
            "/(?s-u:.*)"
        }
        (_, true) => "/(?s-u:.*)",
        (Some(&"*"), false) if rooted => "/?",
        _ => "(?s-u:/.*)?",
    };
    let mut re = String::from(r"\A");
    if !rooted {
        re.push_str("(?s-u:.*/)?");
    }
    for (i, part) in parts.iter().enumerate() {
        if *part == "**" {
            re.push_str("(?s-u:.*/)?");
            continue;
        }
        for c in part.chars() {
            match c {
                '*' => re.push_str("(?-u:[^/])*"),
                '?' => re.push_str("(?:[^/]|(?-u:[^/]))"),
                c => re.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
            }
        }
        // the slash between two parts, or before what `/**` stands for
        if i + 1 < parts.len() || end == "(?s-u:.+)" {
            re.push('/');
        }
    }
    Regex::new(&format!(r"{re}{end}\z")).map_err(|_| format!("{pattern}: the pattern is too long"))
}

// ---- a tree and its changes

/// An entry of a tree: (mode, object).
type Entry = (String, String);

/// The two files the rules come from, as a tree has them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub(crate) struct Source {
    owners: Option<Entry>,
    codeowners: Option<Entry>,
}

impl Source {
    pub(crate) fn of(git: &Git, tree: &str) -> Result<Source> {
        let out = git.run_bytes(&["ls-tree", "-z", "--full-tree", tree, "--", PATH, CODEOWNERS], None)?;
        let mut s = Source::default();
        for row in String::from_utf8_lossy(&out).split('\0').filter(|r| !r.is_empty()) {
            let (info, name) = row.split_once('\t').ok_or_else(|| Error::new(GENERAL, "git", "git ls-tree"))?;
            let f: Vec<&str> = info.split(' ').collect();
            let entry = Some((f[0].to_string(), f.get(2).copied().unwrap_or_default().to_string()));
            if name == PATH { s.owners = entry } else { s.codeowners = entry }
        }
        Ok(s)
    }

    pub(crate) fn protects(&self) -> bool {
        self.owners.is_some()
    }

    /// `Ok(Err(_))`: there are rules, and they cannot be used.
    pub(crate) fn rules(&self, git: &Git) -> Result<std::result::Result<Rules, RuleError>> {
        let read = |file: &str, entry: &Entry| -> Result<std::result::Result<String, RuleError>> {
            let bad = |line, message: &str| Err(RuleError { file: file.into(), line, message: message.into() });
            if !entry.0.starts_with("100") {
                return Ok(bad(1, "not a regular file"));
            }
            Ok(String::from_utf8(git.run_bytes(&["cat-file", "blob", &entry.1], None)?).or_else(|e| {
                let before = &e.as_bytes()[..e.utf8_error().valid_up_to()];
                bad(before.iter().filter(|b| **b == b'\n').count() + 1, "not UTF-8 text")
            }))
        };
        let Some(owners) = &self.owners else { return Ok(Ok(Rules::default())) };
        let text = match read(PATH, owners)? {
            Ok(t) => t,
            Err(e) => return Ok(Err(e)),
        };
        let included = text.lines().any(|l| words(l) == ["include", CODEOWNERS]);
        let codeowners = match self.codeowners.as_ref().filter(|_| included) {
            Some(c) => match read(CODEOWNERS, c)? {
                Ok(t) => Some(t),
                Err(e) => return Ok(Err(e)),
            },
            None => None,
        };
        Ok(Rules::parse(&text, codeowners.as_deref()))
    }
}

/// A file one tree has otherwise than another. A rename is two: a file that goes and one that comes.
#[derive(Clone, Debug)]
pub(crate) struct Change {
    path: Vec<u8>,
    old: Entry,
    /// What it becomes; the mode `000000`: nothing, it is deleted.
    new: Entry,
}

const NOTHING: &str = "000000";

impl Change {
    /// The path, and the mode and id of what it becomes (`None`: it is deleted).
    pub(crate) fn becomes(&self) -> (String, Option<(String, String)>) {
        let new = (self.new.0 != NOTHING).then(|| self.new.clone());
        (String::from_utf8_lossy(&self.path).into_owned(), new)
    }

    /// The path as patterns see it: a submodule is a folder.
    fn matched(&self) -> Vec<u8> {
        let mut p = self.path.clone();
        // also one that becomes a file: `/lib/` was about it
        if [&self.old.0, &self.new.0].iter().any(|m| *m == "160000") {
            p.push(b'/');
        }
        p
    }

    fn rule<'a>(&self, rules: &'a Rules) -> Option<&'a Rule> {
        rules.of(&self.matched())
    }

    pub(crate) fn is_protected(&self, rules: &Rules) -> bool {
        self.rule(rules).is_some()
    }

    pub(crate) fn name(&self) -> String {
        String::from_utf8_lossy(&self.path).into_owned()
    }

    fn what(&self) -> &'static str {
        match (self.old.0.as_str(), self.new.0.as_str()) {
            (NOTHING, _) => "added",
            (_, NOTHING) => "deleted",
            (a, b) if a.get(..3) != b.get(..3) => "type_changed",
            _ if self.old.1 == self.new.1 => "mode_changed",
            _ => "modified",
        }
    }
}

const DIFF_TREE: [&str; 7] =
    ["diff-tree", "-r", "-z", "--raw", "--no-abbrev", "--no-renames", "--ignore-submodules=none"];

/// What these commits (each with its parent; none: the first one) change of the files `paths`, by commit. A folder that
/// cannot be read is an error.
pub(crate) fn changes_at(
    git: &Git,
    landings: &[(&str, Option<&str>)],
    paths: &[&str],
) -> Result<HashMap<String, Vec<Change>>> {
    let mut found: HashMap<String, Vec<Change>> = HashMap::new();
    if !landings.is_empty() {
        let line =
            |(c, p): &(&str, Option<&str>)| format!("{c} {}", p.unwrap_or_default()).trim_end().to_string() + "\n";
        let input: String = landings.iter().map(line).collect();
        let args = [&DIFF_TREE[..], &["--root", "--stdin", "--"], paths].concat();
        for (commit, c) in parse_raw(&git.run_bytes(&args, Some(input.as_bytes()))?)? {
            found.entry(commit).or_default().push(c);
        }
    }
    Ok(found)
}

/// The changes of `git diff-tree --raw -z`, each with the commit named before it (`--stdin`), else "".
fn parse_raw(out: &[u8]) -> Result<Vec<(String, Change)>> {
    let odd = || Error::new(GENERAL, "git", "git diff-tree answered something else");
    let (mut found, mut of) = (vec![], String::new());
    let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(f) = fields.next() {
        let text = String::from_utf8_lossy(f);
        let Some(info) = text.strip_prefix(':') else {
            of = text.trim().to_string();
            continue;
        };
        let [om, nm, old, new, _] = info.split(' ').collect::<Vec<_>>()[..] else { return Err(odd()) };
        let path = fields.next().ok_or_else(odd)?.to_vec();
        let entry = |m: &str, o: &str| (m.to_string(), o.to_string());
        found.push((of.clone(), Change { path, old: entry(om, old), new: entry(nm, new) }));
    }
    Ok(found)
}

pub(crate) fn changes(git: &Git, from: &str, to: &str) -> Result<Vec<Change>> {
    let out = git.run_bytes(&[&DIFF_TREE[..], &[from, to]].concat(), None)?;
    Ok(parse_raw(&out)?.into_iter().map(|(_, c)| c).collect())
}

/// [`changes`] of many commits, each from the parent given with it: (commit, parent).
pub(crate) fn changes_of(git: &Git, landings: &[(&str, &str)]) -> Result<HashMap<String, Vec<Change>>> {
    let mut found: HashMap<String, Vec<Change>> = HashMap::new();
    if !landings.is_empty() {
        let input: String = landings.iter().map(|(c, p)| format!("{c} {p}\n")).collect();
        let out = git.run_bytes(&[&DIFF_TREE[..], &["--stdin"]].concat(), Some(input.as_bytes()))?;
        for (commit, c) in parse_raw(&out)? {
            found.entry(commit).or_default().push(c);
        }
    }
    Ok(found)
}

// ---- who approved what

/// An owner's approval that does not count for a path.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StaleApproval {
    pub author: String,
    /// The commit it was given at.
    pub head: String,
    /// `changed_since` (another version of the file lands), `not_in_review` (that commit did not change the file) or
    /// `unverifiable` (the commit, or where it started from, is not in this clone).
    pub reason: String,
}

/// A protected file a landing changes, and the approvals it has.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnedPath {
    pub path: String,
    /// `added`, `modified`, `mode_changed`, `type_changed` or `deleted`.
    pub change: String,
    /// The rule that protects it, `<file>:<line>`.
    pub rule: String,
    pub pattern: String,
    /// Everyone whose approval counts, as the rule names them.
    pub owners: Vec<String>,
    pub required_approvals: u64,
    /// Owners who approve what lands.
    pub approved_by: Vec<String>,
    pub stale: Vec<StaleApproval>,
    /// Approvals still missing; 0: none.
    pub remaining: u64,
    /// While some are missing: the owners any of whom may give one.
    pub possible_approvers: Vec<String>,
    pub satisfied: bool,
}

/// Why the owners of a landing could not be asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// The rules on main cannot be used.
    Main,
    /// The branch brings rules that cannot be used: with them on main nothing could land any more.
    Branch,
    /// What would land cannot be computed.
    Unknown,
}

/// What path owners have to say to a landing (`path_owners` in JSON).
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PathOwners {
    /// Nothing is missing.
    pub satisfied: bool,
    /// Why it cannot be told, or what is wrong with the rules (`<file>:<line>: ...`).
    pub error: Option<String>,
    /// Every protected file the landing changes, also those with all their approvals.
    pub paths: Vec<OwnedPath>,
    /// What an owner runs.
    pub approve_with: String,
    #[serde(skip)]
    pub(crate) trouble: Option<Trouble>,
}

/// At most this many paths are named one by one in a text.
const SHOWN: usize = 12;

impl PathOwners {
    fn new(branch: &str, paths: Vec<OwnedPath>, trouble: Option<(Trouble, String)>) -> PathOwners {
        let (trouble, error) = trouble.unzip();
        PathOwners {
            satisfied: error.is_none() && paths.iter().all(|p| p.satisfied),
            error,
            paths,
            approve_with: format!("spruce review {branch} --approve"),
            trouble,
        }
    }

    pub(crate) fn unknown(branch: &str, why: String) -> PathOwners {
        PathOwners::new(branch, vec![], Some((Trouble::Unknown, why)))
    }

    /// Safe mode: nothing it says holds a secret.
    pub(crate) fn scrub(&mut self) {
        use crate::safe::scrub;
        let all = |list: &mut Vec<String>| list.iter_mut().for_each(|s| *s = scrub(s));
        self.error = self.error.as_deref().map(scrub);
        self.approve_with = scrub(&self.approve_with);
        for p in &mut self.paths {
            p.path = scrub(&p.path);
            p.pattern = scrub(&p.pattern);
            all(&mut p.owners);
            all(&mut p.approved_by);
            all(&mut p.possible_approvers);
            p.stale.iter_mut().for_each(|s| s.author = scrub(&s.author));
        }
    }

    pub(crate) fn missing(&self) -> Vec<&OwnedPath> {
        self.paths.iter().filter(|p| !p.satisfied).collect()
    }

    /// Lines for people: what is wrong, [`files`](PathOwners::files), and what an owner runs.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.error.iter().map(|e| format!("path owners: {e}")).collect();
        lines.extend(self.files());
        if !self.missing().is_empty() {
            lines.push(format!("  an owner approves with: {}", self.approve_with));
        }
        lines
    }

    /// Lines for people about the protected files, one for each: first those that wait for someone.
    pub(crate) fn files(&self) -> Vec<String> {
        if self.paths.is_empty() {
            return vec![];
        }
        let missing = self.missing();
        let done = self.paths.len() - missing.len();
        let mut lines = vec![format!("path owners: {done} of {} protected file(s) approved", self.paths.len())];
        let rest = self.paths.iter().filter(|p| p.satisfied);
        lines.extend(missing.iter().copied().chain(rest).take(SHOWN).map(|p| format!("  {}", p.line())));
        if self.paths.len() > SHOWN {
            lines.push(format!("  and {} more (--json lists all)", self.paths.len() - SHOWN));
        }
        lines
    }
}

/// `list(&["a", "b"], "any of ")`: `any of a, b`; the words only with several.
fn list(names: &[String], several: &str) -> String {
    format!("{}{}", if names.len() > 1 { several } else { "" }, names.join(", "))
}

impl OwnedPath {
    /// `1 more from any of Ann <ann@example.com>, @bob`.
    pub fn wants(&self) -> String {
        format!("{} more from {}", self.remaining, list(&self.possible_approvers, "any of "))
    }

    fn line(&self) -> String {
        let got = self.approved_by.len();
        let mut s = format!("{} {}: {got} of {}", if self.satisfied { "ok" } else { "! " }, self.path, {
            self.required_approvals
        });
        if got > 0 {
            s.push_str(&format!(", approved by {}", self.approved_by.join(", ")));
        }
        if !self.satisfied {
            s.push_str(&format!(", {}", self.wants()));
        }
        for o in &self.stale {
            s.push_str(&format!("; {}", o.human()));
        }
        // (else they have just been named)
        if self.possible_approvers != self.owners {
            s.push_str(&format!("; owners: {}", self.owners.join(", ")));
        }
        s.push_str(&format!(" ({} {})", self.rule, self.pattern));
        s
    }
}

impl StaleApproval {
    pub fn human(&self) -> String {
        let why = match self.reason.as_str() {
            "changed_since" => "is for another version of it",
            "not_in_review" => "is for a commit that did not change it",
            _ => "cannot be checked: its commit or base is not here",
        };
        format!("the approval of {} at {} {why}", self.author, short(&self.head))
    }
}

/// What a reviewed commit changed: the files and what they became. `None`: it cannot be told.
type Reviewed = Option<HashMap<Vec<u8>, Entry>>;

/// A full commit id: what records and trailers say goes on git's command line.
pub(crate) fn is_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The changes `head` made to where it started from: the parent it was stacked on when it was reviewed (`parent`), else
/// main. With several such bases, those it made to each.
fn reviewed(git: &Git, main: &str, head: &str, parent: Option<&str>) -> Result<Reviewed> {
    let from = parent.unwrap_or(main);
    if !is_id(head) || !is_id(from) {
        return Ok(None);
    }
    let out = git.output(&["merge-base", "--all", from, head], None)?;
    let bases = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        return Ok(None);
    }
    let mut found: Reviewed = None;
    for b in bases.lines() {
        let Ok(list) = changes(git, b, head) else { return Ok(None) };
        let made: HashMap<_, _> = list.into_iter().map(|c| (c.path, c.new)).collect();
        found = Some(match found {
            Some(f) => f.into_iter().filter(|(p, n)| made.get(p) == Some(n)).collect(),
            None => made,
        });
    }
    Ok(found)
}

/// The protected ones of `changes`, made to the commit `main`, with the approvals the metadata commit `record` has, but
/// for those of `own`.
pub(crate) fn judge(
    git: &Git,
    rules: &Rules,
    changes: &[Change],
    main: &str,
    record: Option<&str>,
    own: &Own,
) -> Result<Vec<OwnedPath>> {
    let protected: Vec<(&Change, &Rule)> = changes.iter().filter_map(|c| Some((c, c.rule(rules)?))).collect();
    let (Some(record), false) = (record, protected.is_empty()) else {
        return Ok(protected.into_iter().map(|(c, r)| owned(c, r, &[])).collect());
    };
    let approvals = review::last_verdicts(git, record)?.into_iter().filter(|v| v.verdict == Verdict::Approve);
    let approvals = approvals.filter(|v| !own.is(&v.who));
    let mut seen: HashMap<(String, Option<String>), Reviewed> = HashMap::new();
    let mut given = vec![];
    for a in approvals.filter(|a| protected.iter().any(|(_, r)| r.owners.iter().any(|o| o.is(&a.who)))) {
        let key = (a.head.clone(), a.parent_head.clone());
        if !seen.contains_key(&key) {
            let r = reviewed(git, main, &a.head, a.parent_head.as_deref())?;
            seen.insert(key.clone(), r);
        }
        given.push((a.who, key));
    }
    let given: Vec<(&Reviewer, &str, &Reviewed)> = given.iter().map(|(w, k)| (w, k.0.as_str(), &seen[k])).collect();
    Ok(protected.into_iter().map(|(c, r)| owned(c, r, &given)).collect())
}

/// `given`: the approvals, one for each reviewer, with the commit and what it changed.
fn owned(c: &Change, r: &Rule, given: &[(&Reviewer, &str, &Reviewed)]) -> OwnedPath {
    let (mut valid, mut stale) = (vec![], vec![]);
    for (who, head, changed) in given.iter().filter(|(w, ..)| r.owners.iter().any(|o| o.is(w))) {
        let reason = match changed.as_ref().map(|f| f.get(&c.path)) {
            Some(Some(n)) if *n == c.new => {
                valid.push(*who);
                continue;
            }
            Some(Some(_)) => "changed_since",
            Some(None) => "not_in_review",
            None => "unverifiable",
        };
        stale.push(StaleApproval { author: who.shown(), head: head.to_string(), reason: reason.into() });
    }
    let remaining = r.approvals.saturating_sub(valid.len() as u64);
    let free = r.owners.iter().filter(|o| remaining > 0 && !valid.iter().any(|w| o.is(w)));
    OwnedPath {
        path: c.name(),
        change: c.what().into(),
        rule: format!("{}:{}", r.file, r.line),
        pattern: r.pattern.clone(),
        owners: r.owners.iter().map(Owner::to_string).collect(),
        required_approvals: r.approvals,
        approved_by: valid.iter().map(|w| w.shown()).collect(),
        stale,
        remaining,
        possible_approvers: free.map(Owner::to_string).collect(),
        satisfied: remaining == 0,
    }
}

/// What the owners say when `tree` lands on `main`, by the reviews in the metadata commit `record` of `branch` (`None`:
/// nobody reviewed it), but for those of `own`. `None`: main has no rules.
pub(crate) fn evaluate(
    git: &Git,
    branch: &str,
    record: Option<&str>,
    main: &str,
    tree: &str,
    own: &Own,
) -> Result<Option<PathOwners>> {
    let (on_main, after) = (Source::of(git, main)?, Source::of(git, tree)?);
    let mut trouble = None;
    if after != on_main
        && let Err(e) = after.rules(git)?
    {
        trouble = Some((Trouble::Branch, format!("{branch} brings rules that cannot be used: {e}")));
    }
    let rules = match on_main.rules(git)? {
        Ok(_) if !on_main.protects() && trouble.is_none() => return Ok(None),
        Ok(r) => r,
        Err(e) => return Ok(Some(PathOwners::new(branch, vec![], Some((Trouble::Main, e.to_string()))))),
    };
    let paths = match on_main.protects() {
        true => judge(git, &rules, &changes(git, main, tree)?, main, record, own)?,
        false => vec![],
    };
    Ok(Some(PathOwners::new(branch, paths, trouble)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(pattern: &str, path: &[u8]) -> bool {
        matcher(pattern).unwrap().is_match(path)
    }

    #[test]
    fn patterns_match_as_in_codeowners() {
        let table: &[(&str, &[&str], &[&str])] = &[
            ("*", &["a", "a/b/c", ".x"], &[]),
            ("**", &["a", "a/b/c"], &[]),
            ("*.js", &["a.js", "x/y/a.js", "d.js/in"], &["a.jsx", "js"]),
            ("/*", &["a", ".b"], &["a/b"]),
            ("/*.js", &["a.js"], &["x/a.js"]),
            ("/payments/", &["payments/a", "payments/x/y"], &["payments", "x/payments/a", "payments2/a"]),
            ("payments/", &["payments/a", "x/payments/a"], &["payments", "x/payments"]),
            ("/payments", &["payments", "payments/a/b"], &["payments.md", "x/payments"]),
            ("docs", &["docs", "docs/a", "x/docs/a"], &["docs2"]),
            ("docs/*", &["docs/a", "docs/.a"], &["docs/a/b", "x/docs/a", "docs"]),
            ("a/b", &["a/b", "a/b/c"], &["x/a/b"]),
            ("/a/**", &["a/b", "a/b/c"], &["a", "b/a/c"]),
            ("/a/**/z", &["a/z", "a/b/z", "a/b/c/z/in"], &["a/bz", "z"]),
            ("**/logs", &["logs", "x/logs/a", "x/y/logs"], &["xlogs"]),
            ("/a/**/", &["a/b/c", "a/b/c/d"], &["a/b"]),
            ("/a?c", &["abc", "aéc"], &["ac", "a/c", "abbc"]),
            ("/a.c", &["a.c"], &["abc"]),
            ("/my\\ file", &["my file"], &["my", "file"]),
            ("/A", &["A"], &["a"]),
        ];
        for (p, yes, no) in table {
            for path in *yes {
                assert!(hit(p, path.as_bytes()), "{p} matches {path}");
            }
            for path in *no {
                assert!(!hit(p, path.as_bytes()), "{p} does not match {path}");
            }
        }
        // names that are not UTF-8, or have a line break, are protected too
        for p in ["*", "/d/", "d/*", "/d/?", "**/d"] {
            assert!(hit(p, b"d/\xff"), "{p}");
            assert!(hit(p, b"d/\n"), "{p}");
        }
        // a submodule is a folder, the file of the same name is not
        assert!(hit("/sub/", b"sub/") && hit("/sub", b"sub/") && hit("/*", b"sub/") && !hit("/sub/", b"sub"));
        for bad in ["!a", "a[bc]", "\\#a", "a//b", "../a", "/", "./a", "a\\b"] {
            assert!(matcher(bad).is_err(), "{bad}");
        }
    }
}

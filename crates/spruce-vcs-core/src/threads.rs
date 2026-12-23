//! Review threads on lines of a branch's diff. They live in `review.toml` next to the general comments (`review.rs`).
//!
//! A thread keeps for good where it was made: the commit reviewed, the path, the side of the diff, the lines and their
//! text. Where these lines are now is computed on every read ([`Locator`]): line changes and renames first, the text
//! with its context where the lines themselves changed. Lines that are gone, or that could be in more than one place,
//! make the thread outdated: it then shows what it was made on.

use crate::error::{Error, Result, USAGE};
use crate::git::Git;
use crate::meta::{BranchMeta, Status};
use crate::repo::Repo;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::rc::Rc;

/// Lines of context kept on each side of a snippet.
const CONTEXT: usize = 3;
/// A longer line is not kept as context.
const CONTEXT_LINE: usize = 1000;
/// The most text a thread may be made on.
const SNIPPET: usize = 100_000;

/// A side of the diff: the file as it was before the branch (deleted and unchanged lines), or as the branch has it
/// (added and unchanged lines).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Old,
    #[default]
    New,
}

impl Side {
    pub fn as_str(&self) -> &'static str {
        match self {
            Side::Old => "old",
            Side::New => "new",
        }
    }

    /// `old`, `new`; also GitHub's `LEFT` and `RIGHT`.
    pub fn parse(s: &str) -> Option<Side> {
        match s.to_ascii_lowercase().as_str() {
            "old" | "left" => Some(Side::Old),
            "new" | "right" => Some(Side::New),
            _ => None,
        }
    }
}

/// One end of a selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    /// From the root of the repository.
    pub path: String,
    pub side: Side,
    /// From 1.
    pub line: u64,
}

/// A thread to start.
#[derive(Clone, Debug)]
pub struct NewThread {
    pub from: Point,
    /// The last line of a range; `None`: one line.
    pub to: Option<Point>,
    pub text: String,
    /// The branch may not land until the thread is resolved.
    pub request_fix: bool,
    /// The commit of the branch the lines are counted in; `None`: its head.
    pub at: Option<String>,
}

/// Where a thread was made. Nothing changes it later.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Anchor {
    /// The branch's commit that was reviewed.
    pub commit: String,
    /// The commit it was compared with: lines of the old side are lines there.
    #[serde(default)]
    pub base: String,
    pub path: String,
    #[serde(default)]
    pub side: Side,
    pub start_line: u64,
    /// Inclusive.
    pub end_line: u64,
    /// The lines themselves.
    #[serde(default)]
    pub snippet: String,
    /// The lines right before and after them.
    #[serde(default)]
    pub before: Vec<String>,
    #[serde(default)]
    pub after: Vec<String>,
}

impl Anchor {
    /// The commit whose file has the lines.
    pub fn holder(&self) -> &str {
        match self.side {
            Side::Old => &self.base,
            Side::New => &self.commit,
        }
    }
}

/// Where the lines of a thread are now.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The commit whose file has them.
    pub commit: String,
    pub path: String,
    pub side: Side,
    pub start_line: u64,
    pub end_line: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Resolution {
    pub author: String,
    pub time: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub id: String,
    pub author: String,
    pub time: String,
    /// Empty for a message that came from the pull request (`gh-<id>`): its words are in `pr.toml`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// A thread as `review.toml` keeps it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Thread {
    /// Never changes: `t-<hex>`, or `gh-<id of the first comment>` for one that came from the pull request.
    pub id: String,
    pub author: String,
    pub time: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub request_fix: bool,
    /// See [`Reply::text`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Resolution>,
    pub anchor: Anchor,
    #[serde(default, rename = "reply", skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,
}

impl Thread {
    /// A requested fix nobody resolved. What the merge policy asks.
    pub fn is_open_fix(&self) -> bool {
        self.request_fix && self.resolved.is_none()
    }

    /// `src/a.rs:4-6`, with ` (old)` for lines of the old side.
    pub fn place(&self) -> String {
        let a = &self.anchor;
        place(&a.path, a.side, a.start_line, a.end_line)
    }
}

pub(crate) fn place(path: &str, side: Side, start: u64, end: u64) -> String {
    let lines = if start == end { start.to_string() } else { format!("{start}-{end}") };
    format!("{path}:{lines}{}", if side == Side::Old { " (old)" } else { "" })
}

/// A message as GitHub has it.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct OnGithub {
    pub comment_id: Option<u64>,
    pub url: Option<String>,
    /// Why it is not there.
    pub unsent: Option<String>,
}

/// A thread as GitHub has it.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct ThreadOnGithub {
    /// GitHub's id of the thread (GraphQL).
    pub thread_id: Option<String>,
    /// Its first comment.
    pub comment_id: Option<u64>,
    pub url: Option<String>,
    /// Resolved there, as last synced; `None`: not known.
    pub resolved: Option<bool>,
    /// Why the thread is not there.
    pub unsent: Option<String>,
    /// Why GitHub does not have its resolution as it is here.
    pub resolution_unsent: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ReplyView {
    pub id: String,
    pub author: String,
    pub time: String,
    pub text: String,
    /// `None`: the task has no pull request.
    pub github: Option<OnGithub>,
}

/// A thread with where it is now and what follows from it: the `threads` of `spruce review --json`.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ReviewThread {
    pub id: String,
    /// `open` or `resolved`.
    pub state: &'static str,
    pub request_fix: bool,
    /// It keeps the branch from landing.
    pub blocking: bool,
    /// Its lines are gone, or could be in more than one place: `current` is `None`.
    pub outdated: bool,
    pub author: String,
    pub time: String,
    pub text: String,
    pub original: Anchor,
    pub current: Option<Location>,
    pub replies: Vec<ReplyView>,
    pub resolved: Option<Resolution>,
    /// `None`: the task has no pull request.
    pub github: Option<ThreadOnGithub>,
}

impl ReviewThread {
    pub(crate) fn new(t: &Thread, open_branch: bool, current: Option<Location>) -> ReviewThread {
        ReviewThread {
            id: t.id.clone(),
            state: if t.resolved.is_some() { "resolved" } else { "open" },
            request_fix: t.request_fix,
            blocking: open_branch && t.is_open_fix(),
            outdated: current.is_none(),
            author: t.author.clone(),
            time: t.time.clone(),
            text: t.text.clone(),
            original: t.anchor.clone(),
            current,
            replies: t
                .replies
                .iter()
                .map(|r| ReplyView {
                    id: r.id.clone(),
                    author: r.author.clone(),
                    time: r.time.clone(),
                    text: r.text.clone(),
                    github: None,
                })
                .collect(),
            resolved: t.resolved.clone(),
            github: None,
        }
    }

    /// Where it is now, else where it was made.
    pub fn place(&self) -> String {
        match &self.current {
            Some(c) => place(&c.path, c.side, c.start_line, c.end_line),
            None => {
                let a = &self.original;
                place(&a.path, a.side, a.start_line, a.end_line)
            }
        }
    }
}

// ---------- the diff of a branch ----------

/// What the changes of a branch are read from: (base, head). A landed one: its commit on main and that one's parent.
pub fn range(repo: &Repo, m: &BranchMeta) -> Option<(String, String)> {
    if let Some(sq) = m.merged_as.as_ref().filter(|_| m.status == Status::Merged) {
        return repo.git.rev(&format!("{sq}^")).map(|p| (p, sq.clone()));
    }
    let head = crate::review::head_of(repo, m);
    crate::stack::diff_base(repo, m, &head).map(|b| (b, head))
}

/// `git diff` of two commits for reading, whatever the user's git config says about diffs.
pub const DIFF: [&str; 9] = [
    "diff",
    "-M",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--diff-algorithm=myers",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--unified=3",
];

/// What became of a file between two commits.
#[derive(Clone, Debug, PartialEq)]
enum Change {
    /// The path and the ids of the two versions.
    Now {
        path: String,
        old: String,
        new: String,
    },
    Gone,
}

/// One hunk of a diff without context: `old_n` lines from `old` on became `new_n` lines from `new` on. A side without
/// lines names the line they would stand before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hunk {
    old: usize,
    old_n: usize,
    pub(crate) new: usize,
    pub(crate) new_n: usize,
}

pub(crate) fn hunk(line: &str) -> Option<Hunk> {
    let mut parts = line.strip_prefix("@@ -")?.split(' ');
    let side = |s: &str| -> Option<(usize, usize)> {
        let (at, n) = s.split_once(',').unwrap_or((s, "1"));
        let (at, n): (usize, usize) = (at.parse().ok()?, n.parse().ok()?);
        Some((if n == 0 { at + 1 } else { at }, n))
    };
    let (old, old_n) = side(parts.next()?)?;
    let (new, new_n) = side(parts.next()?.strip_prefix('+')?)?;
    Some(Hunk { old, old_n, new, new_n })
}

type Lines = Rc<Vec<String>>;
/// By the old path.
type Changes = Rc<HashMap<String, Change>>;

/// The lines of a text as git counts them.
pub(crate) fn lines_of(text: &str) -> Vec<String> {
    let mut l: Vec<String> = text.split('\n').map(String::from).collect();
    if l.last().is_some_and(|x| x.is_empty()) {
        l.pop();
    }
    l
}

/// Finds the lines of threads in the branch as it is now. What git said is kept for the next thread.
pub struct Locator<'r> {
    git: &'r Git,
    /// (base, head)
    range: Option<(String, String)>,
    changes: HashMap<(String, String), Option<Changes>>,
    texts: HashMap<String, Option<Lines>>,
    hunks: HashMap<(String, String), Rc<Vec<Hunk>>>,
}

impl<'r> Locator<'r> {
    pub fn new(repo: &'r Repo, m: &BranchMeta) -> Locator<'r> {
        Locator::at(&repo.git, range(repo, m))
    }

    pub fn at(git: &'r Git, range: Option<(String, String)>) -> Locator<'r> {
        Locator { git, range, changes: HashMap::new(), texts: HashMap::new(), hunks: HashMap::new() }
    }

    /// Where the lines of `a` are now; `None`: outdated.
    pub fn locate(&mut self, a: &Anchor) -> Option<Location> {
        let (base, head) = self.range.clone()?;
        let to = if a.side == Side::Old { base } else { head };
        let (path, start) = self.find(a, &to)?;
        let end_line = start as u64 + (a.end_line - a.start_line);
        Some(Location { commit: to, path, side: a.side, start_line: start as u64, end_line })
    }

    fn find(&mut self, a: &Anchor, to: &str) -> Option<(String, usize)> {
        if a.start_line == 0 || a.end_line < a.start_line {
            return None;
        }
        let from = a.holder().to_string();
        let (start, end) = (a.start_line as usize, a.end_line as usize);
        if !from.is_empty() && from == to {
            return Some((a.path.clone(), start));
        }
        let Some(changes) = (!from.is_empty()).then(|| self.changed(&from, to)).flatten() else {
            // a commit this clone does not have: only the text can tell
            if a.snippet.trim().is_empty() {
                return None;
            }
            let now = self.text(&format!("{to}:{}", a.path))?;
            let all = matches(&now, &lines_of_snippet(a));
            return best(&now, a, all).map(|l| (a.path.clone(), l));
        };
        let (path, old, new) = match changes.get(&a.path) {
            None => return Some((a.path.clone(), start)),
            Some(Change::Now { path, old, new }) => (path.clone(), old.clone(), new.clone()),
            Some(Change::Gone) => {
                let path = self.renamed(&from, to, &a.path)?;
                (path.clone(), format!("{from}:{}", a.path), format!("{to}:{path}"))
            }
        };
        if old == new {
            return Some((path, start));
        }
        let (was, now) = (self.text(&old)?, self.text(&new)?);
        let hunks = self.hunks(&old, &new)?;
        follow(&was, &now, &hunks, (start, end), a).map(|l| (path, l))
    }

    /// Every file that differs between two commits, by its old path; `None`: one of them is not here.
    fn changed(&mut self, from: &str, to: &str) -> Option<Changes> {
        let git = self.git;
        self.changes
            .entry((from.to_string(), to.to_string()))
            .or_insert_with(|| {
                let args = ["diff", "--raw", "-z", "-M", "--no-abbrev", "--no-ext-diff", "--no-color", from, to, "--"];
                let out = git.run_bytes(&args, None).ok()?;
                Some(Rc::new(raw_changes(&String::from_utf8_lossy(&out))))
            })
            .clone()
    }

    /// The path a file that is gone ended up at, by the renames of the commits between.
    fn renamed(&self, from: &str, to: &str, path: &str) -> Option<String> {
        let between = format!("{from}..{to}");
        let args = ["log", "--first-parent", "--reverse", "-M", "--diff-filter=R", "--name-status", "-z", "--format="];
        let out = self.git.run_bytes(&[&args[..], &[&between, "--"]].concat(), None).ok()?;
        let out = String::from_utf8_lossy(&out).into_owned();
        let mut words = out.split('\0').map(|w| w.trim_start_matches('\n')).filter(|w| !w.is_empty());
        let mut now = path.to_string();
        while let (Some(_), Some(old), Some(new)) = (words.next(), words.next(), words.next()) {
            if old == now {
                now = new.to_string();
            }
        }
        (now != path && self.git.ok(&["cat-file", "-e", &format!("{to}:{now}")])).then_some(now)
    }

    pub(crate) fn text(&mut self, blob: &str) -> Option<Lines> {
        let git = self.git;
        self.texts
            .entry(blob.to_string())
            .or_insert_with(|| {
                let bytes = git.run_bytes(&["cat-file", "blob", blob], None).ok()?;
                (!bytes.contains(&0)).then(|| Rc::new(lines_of(&String::from_utf8_lossy(&bytes))))
            })
            .clone()
    }

    fn hunks(&mut self, old: &str, new: &str) -> Option<Rc<Vec<Hunk>>> {
        let key = (old.to_string(), new.to_string());
        if !self.hunks.contains_key(&key) {
            let mut args = DIFF.to_vec();
            args.pop();
            args.extend(["--unified=0", "--inter-hunk-context=0", "--text", old, new, "--"]);
            let out = self.git.run_bytes(&args, None).ok()?;
            let found = String::from_utf8_lossy(&out).split('\n').filter_map(hunk).collect();
            self.hunks.insert(key.clone(), Rc::new(found));
        }
        self.hunks.get(&key).cloned()
    }

    /// The path a file has on the other side of the diff `base..commit` (a rename), given its path on `side`.
    pub(crate) fn counterpart(&mut self, base: &str, commit: &str, path: &str, side: Side) -> Option<String> {
        let all = self.changed(base, commit)?;
        match side {
            Side::Old => match all.get(path) {
                Some(Change::Now { path, .. }) => Some(path.clone()),
                Some(Change::Gone) => None,
                None => Some(path.to_string()),
            },
            Side::New => all
                .iter()
                .find(|(old, c)| *old != path && matches!(c, Change::Now { path: p, .. } if p == path))
                .map(|(old, _)| old.clone())
                .or_else(|| Some(path.to_string())),
        }
    }
}

/// `git diff --raw -z`: `:<mode> <mode> <id> <id> <status>`, the path, for a rename the new path too.
fn raw_changes(out: &str) -> HashMap<String, Change> {
    let mut words = out.split('\0');
    let mut found = HashMap::new();
    while let Some(info) = words.next() {
        let f: Vec<&str> = info.trim_start_matches(['\n', ':']).split(' ').collect();
        let [_, _, old, new, status] = f[..] else { break };
        let Some(path) = words.next() else { break };
        let to = if status.starts_with(['R', 'C']) { words.next().unwrap_or(path) } else { path };
        let change = match status.chars().next() {
            // a new file had no lines before
            Some('A') => continue,
            Some('D') => Change::Gone,
            _ => Change::Now { path: to.into(), old: old.into(), new: new.into() },
        };
        found.insert(path.to_string(), change);
    }
    found
}

// ---------- following lines ----------

fn lines_of_snippet(a: &Anchor) -> Vec<String> {
    a.snippet.split('\n').map(String::from).collect()
}

/// Every line (from 1) at which `want` stands in `text`.
fn matches(text: &[String], want: &[String]) -> Vec<usize> {
    if want.is_empty() || want.len() > text.len() {
        return vec![];
    }
    text.windows(want.len()).enumerate().filter(|(_, w)| *w == want).map(|(i, _)| i + 1).collect()
}

/// How many lines of the kept context stand around the lines at `at`, counted outwards from them.
fn support(text: &[String], a: &Anchor, at: usize) -> usize {
    let len = (a.end_line - a.start_line + 1) as usize;
    let before = a.before.iter().rev().zip(text[..at - 1].iter().rev()).take_while(|(x, y)| x == y).count();
    let after = a.after.iter().zip(text.iter().skip(at - 1 + len)).take_while(|(x, y)| x == y).count();
    before + after
}

fn context(a: &Anchor) -> usize {
    a.before.len() + a.after.len()
}

/// The one place of `all` the context speaks for: all of it at this place alone, else most of it.
fn best(text: &[String], a: &Anchor, all: Vec<usize>) -> Option<usize> {
    let mut scored: Vec<(usize, usize)> = all.into_iter().map(|l| (support(text, a, l), l)).collect();
    scored.sort_by(|x, y| y.cmp(x));
    let &(score, line) = scored.first()?;
    match scored.get(1) {
        // a bracket alone could be anyone's
        None => {
            let words = a.snippet.chars().filter(|c| c.is_alphanumeric()).count();
            (score > 0 || words >= 8 || context(a) == 0).then_some(line)
        }
        Some((second, _)) => (score > *second && 2 * score >= context(a)).then_some(line),
    }
}

/// How many lines down the block of `n` lines at `at` (from 1) can slide with the same result.
fn slide_down(text: &[String], at: usize, n: usize) -> usize {
    (0..)
        .take_while(|d| matches!((text.get(at - 1 + d), text.get(at - 1 + n + d)), (Some(x), Some(y)) if x == y))
        .count()
}

fn slide_up(text: &[String], at: usize, n: usize) -> usize {
    (1..at).take_while(|d| text.get(at - 1 - d) == text.get(at - 1 + n - d)).count()
}

/// A block of `n` lines at `at`, added or removed, could as well be the one that holds `lines`: git's choice between
/// equal lines says nothing then.
fn could_be(text: &[String], (at, n): (usize, usize), (start, end): (usize, usize)) -> Option<bool> {
    if n == 0 {
        return None;
    }
    if at + n <= start && slide_down(text, at, n) > end - (at + n) {
        return Some(true);
    }
    (at > end && slide_up(text, at, n) >= at - start).then_some(false)
}

/// The line `start` of `was` in `now`.
fn follow(was: &[String], now: &[String], hunks: &[Hunk], (start, end): (usize, usize), a: &Anchor) -> Option<usize> {
    let want = was.get(start - 1..end)?.to_vec();
    let len = end - start + 1;
    let added = |l: usize| hunks.iter().any(|h| (h.new..h.new + h.new_n).contains(&l));
    let touched = |h: &Hunk| match h.old_n {
        0 => start < h.old && h.old <= end,
        n => h.old <= end && start < h.old + n,
    };
    // the other places with this text; one made of old lines only is another line that was there before
    let others: Vec<usize> = matches(now, &want).into_iter().filter(|&l| (l..l + len).any(added)).collect();
    if hunks.iter().any(touched) {
        return best(now, a, others);
    }
    let before = hunks.iter().filter(|h| h.old + h.old_n <= start);
    let at = before.fold(start, |l, h| l + h.new_n - h.old_n);
    if now.get(at - 1..at - 1 + len) != Some(&want[..]) {
        return best(now, a, others);
    }
    let full = |l: usize| support(now, a, l) == context(a);
    for h in hunks.iter().filter(|h| h.old_n == 0) {
        if let Some(above) = could_be(now, (h.new, h.new_n), (at, at + len - 1)) {
            let other = if above { at - h.new_n } else { at + h.new_n };
            return match (full(at), full(other)) {
                (true, false) => Some(at),
                (false, true) => Some(other),
                _ => None,
            };
        }
    }
    let removed = hunks.iter().filter(|h| h.new_n == 0);
    if removed.into_iter().any(|h| could_be(was, (h.old, h.old_n), (start, end)).is_some()) && !full(at) {
        return None;
    }
    let most = others.iter().filter(|&&l| l != at).map(|&l| support(now, a, l)).max();
    most.is_none_or(|m| support(now, a, at) > m).then_some(at)
}

// ---------- making an anchor ----------

fn bad(slug: &str, message: impl Into<String>) -> Error {
    Error::new(USAGE, slug, message)
}

/// The snippet of lines `start..=end` with its context, as an anchor keeps it.
fn cut(text: &[String], start: usize, end: usize) -> (String, Vec<String>, Vec<String>) {
    let fits = |l: &&String| l.len() <= CONTEXT_LINE;
    let mut before: Vec<String> = text[..start - 1].iter().rev().take(CONTEXT).take_while(fits).cloned().collect();
    before.reverse();
    let after = text[end..].iter().take(CONTEXT).take_while(fits).cloned().collect();
    (text[start - 1..end].join("\n"), before, after)
}

/// The commit `at` names, when it is one the branch has or had.
fn reviewed(repo: &Repo, m: &BranchMeta, at: &str, head: &str) -> Result<String> {
    let unknown =
        || bad("unknown_revision", format!("{} has no commit {at}", m.name)).next(format!("spruce review {}", m.name));
    let c = repo.git.rev(&format!("{at}^{{commit}}")).ok_or_else(unknown)?;
    let known = c == head || m.revisions.iter().any(|r| r.head == c) || repo.git.is_ancestor(&c, head);
    // a head that a forced push replaced is a parent of the metadata of its time
    let was_head = || repo.git.is_ancestor(&c, &crate::meta::meta_ref(&m.name));
    if known || was_head() { Ok(c) } else { Err(unknown()) }
}

/// The anchor of a selection in the branch `m` as it is now, or as it was at the commit the selection names.
pub(crate) fn anchor(repo: &Repo, m: &BranchMeta, t: &NewThread) -> Result<Anchor> {
    let (from, to) = (&t.from, t.to.as_ref().unwrap_or(&t.from));
    if from.path != to.path {
        return Err(bad("cross_file_range", format!("a range is in one file, not in {} and {}", from.path, to.path)));
    }
    if from.side != to.side {
        return Err(bad("cross_side_range", "a range is on one side of the diff, not on the old and the new one"));
    }
    if from.line == 0 || to.line < from.line {
        return Err(bad(
            "invalid_range",
            format!("no lines {}-{}: lines count from 1, the first one first", from.line, to.line),
        ));
    }
    let no_diff = || bad("no_diff", format!("{} has no changes to comment on", m.name));
    let (base, head) = match range(repo, m) {
        Some((base, head)) => match t.at.as_deref() {
            Some(at) if repo.git.rev(&format!("{at}^{{commit}}")).as_deref() != Some(head.as_str()) => {
                let at = reviewed(repo, m, at, &head)?;
                (crate::stack::diff_base(repo, m, &at).ok_or_else(no_diff)?, at)
            }
            _ => (base, head),
        },
        None => return Err(no_diff()),
    };
    let mut seen = Locator::at(&repo.git, Some((base.clone(), head.clone())));
    let (side, mut path) = (from.side, from.path.clone());
    let holder = if side == Side::Old { &base } else { &head };
    let there = |c: &str, p: &str| repo.git.ok(&["cat-file", "-e", &format!("{c}:{p}")]);
    if side == Side::Old
        && !there(holder, &path)
        && let Some(old) = seen.counterpart(&base, &head, &path, Side::New)
    {
        // the new name of a renamed file
        path = old;
    }
    if !there(holder, &path) {
        let (other, name) = if side == Side::Old { (&head, "new") } else { (&base, "old") };
        let hint = if there(other, &path) { format!("; the {name} side has it") } else { String::new() };
        let message = format!("the {} side of {} has no file {path}{hint}", side.as_str(), m.name);
        return Err(bad("unknown_path", message));
    }
    let text = seen
        .text(&format!("{holder}:{path}"))
        .ok_or_else(|| bad("binary_file", format!("{path} is not a text file: it has no lines to comment on")))?;
    let (start, end) = (from.line, to.line);
    if end > text.len() as u64 {
        let n = text.len();
        return Err(bad("invalid_range", format!("{path} has {n} line(s) on the {} side, not {end}", side.as_str())));
    }
    let (snippet, before, after) = cut(&text, start as usize, end as usize);
    if snippet.len() > SNIPPET {
        return Err(bad(
            "invalid_range",
            format!("{} is too much text for one thread", place(&path, side, start, end)),
        ));
    }
    Ok(Anchor { commit: head, base, path, side, start_line: start, end_line: end, snippet, before, after })
}

/// The anchor of a comment made elsewhere (GitHub): `hunk` is the end of the diff it was made on, for a commit this clone
/// does not have.
pub(crate) fn foreign(repo: &Repo, m: &BranchMeta, mut a: Anchor, hunk: &str) -> Anchor {
    let here = !a.commit.is_empty() && repo.git.rev(&format!("{}^{{commit}}", a.commit)).is_some();
    if here {
        a.base = crate::stack::diff_base(repo, m, &a.commit).unwrap_or_default();
        let mut seen = Locator::at(&repo.git, None);
        if a.side == Side::Old
            && !a.base.is_empty()
            && let Some(old) = seen.counterpart(&a.base, &a.commit, &a.path, Side::New)
        {
            a.path = old;
        }
        let text = (!a.holder().is_empty()).then(|| seen.text(&format!("{}:{}", a.holder(), a.path))).flatten();
        if let Some(text) = text
            && a.end_line <= text.len() as u64
        {
            (a.snippet, a.before, a.after) = cut(&text, a.start_line as usize, a.end_line as usize);
            return a;
        }
    }
    let shown = hunk_lines(hunk, a.side);
    let of = |keep: &dyn Fn(u64) -> bool| -> Vec<String> {
        shown.iter().filter(|(n, _)| keep(*n)).map(|(_, l)| l.clone()).collect()
    };
    a.snippet = of(&|n| (a.start_line..=a.end_line).contains(&n)).join("\n");
    a.before = of(&|n| n < a.start_line && n + CONTEXT as u64 >= a.start_line);
    a
}

/// The lines of one side of a hunk with their numbers.
fn hunk_lines(text: &str, side: Side) -> Vec<(u64, String)> {
    let mut lines = text.split('\n');
    let Some(h) = lines.next().and_then(hunk) else { return vec![] };
    let mut n = if side == Side::Old { h.old } else { h.new } as u64;
    let own = if side == Side::Old { '-' } else { '+' };
    let mut found = vec![];
    for l in lines {
        if let Some(l) = l.strip_prefix([own, ' ']) {
            found.push((n, l.to_string()));
            n += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    /// Line `at` of `was`, followed into `now` by the hunks given.
    fn run(was: &str, now: &str, hunks: &[Hunk], at: usize) -> Option<usize> {
        let was = text(was);
        let (snippet, before, after) = cut(&was, at, at);
        let a = Anchor { start_line: at as u64, end_line: at as u64, snippet, before, after, ..Anchor::default() };
        follow(&was, &text(now), hunks, (at, at), &a)
    }

    const fn h(old: usize, old_n: usize, new: usize, new_n: usize) -> Hunk {
        Hunk { old, old_n, new, new_n }
    }

    #[test]
    fn hunks_of_git() {
        assert_eq!(hunk("@@ -3 +4,2 @@ fn x"), Some(h(3, 1, 4, 2)));
        assert_eq!(hunk("@@ -3,0 +4,2 @@"), Some(h(4, 0, 4, 2)));
        assert_eq!(hunk("@@ -3,2 +2,0 @@"), Some(h(3, 2, 3, 0)));
        assert_eq!(hunk("+@@ -3,2 +2,0 @@"), None);
    }

    #[test]
    fn lines_follow_the_changes_around_them() {
        assert_eq!(run("a b c", "x y a b c", &[h(1, 0, 1, 2)], 2), Some(4));
        assert_eq!(run("a b c d", "a d", &[h(2, 2, 2, 0)], 4), Some(2));
        assert_eq!(run("a b c", "a b x", &[h(3, 1, 3, 1)], 2), Some(2));
        assert_eq!(run("a b c", "a c", &[h(2, 1, 2, 0)], 2), None, "deleted");
    }

    #[test]
    fn equal_lines_are_told_apart_by_context_or_not_at_all() {
        // git says the second one is new; it could be the first
        assert_eq!(run("a dup b", "a dup dup b", &[h(3, 0, 3, 1)], 2), None);
        // all of the context is around the old one
        assert_eq!(run("a b c dup d e f", "a b c dup d e f dup", &[h(8, 0, 8, 1)], 4), Some(4));
        // another one that was there before is not it
        assert_eq!(run("a duplicated b c duplicated", "a b c duplicated", &[h(2, 1, 2, 0)], 2), None);
        // moved, and twice
        assert_eq!(run("one moved-line two", "one two x moved-line", &[h(2, 1, 2, 0), h(4, 0, 3, 2)], 2), Some(4));
        let twice = [h(2, 1, 2, 0), h(4, 0, 3, 3)];
        assert_eq!(run("one moved-line two", "one two moved-line x moved-line", &twice, 2), None);
    }

    #[test]
    fn lines_of_a_hunk() {
        let hunk = "@@ -10,3 +20,3 @@ fn f\n a\n-b\n+c\n d";
        let of = |side| hunk_lines(hunk, side).into_iter().map(|(n, l)| format!("{n}{l}")).collect::<Vec<_>>();
        assert_eq!(of(Side::Old), ["10a", "11b", "12d"]);
        assert_eq!(of(Side::New), ["20a", "21c", "22d"]);
    }

    #[test]
    fn raw_diff() {
        let raw = ":100644 100644 aa bb M\0m\0:100644 100644 cc dd R090\0old\0new\0:100644 000000 ee 00 D\0gone\0:000000 100644 00 ff A\0added\0";
        let all = raw_changes(raw);
        assert_eq!(all.len(), 3);
        assert_eq!(all["old"], Change::Now { path: "new".into(), old: "cc".into(), new: "dd".into() });
        assert_eq!(all["gone"], Change::Gone);
    }
}

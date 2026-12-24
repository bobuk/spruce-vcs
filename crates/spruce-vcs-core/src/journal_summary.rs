//! What stays of a session after its journal was pruned.
//!
//! Before a prune deletes a journal it writes a compact record of it: which session, agent and tasks, when, the token
//! counts, and which step wrote which line. Nothing a person or an agent said, no tool input or output and no file
//! contents are in it: a line is a short hash of its text. `usage` and `why` read these records beside the journals.
//!
//! ```text
//! <common git dir>/spruce/journal-summaries/<source>/<session>.json    the session, its tasks and token counts
//! <common git dir>/spruce/journal-summaries/<source>/<session>.lines   which step first had which line
//! refs/spruce/summaries/journal                                        the same two files of every session that was
//!                                                                      pruned on the server, in one tree
//! refs/spruce/summaries/journal-meta                                   the first of them as anybody may read it, on a
//!                                                                      server that gets no full journals
//! refs/spruce/remotes/<remote>/summaries/*                             these refs as this clone last saw them there
//! ```
//!
//! The files are written by every prune and never sent. The refs are made of what the server had, and go there in the
//! same atomic push that deletes the journals, so a fresh clone has them. Which of the two it is follows from what the
//! push policy sends there ([`crate::journal_sync::sends`]): what a public copy of a journal leaves out ([`public`]) is
//! not in what stays of it either. Refs of the same names in a clone are its own copies: what somebody takes away on the
//! server (`spruce doctor` says when to) is not lost with it.
//!
//! A session may be pruned, go on and be pruned again: its record has a [`Part`] for each journal that was deleted. A
//! part and a journal with the same first event are copies of one another ([`Part::same`]): the longer one counts, and
//! never both. So a prune that is tried again, or a full copy that is fetched again, counts nothing twice.

use crate::anonymous::{self, Ids, Kind};
use crate::error::{Error, INTEGRITY, Result};
use crate::git::Git;
use crate::journal::Event;
use crate::journal_store::{self as store, Store, private_dir};
use crate::journal_sync::{self as sync, Ns};
use crate::meta::BranchMeta;
use crate::repo::Repo;
use crate::usage::{self, Row};
use crate::util::ts_ms;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const FORMAT: u32 = 1;
/// The refs with the summaries, on a server and as this clone keeps them.
pub(crate) const PREFIX: &str = "refs/spruce/summaries/";
/// Files that are larger are not looked at line by line.
const FILE_MAX: usize = 1 << 20;
/// A task has no more lines to look for than this.
const LINES_MAX: usize = 100_000;
/// No more commits of a task are looked at than this, the newest.
const COMMITS_MAX: usize = 2000;

/// The step a journal begins with, or ends with.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub seq: u64,
    pub time: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl Mark {
    fn of(e: &Event) -> Mark {
        Mark { seq: e.seq, time: e.time.clone(), id: e.id.clone() }
    }

    fn is(&self, o: &Mark) -> bool {
        self.seq == o.seq && self.time == o.time && (self.id == o.id || self.id.is_none() || o.id.is_none())
    }
}

/// The first event of a journal; the same in its metadata copy, which has no `thinking` events.
fn first_of(evs: &[(String, Event)]) -> Option<Mark> {
    let told = evs.iter().find(|(_, e)| e.kind != "thinking");
    told.or(evs.first()).map(|(_, e)| Mark::of(e))
}

/// A task a session worked on.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub(crate) struct Task {
    pub branch: String,
    /// `merged` or `closed`, and the commits it ended with: of this clone's record, so not in what goes to a server.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub head: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_as: Option<String>,
    pub events: usize,
    pub prompts: usize,
    /// The time of the first and of the last step for it.
    pub first: String,
    pub last: String,
}

/// Tokens as the journal had them ([`usage::Entry`]), with the stream they were read from.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Used {
    pub time: String,
    #[serde(default = "main_stream", skip_serializing_if = "is_main")]
    pub stream: String,
    #[serde(flatten)]
    pub row: Row,
}

fn main_stream() -> String {
    usage::MAIN_STREAM.into()
}

fn is_main(s: &String) -> bool {
    s == usage::MAIN_STREAM
}

/// When a model last answered on a branch, for a session without any token counts.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Talk {
    #[serde(default)]
    pub branch: Option<String>,
    pub last: String,
}

/// One journal that was deleted.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Part {
    /// When it was pruned.
    pub pruned: String,
    /// It was made of the metadata copy, not of the full journal.
    #[serde(default)]
    pub metadata: bool,
    /// The commits the journal was at (its full ref and its copies). See [`hidden`].
    #[serde(default)]
    pub tips: Vec<String>,
    pub first: Mark,
    pub last: Mark,
    pub events: usize,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub usage: Vec<Used>,
    /// The streams it counted from the start: what earlier parts have of them does not count.
    #[serde(default)]
    pub resets: Vec<String>,
    #[serde(default)]
    pub talk: Vec<Talk>,
}

impl Part {
    /// `evs` is a copy of this journal, or this one of it.
    fn same(&self, evs: &[(String, Event)]) -> bool {
        first_of(evs).is_some_and(|f| f.is(&self.first))
    }
}

/// `<session>.json`.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Record {
    format: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    source: String,
    session: String,
    parts: Vec<Part>,
}

/// A step that wrote lines.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Step {
    pub seq: u64,
    pub time: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub agent: String,
    /// Path → the [`key`]s of the lines that were there first after this step, one after the other.
    pub files: BTreeMap<String, String>,
}

impl Step {
    pub fn has(&self, path: &str, key: &str) -> bool {
        self.files.get(path).is_some_and(|f| f.as_bytes().chunks(KEY).any(|k| k == key.as_bytes()))
    }
}

/// The lines of one [`Part`].
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Lines {
    pub first: Mark,
    pub last: u64,
    /// Some lines were left out: snapshots or commits of the task that are not here, or too many of them.
    #[serde(default)]
    pub partial: bool,
    pub steps: Vec<Step>,
}

/// `<session>.lines`.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct LineRecord {
    format: u32,
    parts: Vec<Lines>,
}

/// What a journal leaves, before it is written.
pub(crate) struct Draft {
    pub part: Part,
    pub lines: Lines,
}

impl Draft {
    /// As it goes to a server: how the tasks ended is said by their own records there.
    pub fn for_server(mut self) -> Draft {
        for t in &mut self.part.tasks {
            (t.status, t.head, t.merged_as) = (String::new(), String::new(), None);
        }
        self
    }
}

// ---- making one ----

/// The record of a journal with the events `evs`. `records`: the tasks by name, as this clone knows them.
pub(crate) fn draft(
    repo: &Repo,
    from: &Store,
    evs: &[(String, Event)],
    metadata: bool,
    tips: Vec<String>,
    records: &BTreeMap<String, BranchMeta>,
    now: &str,
) -> Result<Draft> {
    let empty = || Error::new(INTEGRITY, "journal", "a journal without events has no summary");
    let first = first_of(evs).ok_or_else(empty)?;
    let last = evs.last().map(|(_, e)| Mark::of(e)).ok_or_else(empty)?;
    let mut agents: Vec<String> = vec![];
    let mut tasks: Vec<Task> = vec![];
    for (_, e) in evs {
        if !agents.contains(&e.agent) {
            agents.push(e.agent.clone());
        }
        let Some(b) = e.branch.as_ref().filter(|b| **b != repo.main) else { continue };
        let i = tasks.iter().position(|t| t.branch == *b).unwrap_or_else(|| {
            let r = records.get(b);
            tasks.push(Task {
                branch: b.clone(),
                status: r.map(|m| m.status.as_str().to_string()).unwrap_or_default(),
                head: r.map(|m| m.ready_head.clone().unwrap_or_else(|| m.head.clone())).unwrap_or_default(),
                merged_as: r.and_then(|m| m.merged_as.clone()),
                first: e.time.clone(),
                ..Task::default()
            });
            tasks.len() - 1
        });
        let t = &mut tasks[i];
        t.events += 1;
        t.prompts += usize::from(crate::journal::is_user_prompt(e));
        t.last = e.time.clone();
    }
    let (usage, resets) = used(evs);
    let talk = if usage.is_empty() { talk(evs) } else { vec![] };
    let lines = lines_of(repo, from, evs, records, (&first, last.seq));
    let part = Part {
        pruned: now.to_string(),
        metadata,
        tips,
        first,
        last,
        events: evs.len(),
        agents,
        tasks,
        usage,
        resets,
        talk,
    };
    Ok(Draft { part, lines })
}

/// The token counts of a journal, and the streams it counted anew.
fn used(evs: &[(String, Event)]) -> (Vec<Used>, Vec<String>) {
    let mut events: Vec<&Event> = evs.iter().map(|(_, e)| e).filter(|e| e.kind == "usage").collect();
    events.sort_by_key(|e| e.seq);
    let (mut out, mut resets): (Vec<Used>, Vec<String>) = (vec![], vec![]);
    for e in events {
        let stream = usage::stream_of(e);
        if e.data["reset"] == true {
            out.retain(|u| u.stream != stream);
            if !resets.iter().any(|r| r == stream) {
                resets.push(stream.to_string());
            }
        }
        let rows = serde_json::from_value::<Vec<Row>>(e.data["rows"].clone()).unwrap_or_default();
        out.extend(rows.into_iter().map(|row| Used { time: e.time.clone(), stream: stream.to_string(), row }));
    }
    (out, resets)
}

fn talk(evs: &[(String, Event)]) -> Vec<Talk> {
    let mut out: Vec<Talk> = vec![];
    if evs.iter().any(|(_, e)| e.kind == "usage") {
        return out; // (counted, and it was nothing)
    }
    for (_, e) in evs.iter().filter(|(_, e)| matches!(e.kind.as_str(), "message" | "stop")) {
        match out.iter_mut().find(|t| t.branch == e.branch) {
            Some(t) if ts_ms(&t.last) < ts_ms(&e.time) => t.last = e.time.clone(),
            Some(_) => {}
            None => out.push(Talk { branch: e.branch.clone(), last: e.time.clone() }),
        }
    }
    out
}

/// Length of a [`key`].
const KEY: usize = 6;

/// Names some lines that follow one another without saying what they are: 36 bits of their hash, as one looks for a few
/// of them in a file.
pub(crate) fn key(window: &[String]) -> String {
    use sha2::Digest;
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let h = sha2::Sha256::digest(window.join("\n").as_bytes());
    let bits = h.iter().take(5).fold(0u64, |n, b| n << 8 | u64::from(*b)) >> 4;
    (0..KEY).rev().map(|i| char::from(LETTERS[(bits >> (6 * i)) as usize & 63])).collect()
}

/// Lines `[n-k, n+k]` (1-based `n`), trimmed.
pub(crate) fn window(lines: &[&str], n: usize, k: usize) -> Vec<String> {
    let lo = n.saturating_sub(1 + k).min(lines.len());
    let hi = (n + k).min(lines.len());
    lines[lo..hi].iter().map(|l| l.trim().to_string()).collect()
}

/// How a line is looked for: the narrowest context that still identifies it (`}` needs its neighbours).
pub(crate) fn windows(lines: &[&str], text: &str, n: usize) -> Vec<Vec<String>> {
    let short_line = text.trim().chars().filter(|c| c.is_alphanumeric()).count() < 6;
    if short_line { vec![window(lines, n, 2), window(lines, n, 1)] } else { vec![window(lines, n, 0)] }
}

/// A changed file between two trees.
struct Change {
    path: String,
    old: Option<String>,
    new: String,
}

/// The lines `why` can be asked about, by path: how each is looked for ([`windows`]).
#[derive(Default)]
struct Wanted {
    files: HashMap<String, HashSet<Vec<String>>>,
    count: usize,
    /// There were more than are kept, or not all could be found.
    partial: bool,
}

impl Wanted {
    fn add(&mut self, path: &str, looked_for: Vec<Vec<String>>) {
        let file = self.files.entry(path.to_string()).or_default();
        for w in looked_for {
            if self.count >= LINES_MAX {
                self.partial = true;
                return;
            }
            self.count += usize::from(file.insert(w));
        }
    }

    /// No more lines are taken.
    fn full(&self) -> bool {
        self.partial && self.count >= LINES_MAX
    }

    /// The [`key`]s of what is in this version of a file and was in none before it.
    fn found(&mut self, path: &str, text: &str) -> String {
        let Some(open) = self.files.get_mut(path).filter(|w| !w.is_empty()) else { return String::new() };
        let lines: Vec<String> = text.lines().map(|l| l.trim().to_string()).collect();
        let sizes: std::collections::BTreeSet<usize> = open.iter().map(Vec::len).filter(|n| *n > 0).collect();
        let all = sizes.into_iter().flat_map(|n| lines.windows(n));
        let mut keys: Vec<String> = all.filter(|w| open.remove(*w)).map(key).collect();
        keys.sort();
        keys.concat()
    }
}

/// How every line of a text is looked for.
fn every(text: &str) -> Vec<Vec<String>> {
    let lines: Vec<&str> = text.lines().collect();
    lines.iter().enumerate().flat_map(|(i, l)| windows(&lines, l, i + 1)).collect()
}

/// Files of the project and of a journal, as text.
struct Files<'a> {
    cat: crate::git::Cat,
    own: Option<&'a store::LocalStore>,
}

impl Files<'_> {
    /// The text of a file; `None`: it is none, or too large to be looked at line by line.
    fn text(data: &[u8]) -> Option<String> {
        let other = data.len() > FILE_MAX || data.iter().take(8000).any(|b| *b == 0);
        (!other).then(|| String::from_utf8_lossy(data).into_owned())
    }

    fn blob(&mut self, id: &str) -> Result<Option<Vec<u8>>> {
        match self.own.and_then(|l| l.odb.read_plain("blob", id)) {
            Some(b) => Ok(Some(b)),
            None => self.cat.read(id, "blob"),
        }
    }

    /// `path` in a snapshot.
    fn at(&mut self, snapshot: &str, path: &str) -> Result<Option<Vec<u8>>> {
        match self.own {
            Some(l) => Ok(l.file_at(snapshot, path)),
            None if path.contains('\n') => Ok(None),
            None => self.cat.read(&format!("{snapshot}:{path}"), "blob"),
        }
    }
}

/// Which step of a journal was the first to have which lines. Only lines `why` can be asked about are looked for
/// ([`Wanted`]), and as it looks for them in the journal: afterwards it says the same step as before.
fn lines_of(
    repo: &Repo,
    from: &Store,
    evs: &[(String, Event)],
    records: &BTreeMap<String, BranchMeta>,
    (first, last): (&Mark, u64),
) -> Lines {
    let mut out = Lines { first: first.clone(), last, partial: false, steps: vec![] };
    let mut tasks: BTreeMap<Option<String>, Vec<&Event>> = BTreeMap::new();
    for (_, e) in evs.iter().filter(|(_, e)| e.snapshot.is_some()) {
        tasks.entry(e.branch.clone().filter(|b| *b != repo.main)).or_default().push(e);
    }
    for (task, mut steps) in tasks {
        steps.sort_by_key(|e| (ts_ms(&e.time), e.seq));
        if try_lines(repo, from, task.as_deref(), &steps, records, &mut out).is_err() {
            out.partial = true;
        }
    }
    out.steps.sort_by_key(|s| (ts_ms(&s.time), s.seq));
    out
}

/// [`lines_of`] the steps for one task (`None`: outside any).
fn try_lines(
    repo: &Repo,
    from: &Store,
    task: Option<&str>,
    steps: &[&Event],
    records: &BTreeMap<String, BranchMeta>,
    out: &mut Lines,
) -> Result<()> {
    let snaps: Vec<&str> = steps.iter().filter_map(|e| e.snapshot.as_deref()).collect();
    let (Some(first), Some(last)) = (snaps.first(), snaps.last()) else { return Ok(()) };
    let view = match from {
        Store::Project => None,
        Store::Local(l) => Some(l.materialize_trees(&snaps)?),
        Store::Remote(r) => Some(store::View::of(r.dir.join("objects"))),
    };
    // (a partial clone asks its server for nothing here: what is missing is left out)
    let git = store::reading(&repo.git, &view.iter().collect::<Vec<_>>()).with_env("GIT_NO_LAZY_FETCH", "1");
    let own = if let Store::Local(l) = from { Some(l) } else { None };
    let mut files = Files { cat: git.cat(true)?, own };

    let taken_on = [first, last].map(|s| from.base_commit(repo, s).unwrap_or_default());
    let mut names: Vec<String> = snaps.iter().map(|s| s.to_string()).collect();
    names.extend(taken_on.clone());
    let mut trees = trees(&git, &names)?;
    let on: Vec<Option<String>> = trees.split_off(snaps.len());
    let mut wanted = Wanted::default();
    let record = task.and_then(|t| records.get(t));
    let whole =
        record.is_some_and(|m| brought(repo, &git, &mut files, (m, &taken_on[1]), &mut wanted).unwrap_or(false));
    // what the session did not commit; all it did, where the commits of the task are not known
    if let (Some(old), Some(new)) = (&on[usize::from(whole)], trees.last().cloned().flatten()) {
        left(&git, &mut files, (old.clone(), new), &mut wanted)?;
    }
    out.partial |= wanted.partial || (task.is_some() && !whole);

    let mut found: Vec<(usize, BTreeMap<String, String>)> = vec![];
    let mut pairs: Vec<(usize, String, String)> = vec![];
    let mut before: Option<String> = None;
    for (i, tree) in trees.into_iter().enumerate() {
        let Some(tree) = tree else {
            out.partial = true;
            continue;
        };
        match before.replace(tree.clone()) {
            Some(old) if old == tree => {}
            Some(old) => pairs.push((i, old, tree)),
            // in the first one all of them are looked for
            None => {
                let mut now = BTreeMap::new();
                let paths: Vec<String> = wanted.files.keys().cloned().collect();
                for path in paths {
                    if let Some(text) = files.at(snaps[i], &path)?.and_then(|b| Files::text(&b)) {
                        now.insert(path.clone(), wanted.found(&path, &text));
                    }
                }
                found.push((i, now));
            }
        }
    }
    for ((i, ..), changed) in pairs.iter().zip(changes(&git, &pairs)?) {
        let mut now = BTreeMap::new();
        for c in changed {
            if !wanted.files.get(&c.path).is_some_and(|w| !w.is_empty()) {
                continue;
            }
            match files.blob(&c.new)? {
                Some(b) => {
                    let keys = Files::text(&b).map(|t| wanted.found(&c.path, &t)).unwrap_or_default();
                    now.insert(c.path, keys);
                }
                None => out.partial = true,
            }
        }
        found.push((*i, now));
    }
    for (i, mut files) in found {
        files.retain(|_, keys| !keys.is_empty());
        if files.is_empty() {
            continue;
        }
        let e = steps[i];
        out.steps.push(Step {
            seq: e.seq,
            time: e.time.clone(),
            kind: e.kind.clone(),
            tool: e.data["tool"].as_str().map(String::from),
            branch: task.map(String::from),
            agent: e.agent.clone(),
            files,
        });
    }
    Ok(())
}

/// The lines the commits of a task brought: what landed, also when it was reverted, and what its own commits had on the
/// way. `seen`: the commit the session ended on, for the record of a task that did not land may know of none. `false`:
/// the commits it ended with are not here.
fn brought(
    repo: &Repo,
    git: &Git,
    files: &mut Files,
    (m, seen): (&BranchMeta, &str),
    wanted: &mut Wanted,
) -> Result<bool> {
    let id = |c: &&str| c.len() >= 4 && c.bytes().all(|b| b.is_ascii_hexdigit());
    // (a task that `spruce revert` undid still says what it landed as)
    let reverted = m.reverted.iter().map(|r| r.merged_as.as_str()).filter(|r| m.merged_as.as_deref() != Some(r));
    let landed: Vec<&str> = m.merged_as.as_deref().into_iter().chain(reverted).filter(id).collect();
    let mut commits: Vec<String> = landed.iter().map(|c| c.to_string()).collect();
    let head = m.ready_head.as_deref().unwrap_or(&m.head);
    let branch = format!("refs/heads/{}", m.name);
    // what main had is not its own
    let main = match landed.first() {
        Some(l) if *l != head => Some(format!("{l}^1")),
        Some(_) => None,
        None => repo.main_head(),
    };
    let n = format!("--max-count={COMMITS_MAX}");
    let mut args = vec!["rev-list", "--no-merges", "--ignore-missing", &n, &branch];
    args.extend([head, seen].into_iter().filter(id));
    args.push("--not");
    args.extend(Some(m.base.as_str()).filter(id));
    args.extend(main.as_deref());
    commits.extend(git.run(&args).unwrap_or_default().lines().map(String::from));
    let names: Vec<String> = commits.iter().flat_map(|c| [format!("{c}^1"), c.clone()]).collect();
    let trees = trees(git, &names)?;
    let known = match m.merged_as.as_deref() {
        Some(l) => landed.first() == Some(&l) && trees[..2].iter().all(Option::is_some),
        None => git.rev(seen).is_some(),
    };
    let both = trees.chunks(2).filter_map(|t| Some((t[0].clone()?, t[1].clone()?)));
    let pairs: Vec<(usize, String, String)> =
        both.filter(|(a, b)| a != b).enumerate().map(|(i, (a, b))| (i, a, b)).collect();
    let new = new_lines(git, &pairs)?;
    let mut done = HashSet::new();
    for c in changes(git, &pairs)?.into_iter().flatten() {
        if wanted.full() {
            break;
        }
        // (a file whose mode changed is the same file)
        if c.old.as_ref() == Some(&c.new) || !done.insert((c.path.clone(), c.old.clone(), c.new.clone())) {
            continue;
        }
        let Some(data) = files.blob(&c.new)? else {
            wanted.partial = true;
            continue;
        };
        let Some(text) = Files::text(&data) else { continue };
        let lines: Vec<&str> = text.lines().collect();
        match new.get(&(c.old, c.new)) {
            Some(at) => {
                for n in at.iter().flat_map(|(from, n)| *from..from + n).filter(|n| (1..=lines.len()).contains(n)) {
                    wanted.add(&c.path, windows(&lines, lines[n - 1], n));
                }
            }
            // git shows no lines of it (an attribute says so), and `why` can still be asked
            None => wanted.add(&c.path, every(&text)),
        }
    }
    Ok(known)
}

/// The lines that are only in the second tree.
fn left(git: &Git, files: &mut Files, (old, new): (String, String), wanted: &mut Wanted) -> Result<()> {
    for c in changes(git, &[(0, old, new)])?.into_iter().flatten() {
        if wanted.full() {
            break;
        }
        let Some(data) = files.blob(&c.new)? else {
            wanted.partial = true;
            continue;
        };
        let Some(text) = Files::text(&data) else { continue };
        let old = c.old.map(|o| files.blob(&o)).transpose()?.flatten().and_then(|o| Files::text(&o));
        let old: HashSet<Vec<String>> = every(&old.unwrap_or_default()).into_iter().collect();
        wanted.add(&c.path, every(&text).into_iter().filter(|w| !old.contains(w)).collect());
    }
    Ok(())
}

/// Two versions of a file, by their ids (`None`: there was no file).
type Versions = (Option<String>, String);

/// Where the new lines are of each file that differs between the trees of a pair: (first line, how many). Told by git as
/// `git blame` counts them. Nothing of a file git shows no lines of.
fn new_lines(git: &Git, pairs: &[(usize, String, String)]) -> Result<HashMap<Versions, Vec<(usize, usize)>>> {
    let mut out: HashMap<Versions, Vec<(usize, usize)>> = HashMap::new();
    if pairs.is_empty() {
        return Ok(out);
    }
    let ask: String = pairs.iter().map(|(_, a, b)| format!("{a} {b}\n")).collect();
    let large = format!("core.bigFileThreshold={FILE_MAX}");
    let args = [
        "-c",
        &large,
        "diff-tree",
        "--stdin",
        "-r",
        "-p",
        "-U0",
        "--full-index",
        "--no-renames",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--diff-algorithm=myers",
        "--indent-heuristic",
    ];
    let said = git.run_bytes(&args, Some(ask.as_bytes()))?;
    let mut now: Option<Versions> = None;
    // (the lines of the files begin with `+` or `-`)
    for l in said.split(|b| *b == b'\n') {
        if l.starts_with(b"diff ") {
            now = None;
        } else if let Some(ids) = l.strip_prefix(b"index ") {
            let ids = String::from_utf8_lossy(ids);
            now =
                ids.split(' ').next().and_then(|i| i.split_once("..")).map(|(old, new)| {
                    (Some(old.to_string()).filter(|o| o.bytes().any(|b| b != b'0')), new.to_string())
                });
            // (told before, in another pair)
            now = now.filter(|v| !out.contains_key(v));
        } else if l.starts_with(b"@@ ") {
            let hunk = crate::threads::hunk(&String::from_utf8_lossy(l));
            if let (Some(v), Some(h)) = (&now, hunk) {
                out.entry(v.clone()).or_default().push((h.new, h.new_n));
            }
        }
    }
    Ok(out)
}

/// The trees of commits (`None`: not here).
fn trees(git: &Git, commits: &[String]) -> Result<Vec<Option<String>>> {
    // (an empty name is no object: it is answered as missing)
    let ask: String = commits.iter().map(|c| format!("{c}^{{tree}}\n")).collect();
    let said = git.run_input(&["cat-file", "--batch-check=%(objecttype) %(objectname)"], Some(ask.as_bytes()))?;
    let found: Vec<Option<String>> = said.lines().map(|l| l.strip_prefix("tree ").map(String::from)).collect();
    if found.len() != commits.len() {
        return Err(Error::new(crate::error::GENERAL, "git", "git cat-file did not answer everything"));
    }
    Ok(found)
}

/// The regular files that were added or changed between the trees of each pair.
fn changes(git: &Git, pairs: &[(usize, String, String)]) -> Result<Vec<Vec<Change>>> {
    if pairs.is_empty() {
        return Ok(vec![]);
    }
    let ask: String = pairs.iter().map(|(_, a, b)| format!("{a} {b}\n")).collect();
    let args = ["diff-tree", "--stdin", "-r", "-z", "--raw", "--no-renames", "--no-ext-diff", "--no-abbrev"];
    let said = git.run_bytes(&args, Some(ask.as_bytes()))?;
    let mut out: Vec<Vec<Change>> = vec![];
    let mut rest = said.as_slice();
    while !rest.is_empty() {
        let bad = || Error::new(crate::error::GENERAL, "git", "git diff-tree said something unknown");
        if rest[0] != b':' {
            // `<tree> <tree>`: the next pair
            let end = rest.iter().position(|b| *b == b'\n').ok_or_else(bad)?;
            out.push(vec![]);
            rest = &rest[end + 1..];
            continue;
        }
        let mut fields = rest.splitn(3, |b| *b == 0);
        let (head, path) = (fields.next().ok_or_else(bad)?, fields.next().ok_or_else(bad)?);
        rest = fields.next().unwrap_or_default();
        let head = String::from_utf8_lossy(head).into_owned();
        let f: Vec<&str> = head.split(' ').collect();
        let [_, mode, old, new, status] = f[..] else { return Err(bad()) };
        // (a path that is no text cannot be asked for either)
        if mode.starts_with("100")
            && matches!(status, "A" | "M" | "T")
            && let Ok(path) = std::str::from_utf8(path)
        {
            let old = (status == "M").then(|| old.to_string());
            out.last_mut().ok_or_else(bad)?.push(Change { path: path.to_string(), old, new: new.to_string() });
        }
    }
    if out.len() != pairs.len() {
        return Err(Error::new(crate::error::GENERAL, "git", "git diff-tree did not answer everything"));
    }
    Ok(out)
}

// ---- the files ----

fn base(repo: &Repo) -> PathBuf {
    repo.common_dir.join("spruce/journal-summaries")
}

/// Bytes of the summaries kept here.
pub(crate) fn size(repo: &Repo) -> u64 {
    let all = std::fs::read_dir(base(repo)).into_iter().flatten().flatten();
    all.flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum()
}

fn merge_part(parts: &mut Vec<Part>, new: Part) {
    match parts.iter_mut().find(|p| p.first.is(&new.first)) {
        Some(old) => {
            let mut tips = old.tips.clone();
            tips.extend(new.tips.iter().filter(|t| !old.tips.contains(t)).cloned());
            if new.last.seq > old.last.seq || (new.last.seq == old.last.seq && old.metadata && !new.metadata) {
                *old = new;
            }
            old.tips = tips;
        }
        None => parts.push(new),
    }
    parts.sort_by_key(|p| ts_ms(&p.first.time));
}

fn merge_lines(parts: &mut Vec<Lines>, new: Lines) {
    match parts.iter_mut().find(|p| p.first.is(&new.first)) {
        Some(old) => {
            let more = (new.last, !new.partial, new.steps.len()) > (old.last, !old.partial, old.steps.len());
            // (a metadata copy has no snapshots: it takes nothing away from what the full journal said)
            if more && (!new.steps.is_empty() || old.steps.is_empty()) {
                *old = new;
            }
        }
        None => parts.push(new),
    }
    parts.sort_by_key(|p| ts_ms(&p.first.time));
}

fn unreadable(session: &str) -> Error {
    Error::new(INTEGRITY, "summary_unreadable", format!("the summary of session {session} cannot be read"))
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8], session: &str) -> Result<T> {
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| unreadable(session))?;
    let format = v["format"].as_u64().and_then(|f| u32::try_from(f).ok()).unwrap_or(u32::MAX);
    crate::util::check_format("journal summary", session, format, FORMAT)?;
    serde_json::from_value(v).map_err(|_| unreadable(session))
}

/// The two files of a session with a new part in them. `old`: as they are now.
fn joined(source: &str, session: &str, old: [Option<Vec<u8>>; 2], draft: &Draft) -> Result<[Vec<u8>; 2]> {
    let [record, lines] = old;
    let mut record: Record = match record {
        // (where files have no upper and lower case, two names may be one file: neither is written over the other)
        Some(b) => {
            Some(parse(&b, session)?).filter(|r: &Record| r.session == session).ok_or_else(|| unreadable(session))?
        }
        None => Record { format: FORMAT, source: source.into(), session: session.into(), parts: vec![] },
    };
    let mut lines: LineRecord = match lines {
        Some(b) => parse(&b, session)?,
        None => LineRecord { format: FORMAT, parts: vec![] },
    };
    merge_part(&mut record.parts, draft.part.clone());
    merge_lines(&mut lines.parts, draft.lines.clone());
    Ok([serde_json::to_vec(&record)?, serde_json::to_vec(&lines)?])
}

fn names(session: &str) -> [String; 2] {
    [format!("{session}.json"), format!("{session}.lines")]
}

/// Write what stays of a session, on the disk itself when this returns. An error: the journal must stay.
pub(crate) fn save(repo: &Repo, source: &str, session: &str, draft: &Draft) -> Result<()> {
    crate::journal_spool::fault("summary")?;
    let dir = base(repo).join(source);
    private_dir(&base(repo))?;
    private_dir(&dir)?;
    let paths = names(session).map(|n| dir.join(n));
    let read = |p: &Path| match std::fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::from(e)),
    };
    let new = joined(source, session, [read(&paths[0])?, read(&paths[1])?], draft)?;
    for bytes in &new {
        repo.check_record("journal-summary.json", bytes, "")?;
    }
    // the lines first: the record says that there are some
    for (path, bytes) in paths.iter().zip(&new).rev() {
        let tmp = store::TmpDir::new(&repo.common_dir.join("spruce/tmp"), "summary")?;
        let file = tmp.0.join("file");
        crate::git::write_new(&file, bytes)?;
        std::fs::File::open(&file)?.sync_all()?;
        std::fs::rename(&file, path)?;
    }
    #[cfg(unix)]
    for d in [dir, base(repo)] {
        std::fs::File::open(d)?.sync_all()?;
    }
    Ok(())
}

// ---- on a server ----

/// The name of the ref with what is left of full journals, or of public copies.
fn name(ns: Ns) -> &'static str {
    match ns {
        Ns::Full => "journal",
        Ns::Meta => "journal-meta",
    }
}

pub(crate) fn refname(ns: Ns) -> String {
    format!("{PREFIX}{}", name(ns))
}

/// Where the clone keeps the server's (`j`: the repository with the refs of the journals).
fn tracking(j: &Repo, ns: Ns) -> String {
    format!("refs/spruce/remotes/{}/summaries/{}", j.remote, name(ns))
}

/// The refspec that brings them.
pub(crate) fn refspec(j: &Repo) -> String {
    format!("+{PREFIX}*:refs/spruce/remotes/{}/summaries/*", j.remote)
}

/// The server's summaries as last seen there, and as they were kept here.
fn there(j: &Repo, ns: Ns) -> [Option<String>; 2] {
    let found = j.git.revs(&[&tracking(j, ns), &refname(ns)]).unwrap_or_default();
    [0, 1].map(|i| found.get(i).cloned().flatten())
}

/// [`there`], each commit once.
fn known(j: &Repo, ns: Ns) -> Vec<String> {
    let mut all: Vec<String> = there(j, ns).into_iter().flatten().collect();
    all.dedup();
    all
}

/// The server has the summaries `commit` now.
pub(crate) fn sent(j: &Repo, ns: Ns, commit: &str) {
    sync::apply_ref_cmds(j, &[format!("update {} {commit}", tracking(j, ns))]);
    keep(j);
}

/// Keep what the server has of summaries, for it may be taken away there. What is only here is not given up for it.
pub(crate) fn keep(j: &Repo) {
    let mut cmds = vec![];
    for ns in sync::BOTH {
        match there(j, ns) {
            [Some(new), None] => cmds.push(format!("create {} {new}", refname(ns))),
            [Some(new), Some(old)] if old != new && j.git.is_ancestor(&old, &new) => {
                cmds.push(format!("update {} {new} {old}", refname(ns)));
            }
            _ => {}
        }
    }
    sync::apply_ref_cmds(j, &cmds);
}

/// name → blob of the files in the server's summaries at `commit`.
fn files_at(j: &Repo, commit: &str) -> Result<BTreeMap<String, String>> {
    let out = j.git.run_bytes(&["ls-tree", "-z", commit], None)?;
    let text = String::from_utf8_lossy(&out).into_owned();
    let one = |l: &str| {
        let (head, name) = l.split_once('\t')?;
        Some((name.to_string(), head.split(' ').nth(2)?.to_string()))
    };
    Ok(text.split('\0').filter_map(one).collect())
}

fn records_at(j: &Repo, commit: &str) -> Vec<Record> {
    let read = || -> Result<Vec<Record>> {
        let files = files_at(j, commit)?;
        let of: Vec<(&str, &String)> =
            files.iter().filter_map(|(n, id)| Some((n.strip_suffix(".json")?, id))).collect();
        let blobs = j.git.read_many(&of.iter().map(|(_, id)| id.to_string()).collect::<Vec<_>>())?;
        Ok(of.iter().zip(blobs).filter_map(|((s, _), b)| parse(&b?, s).ok()).collect())
    };
    read().unwrap_or_default()
}

/// The commits of the journals that were pruned on the server ([`Part::tips`]): this clone does not send them there again.
pub(crate) fn pruned_there(j: &Repo) -> HashSet<String> {
    let all = sync::BOTH.into_iter().flat_map(|ns| known(j, ns)).flat_map(|c| records_at(j, &c));
    all.flat_map(|r| r.parts).flat_map(|p| p.tips).collect()
}

/// The commit of a full journal in a record that anybody may read: only this clone knows it again. Its id would lead to
/// it, for a server may give out what no ref names any more.
pub(crate) fn hidden(ids: &Ids, commit: &str) -> String {
    ids.id(Kind::Session, commit)
}

/// A record as anybody may read it. Every field is named here: a new one has to be decided about before this compiles.
fn public(r: &Record, ids: &Ids) -> Record {
    let mark = |m: &Mark| Mark { seq: m.seq, time: anonymous::time(&m.time), id: None };
    let task = |b: &str| Some(ids.id(Kind::Task, b)).filter(|b| !b.is_empty());
    let part = |p: &Part| Part {
        pruned: anonymous::time(&p.pruned),
        metadata: true,
        tips: p.tips.iter().filter(|t| anonymous::is_oid(t) || anonymous::is_id(Kind::Session, t)).cloned().collect(),
        first: mark(&p.first),
        last: mark(&p.last),
        events: p.events,
        agents: p.agents.iter().map(|a| ids.id(Kind::Agent, a)).filter(|a| !a.is_empty()).collect(),
        tasks: p
            .tasks
            .iter()
            .filter_map(|t| {
                Some(Task {
                    branch: task(&t.branch)?,
                    status: String::new(),
                    head: String::new(),
                    merged_as: None,
                    events: t.events,
                    prompts: t.prompts,
                    first: anonymous::time(&t.first),
                    last: anonymous::time(&t.last),
                })
            })
            .collect(),
        usage: vec![],
        resets: vec![],
        talk: p
            .talk
            .iter()
            .map(|t| Talk { branch: t.branch.as_deref().and_then(task), last: anonymous::time(&t.last) })
            .collect(),
    };
    Record {
        format: FORMAT,
        source: String::new(),
        session: ids.id(Kind::Session, &r.session),
        parts: r.parts.iter().map(part).collect(),
    }
}

fn message(sessions: usize) -> String {
    format!("{sessions} pruned session(s)\n")
}

/// Whether anybody may read the summaries at `tip`: all of their history is as this spruce makes it for a public server.
/// `None`: not all of it is in the store of `git`. `list`: the output of a git command.
pub(crate) fn is_public(git: &Git, tip: &str, list: impl FnOnce(&[&str]) -> Option<String>) -> Option<bool> {
    // `<commit>`, `<tree> ` or `<blob> <name>`
    let listed = list(&["rev-list", "--objects", "--missing=print", tip])?;
    let mut ids: [Vec<String>; 3] = Default::default();
    for l in listed.lines().filter(|l| !l.is_empty()) {
        match l.split_once(' ') {
            _ if l.starts_with('?') => return None,
            None => ids[0].push(l.into()),
            Some((id, "")) => ids[1].push(id.into()),
            Some((id, _)) => ids[2].push(id.into()),
        }
    }
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap_or_default();
    let commit = |b: Vec<u8>| {
        let raw = text(b);
        let (head, msg) = raw.split_once("\n\n")?;
        let count = msg.split(' ').next()?.parse().ok()?;
        let when = head.lines().last()?.rsplit(' ').nth(1)?.parse().ok()?;
        let tree = head.lines().next()?.strip_prefix("tree ")?;
        let parent = head.lines().nth(1)?.strip_prefix("parent ").filter(|p| anonymous::is_oid(p));
        (raw == anonymous::commit_text(tree, parent, &message(count), when)).then_some(())
    };
    let tree = |mut b: &[u8]| {
        // each entry: its mode, its name, a NUL and an object id
        while !b.is_empty() {
            let end = b.iter().position(|c| *c == 0)?;
            let name = std::str::from_utf8(&b[..end]).ok()?.strip_prefix("100644 ")?;
            name.strip_suffix(".json").filter(|s| anonymous::is_id(Kind::Session, s))?;
            b = b.get(end + 1 + tip.len() / 2..)?;
        }
        Some(())
    };
    let blob = |b: Vec<u8>| {
        let r: Record = parse(&b, "").ok()?;
        (serde_json::to_vec(&public(&r, &Ids::reader())).ok()? == b).then_some(())
    };
    let read = |i: usize| git.read_many(&ids[i]).ok().and_then(|all| all.into_iter().collect::<Option<Vec<_>>>());
    let (commits, trees, blobs) = (read(0)?, read(1)?, read(2)?);
    let good = commits.into_iter().all(|b| commit(b).is_some())
        && trees.iter().all(|b| tree(b).is_some())
        && blobs.into_iter().all(|b| blob(b).is_some());
    Some(good)
}

/// A commit with the server's summaries and these ones, after the one this clone last saw there (also returned).
/// Nothing names it yet. `ids`: only what anybody may read goes into it, with these identifiers.
pub(crate) fn commit_with(
    j: &Repo,
    source: &str,
    drafts: &[(String, Draft)],
    ids: Option<&Ids>,
    now_ms: i64,
) -> Result<(String, Option<String>)> {
    crate::journal_spool::fault("server-summary")?;
    let old = j.git.rev(&tracking(j, if ids.is_some() { Ns::Meta } else { Ns::Full }));
    let mut files = match &old {
        Some(c) => files_at(j, c)?,
        None => BTreeMap::new(),
    };
    for (session, draft) in drafts {
        let session = &ids.map_or_else(|| session.clone(), |i| i.id(Kind::Session, session));
        let names = names(session);
        let blobs: Vec<Option<String>> = names.iter().map(|n| files.get(n).cloned()).collect();
        let known: Vec<String> = blobs.iter().flatten().cloned().collect();
        let mut read = j.git.read_many(&known)?.into_iter();
        let mut read = |id: &Option<String>| match id {
            // (one that is named and not here must not be written over)
            Some(_) => read.next().flatten().map(Some).ok_or_else(|| unreadable(session)),
            None => Ok(None),
        };
        let old = [read(&blobs[0])?, read(&blobs[1])?];
        let [mut record, lines] = joined(source, session, old, draft)?;
        if let Some(ids) = ids {
            record = serde_json::to_vec(&public(&parse(&record, session)?, ids))?;
        }
        // (which line is whose is told with the names of files)
        let new = [Some(record), ids.is_none().then_some(lines)];
        for (name, bytes) in names.into_iter().zip(new).filter_map(|(n, b)| Some((n, b?))) {
            j.check_record("journal-summary.json", &bytes, "")?;
            files.insert(name, j.write_blob(&bytes)?);
        }
    }
    let tree = j.write_tree(&files.into_iter().collect::<Vec<_>>())?;
    let (parent, msg) = (old.as_deref(), message(drafts.len()));
    let when = now_ms.div_euclid(1000).max(0);
    Ok((anonymous::commit(j, &tree, parent, &msg, when)?, old))
}

// ---- reading ----

/// What is known of a session whose journal was pruned, here or on its server.
#[derive(Clone, Debug)]
pub(crate) struct Pruned {
    pub source: String,
    pub session: String,
    pub parts: Vec<Part>,
}

/// Every session with a summary. Next to nothing is read when there is none.
pub(crate) fn all(repo: &Repo) -> Vec<Pruned> {
    let mut found: BTreeMap<(String, String), Vec<Part>> = BTreeMap::new();
    let take = |found: &mut BTreeMap<(String, String), Vec<Part>>, source: &str, r: Record| {
        let parts = found.entry((source.to_string(), r.session)).or_default();
        r.parts.into_iter().for_each(|p| merge_part(parts, p));
    };
    for dir in std::fs::read_dir(base(repo)).into_iter().flatten().flatten() {
        let source = dir.file_name().to_string_lossy().into_owned();
        for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Some(session) = name.strip_suffix(".json") else { continue };
            if let Some(r) = std::fs::read(f.path()).ok().and_then(|b| parse(&b, session).ok()) {
                take(&mut found, &source, r);
            }
        }
    }
    for from in store::all(repo) {
        let Some(j) = from.refs_repo(repo) else { continue };
        let [full, meta] = sync::BOTH.map(|ns| known(j, ns));
        full.iter().flat_map(|c| records_at(j, c)).for_each(|r| take(&mut found, from.id(), r));
        if meta.is_empty() {
            continue;
        }
        // what anybody may read of a session says nothing more to who knows it by its name
        let mut own = HashSet::new();
        if let Some(ids) = Ids::existing(j) {
            let pruned = found.keys().filter(|(source, _)| source == from.id()).map(|(_, s)| s);
            let live = sync::list(j, crate::journal::PREFIX);
            own.extend(pruned.chain(live.keys()).filter(|s| !is_public_name(s)).map(|s| ids.id(Kind::Session, s)));
        }
        let more = meta.iter().flat_map(|c| records_at(j, c)).filter(|r| !own.contains(&r.session));
        more.for_each(|r| take(&mut found, from.id(), r));
    }
    found.into_iter().map(|((source, session), parts)| Pruned { source, session, parts }).collect()
}

/// The session is a public copy: its name is an identifier.
pub(crate) fn is_public_name(session: &str) -> bool {
    anonymous::is_id(Kind::Session, session)
}

/// The pruned sessions beside the journals there are: `live` are those of this repository, by source and session.
pub(crate) struct Beside {
    pub pruned: Pruned,
    /// The journal there is of this session is an older copy of what was pruned: it does not count.
    pub instead: bool,
}

impl Pruned {
    /// Settle what counts, of these parts and of the journal `live` of the same session.
    pub fn beside(mut self, live: Option<&[(String, Event)]>) -> Beside {
        let Some(live) = live.filter(|l| !l.is_empty()) else { return Beside { pruned: self, instead: false } };
        let last = live.last().map_or(0, |(_, e)| e.seq);
        self.parts.retain(|p| !p.same(live) || p.last.seq > last);
        let instead = self.parts.iter().any(|p| p.same(live));
        Beside { pruned: self, instead }
    }

    /// The id it is written with: with its source when another one has a session of that name.
    pub fn name(&self, repo: &Repo) -> String {
        let other = |s: &Store| s.id() != self.source && s.has(repo, &self.session);
        let several =
            !(store::only_project(repo) && self.source == store::NORMAL) && store::all(repo).iter().any(other);
        if several { format!("{}:{}", self.source, self.session) } else { self.session.clone() }
    }

    pub fn on(&self, branch: &str) -> bool {
        self.parts.iter().any(|p| p.tasks.iter().any(|t| t.branch == branch))
    }

    /// Tokens of this stream were counted in it.
    pub fn counted(&self, stream: &str) -> bool {
        self.parts.iter().any(|p| p.usage.iter().any(|u| u.stream == stream))
    }

    /// Its token counts and those of the journal it goes on in, each once.
    pub fn entries(&self, name: &str, live: &[(String, Event)]) -> Vec<usage::Entry> {
        let mut all: Vec<Used> = vec![];
        let mut add = |used: Vec<Used>, resets: &[String]| {
            all.retain(|u| !resets.contains(&u.stream));
            all.extend(used);
        };
        for p in &self.parts {
            add(p.usage.clone(), &p.resets);
        }
        let (more, resets) = used(live);
        add(more, &resets);
        all.into_iter().map(|u| usage::Entry { session: name.to_string(), time: u.time, row: u.row }).collect()
    }

    /// As [`usage::unmeasured`]: a model answered (since `since_ms`), and no tokens are known.
    pub fn unmeasured(&self, name: &str, live: &[(String, Event)], since_ms: Option<i64>) -> Option<usage::Unmeasured> {
        let counted = |p: &Part| !p.usage.is_empty() || (p.talk.is_empty() && !p.resets.is_empty());
        if self.parts.iter().any(counted) || live.iter().any(|(_, e)| e.kind == "usage") {
            return None;
        }
        let told: Vec<Talk> = self.parts.iter().flat_map(|p| p.talk.clone()).chain(talk(live)).collect();
        let told: Vec<Talk> = told.into_iter().filter(|t| since_ms.is_none_or(|c| ts_ms(&t.last) >= c)).collect();
        if told.is_empty() {
            return None;
        }
        let mut branches: Vec<String> = vec![];
        for b in told.into_iter().filter_map(|t| t.branch) {
            if !branches.contains(&b) {
                branches.push(b);
            }
        }
        Some(usage::Unmeasured { session: name.to_string(), branches })
    }

    /// Which steps wrote which lines, of the parts that count.
    pub fn lines(&self, repo: &Repo) -> Vec<Lines> {
        let name = &names(&self.session)[1];
        let mut parts: Vec<Lines> = vec![];
        let mut take = |b: Vec<u8>| {
            if let Ok(r) = parse::<LineRecord>(&b, &self.session) {
                r.parts.into_iter().for_each(|p| merge_lines(&mut parts, p));
            }
        };
        if let Ok(b) = std::fs::read(base(repo).join(&self.source).join(name)) {
            take(b);
        }
        if let Ok(from) = store::by_id(repo, &self.source)
            && let Some(j) = from.refs_repo(repo)
        {
            let specs: Vec<String> = known(j, Ns::Full).iter().map(|c| format!("{c}:{name}")).collect();
            j.git.read_many(&specs).unwrap_or_default().into_iter().flatten().for_each(take);
        }
        parts.retain(|l| self.parts.iter().any(|p| p.first.is(&l.first)));
        parts
    }

    /// The parts there is no journal of, if any.
    fn without_journal(self, repo: &Repo) -> Option<Pruned> {
        let from = store::by_id(repo, &self.source).ok().filter(|s| s.has(repo, &self.session));
        let live = from.and_then(|s| s.events(repo, &self.session).ok());
        let rest = self.beside(live.as_ref().map(|e| e.as_slice())).pruned;
        (!rest.parts.is_empty()).then_some(rest)
    }

    /// For JSON: what is left of it, for a reader who looks for the rest.
    pub fn json(&self, repo: &Repo) -> serde_json::Value {
        serde_json::json!({ "session": self.name(repo), "source": self.source, "pruned": self.when(),
                            "events": self.events() })
    }

    /// When it was last pruned.
    pub fn when(&self) -> &str {
        self.parts.iter().map(|p| p.pruned.as_str()).max().unwrap_or_default()
    }

    pub fn events(&self) -> usize {
        self.parts.iter().map(|p| p.events).sum()
    }
}

/// The sessions that worked on `branch` (`None`: any) whose journals, or a part of them, are gone.
pub(crate) fn gone(repo: &Repo, branch: Option<&str>) -> Vec<Pruned> {
    let found = all(repo).into_iter().filter(|p| branch.is_none_or(|b| p.on(b)));
    found.filter_map(|p| p.without_journal(repo)).collect()
}

/// The pruned session `given` names (an id or a beginning of one, maybe with its source): how it is written.
pub(crate) fn resolve(repo: &Repo, given: &str) -> Option<(String, Pruned)> {
    let (source, want) = store::split(given);
    if want.is_empty() {
        return None;
    }
    let source = source.map(|s| store::by_id(repo, s).map_or(s.to_string(), |f| f.id().to_string()));
    let mut hits = all(repo);
    hits.retain(|p| source.as_ref().is_none_or(|s| *s == p.source) && p.session.starts_with(want));
    if hits.len() > 1 {
        hits.retain(|p| p.session == want);
    }
    if hits.len() != 1 {
        return None;
    }
    let one = hits.remove(0);
    Some((one.name(repo), one))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: u64, time: &str, kind: &str, data: serde_json::Value) -> (String, Event) {
        let v = json!({ "seq": seq, "time": time, "session": "s", "agent": "a", "type": kind, "summary": "",
                        "data": data, "branch": "t" });
        (format!("c{seq}"), serde_json::from_value(v).unwrap())
    }

    fn tokens(n: u64, reset: bool) -> serde_json::Value {
        let mut v = json!({ "rows": [{ "model": "m", "input": n }] });
        if reset {
            v["reset"] = json!(true);
        }
        v
    }

    fn part(evs: &[(String, Event)]) -> Part {
        let (usage, resets) = used(evs);
        Part {
            pruned: "p".into(),
            metadata: false,
            tips: vec![],
            first: first_of(evs).unwrap(),
            last: Mark::of(&evs.last().unwrap().1),
            events: evs.len(),
            agents: vec![],
            tasks: vec![],
            usage,
            resets,
            talk: talk(evs),
        }
    }

    fn total(p: &Beside, live: &[(String, Event)]) -> u64 {
        let live = if p.instead { &[] } else { live };
        p.pruned.entries("s", live).iter().map(|e| e.row.tokens.input).sum()
    }

    #[test]
    fn nothing_is_counted_twice() {
        let old = [
            ev(1, "2026-01-01T00:00:00Z", "message", json!({})),
            ev(2, "2026-01-01T00:01:00Z", "usage", tokens(5, false)),
        ];
        let mut parts = vec![];
        merge_part(&mut parts, part(&old));
        merge_part(&mut parts, part(&old));
        assert_eq!(parts.len(), 1, "a prune that is tried again");
        let gone = Pruned { source: "normal".into(), session: "s".into(), parts };
        assert_eq!(total(&gone.clone().beside(None), &[]), 5);
        assert_eq!(total(&gone.clone().beside(Some(&old)), &old), 5, "the journal is back");
        assert_eq!(total(&gone.clone().beside(Some(&old[..1])), &old[..1]), 5, "an older copy of it");
        // it went on: a journal of its own
        let next = [ev(1, "2026-02-01T00:00:00Z", "usage", tokens(7, false))];
        assert_eq!(total(&gone.clone().beside(Some(&next)), &next), 12);
        // and counted the whole transcript again
        let again = [ev(1, "2026-02-01T00:00:00Z", "usage", tokens(12, true))];
        assert_eq!(total(&gone.beside(Some(&again)), &again), 12);
    }

    #[test]
    fn a_metadata_copy_is_the_same_journal() {
        let full = [
            ev(1, "2026-01-01T00:00:00Z", "thinking", json!({})),
            ev(2, "2026-01-01T00:01:00Z", "usage", tokens(5, false)),
        ];
        let gone = Pruned { source: "normal".into(), session: "s".into(), parts: vec![part(&full)] };
        assert_eq!(total(&gone.beside(Some(&full[1..])), &full[1..]), 5);
    }

    #[test]
    fn lines_are_named_not_told() {
        let lines = ["fn a() {", "    call();", "}"];
        assert_eq!(
            windows(&lines, "    call();", 2),
            [vec!["fn a() {", "call();", "}"], vec!["fn a() {", "call();", "}"]]
        );
        assert_eq!(windows(&lines, "let value = 1;", 1).len(), 1);
        assert_eq!(key(&["x".into()]).len(), KEY);
        assert!(Files::text(b"a\0b").is_none());
        let mut full = Wanted { count: LINES_MAX - 1, ..Wanted::default() };
        full.add("f", vec![vec!["one".into()], vec!["one".into()]]);
        assert!(full.partial && full.count == LINES_MAX && full.files["f"].len() == 1);
    }

    /// A repository with a commit on main.
    struct Project {
        dir: tempfile::TempDir,
        repo: Repo,
        base: String,
    }

    fn envs() -> Vec<(String, String)> {
        let who = ["AUTHOR", "COMMITTER"].map(|w| [("NAME", "T"), ("EMAIL", "t@example.com")].map(|(k, v)| (w, k, v)));
        let who = who.into_iter().flatten().map(|(w, k, v)| (format!("GIT_{w}_{k}"), v.to_string()));
        let config = [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1")];
        config.map(|(k, v)| (k.to_string(), v.to_string())).into_iter().chain(who).collect()
    }

    impl Project {
        fn new() -> Project {
            use crate::repo::{Main, Options};
            let dir = tempfile::tempdir().unwrap();
            let git = Git::with_envs(dir.path(), envs());
            git.run(&["init", "-q", "-b", "main"]).unwrap();
            git.run(&["commit", "-q", "--allow-empty", "-m", "base"]).unwrap();
            let main = Some(Main::Local("main".into()));
            let repo = Repo::open(dir.path(), Options { git_env: envs(), main, ..Options::default() }).unwrap();
            let base = repo.git.rev("HEAD").unwrap();
            Project { dir, repo, base }
        }

        fn put(&self, name: &str, data: &[u8]) {
            std::fs::write(self.dir.path().join(name), data).unwrap();
        }

        fn commit(&self) -> String {
            self.repo.git.run(&["add", "-A"]).unwrap();
            self.repo.git.run(&["commit", "-q", "-m", "work"]).unwrap();
            self.repo.git.rev("HEAD").unwrap()
        }

        /// A step of `t` that leaves the working tree as it is.
        fn step(&self, seq: u64) -> (String, Event) {
            let git = &self.repo.git;
            git.run(&["add", "-A"]).unwrap();
            let tree = git.run(&["write-tree"]).unwrap();
            let (id, mut e) = ev(seq, &format!("2026-01-01T00:0{seq}:00Z"), "tool", json!({ "tool": "Edit" }));
            e.snapshot = Some(git.run(&["commit-tree", tree.trim(), "-p", "HEAD", "-m", "s"]).unwrap().trim().into());
            (id, e)
        }

        /// What stays of the steps `evs` when main went on to the head of the task, `landed`.
        fn lines(&self, evs: &[(String, Event)], landed: &str) -> Lines {
            let m = BranchMeta {
                name: "t".into(),
                base: self.base.clone(),
                head: landed.into(),
                merged_as: Some(landed.into()),
                ..BranchMeta::default()
            };
            let records = BTreeMap::from([("t".to_string(), m)]);
            draft(&self.repo, &Store::Project, evs, false, vec![], &records, "p").unwrap().lines
        }
    }

    /// The step that has the line `text` of `path`.
    fn wrote(l: &Lines, path: &str, text: &str) -> Option<u64> {
        l.steps.iter().find(|s| s.has(path, &key(&[text.to_string()]))).map(|s| s.seq)
    }

    #[test]
    fn a_landing_that_is_not_here_leaves_what_the_session_did() {
        let p = Project::new();
        p.put("f.txt", b"the first line\n");
        let mut evs = vec![p.step(1)];
        p.commit();
        p.put("f.txt", b"the first line\nthe second line\n");
        evs.push(p.step(2));
        let landed = p.commit();
        let of = |l: &Lines| [wrote(l, "f.txt", "the first line"), wrote(l, "f.txt", "the second line")];
        let l = p.lines(&evs, &landed);
        assert_eq!((of(&l), l.partial), ([Some(1), Some(2)], false));
        let l = p.lines(&evs, "1234567890123456789012345678901234567890");
        assert_eq!((of(&l), l.partial), ([Some(1), Some(2)], true));
        // the first snapshot is not here either: the first one that is has them, as `why` would say
        evs[0].1.snapshot = Some("1234567890123456789012345678901234567890".into());
        let l = p.lines(&evs, &landed);
        assert_eq!((of(&l), l.partial), ([Some(2), Some(2)], true));
    }

    #[test]
    fn files_git_shows_no_lines_of() {
        let p = Project::new();
        p.put(".gitattributes", b"*.lock -diff\n");
        p.put("a.lock", b"locked before\n");
        p.put("mode.sh", b"echo the same\n");
        p.commit();
        p.put("a.lock", b"locked before\nlocked by the task\n");
        p.put("image", b"\0\nnot a line of text\n");
        p.put("large", &b"a line of a large file\n".repeat(FILE_MAX / 20));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(p.dir.path().join("mode.sh"), mode).unwrap();
        }
        let evs = [p.step(1)];
        let l = p.lines(&evs, &p.commit());
        // (the attribute is about showing: `why` can be asked about its lines)
        assert_eq!(wrote(&l, "a.lock", "locked by the task"), Some(1), "{l:?}");
        assert!(["image", "large"].iter().all(|f| !l.steps[0].files.contains_key(*f)) && !l.partial, "{l:?}");
    }
}

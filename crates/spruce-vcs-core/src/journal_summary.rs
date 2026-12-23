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
//! refs/spruce/remotes/<remote>/summaries/journal                       that ref as this clone last saw it
//! ```
//!
//! The first kind is written by every prune and never sent. The second is made of what the server had, and goes there
//! in the same atomic push that deletes the journals, so a fresh clone has it.
//!
//! A session may be pruned, go on and be pruned again: its record has a [`Part`] for each journal that was deleted. A
//! part and a journal with the same first event are copies of one another ([`Part::same`]): the longer one counts, and
//! never both. So a prune that is tried again, or a full copy that is fetched again, counts nothing twice.

use crate::error::{Error, INTEGRITY, Result};
use crate::git::Git;
use crate::journal::Event;
use crate::journal_store::{self as store, Store, private_dir};
use crate::meta::{BranchMeta, Status};
use crate::repo::Repo;
use crate::usage::{self, Row};
use crate::util::ts_ms;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const FORMAT: u32 = 1;
/// The refs with the summaries, on a server.
pub(crate) const PREFIX: &str = "refs/spruce/summaries/";
pub(crate) const REF: &str = "refs/spruce/summaries/journal";
/// Files that are larger are not looked at line by line.
const FILE_MAX: usize = 1 << 20;
/// A session keeps no more lines than this.
const LINES_MAX: usize = 100_000;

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
    /// `merged` or `closed`.
    pub status: String,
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
    /// The commits the journal was at (its full ref and its metadata copy).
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
    /// Some steps or files were left out: snapshots that are not here, or too many lines.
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

// ---- making one ----

/// The record of a journal with the events `evs`. `records`: the tasks by name.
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
                status: r.map_or(Status::Open, |m| m.status).as_str().into(),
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
    let lines = lines_of(repo, from, evs, &first, last.seq);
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
const KEY: usize = 12;

/// Names some lines that follow one another without saying what they are.
pub(crate) fn key(window: &[String]) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(window.join("\n").as_bytes());
    h.iter().take(KEY / 2).map(|b| format!("{b:02x}")).collect()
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

/// How often each key is in a file; `None`: it is no text, or too large.
fn keys(data: &[u8]) -> Option<HashMap<String, usize>> {
    if data.len() > FILE_MAX || data.iter().take(8000).any(|b| *b == 0) {
        return None;
    }
    let text = String::from_utf8_lossy(data);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        for w in windows(&lines, l, i + 1) {
            *out.entry(key(&w)).or_default() += 1;
        }
    }
    Some(out)
}

/// A changed file between two trees.
struct Change {
    path: String,
    old: Option<String>,
    new: String,
}

/// Which step of a journal first had which lines: for each branch, each snapshot against the one before it there, the
/// first against the commit it was taken on.
fn lines_of(repo: &Repo, from: &Store, evs: &[(String, Event)], first: &Mark, last: u64) -> Lines {
    let mut out = Lines { first: first.clone(), last, partial: false, steps: vec![] };
    let mut steps: Vec<&Event> = evs.iter().map(|(_, e)| e).filter(|e| e.snapshot.is_some()).collect();
    if !steps.is_empty() {
        steps.sort_by_key(|e| (ts_ms(&e.time), e.seq));
        if try_lines(repo, from, &steps, &mut out).is_err() {
            out.partial = true;
        }
    }
    out
}

fn try_lines(repo: &Repo, from: &Store, steps: &[&Event], out: &mut Lines) -> Result<()> {
    let branch = |e: &Event| e.branch.clone().filter(|b| *b != repo.main);
    let mut snaps: Vec<&str> = steps.iter().filter_map(|e| e.snapshot.as_deref()).collect();
    snaps.dedup();
    let view = match from {
        Store::Project => None,
        Store::Local(l) => Some(l.materialize_trees(&snaps)?),
        Store::Remote(r) => Some(store::View::of(r.dir.join("objects"))),
    };
    let git = store::reading(&repo.git, &view.iter().collect::<Vec<_>>());

    // the tree of each step, and of the commit the first one of each branch was taken on
    let mut begun: HashSet<Option<String>> = HashSet::new();
    let mut names: Vec<String> = vec![];
    for e in steps {
        let snap = e.snapshot.as_deref().unwrap_or_default();
        names.push(snap.to_string());
        let base = begun.insert(branch(e)).then(|| from.base_commit(repo, snap)).flatten();
        names.push(base.unwrap_or_default());
    }
    let trees = trees(&git, &names)?;
    let mut before: HashMap<Option<String>, String> = HashMap::new();
    let mut pairs: Vec<(usize, String, String)> = vec![];
    for (i, e) in steps.iter().enumerate() {
        let Some(tree) = trees[2 * i].clone() else {
            out.partial = true;
            continue;
        };
        match before.insert(branch(e), tree.clone()).or_else(|| trees[2 * i + 1].clone()) {
            Some(old) if old == tree => {}
            Some(old) => pairs.push((i, old, tree)),
            None => out.partial = true, // nothing to compare the first one with
        }
    }
    let changes = changes(&git, &pairs)?;
    let mut cat = git.cat(true)?;
    let mut read = |id: &str| -> Result<Option<Vec<u8>>> {
        if let Store::Local(l) = from
            && let Some(b) = l.odb.read_plain("blob", id)
        {
            return Ok(Some(b));
        }
        cat.read(id, "blob")
    };
    // (branch, path) → how often each line was there at most so far
    let mut seen: HashMap<(Option<String>, String), HashMap<String, usize>> = HashMap::new();
    let mut count = 0;
    for ((i, ..), changed) in pairs.iter().zip(changes) {
        let e = steps[*i];
        let mut files = BTreeMap::new();
        for c in changed {
            let Some(new) = read(&c.new)? else {
                out.partial = true;
                continue;
            };
            let Some(new) = keys(&new) else { continue };
            let known = match seen.entry((branch(e), c.path.clone())) {
                std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
                std::collections::hash_map::Entry::Vacant(v) => {
                    let old = c.old.as_deref().map(&mut read).transpose()?.flatten();
                    v.insert(old.and_then(|o| keys(&o)).unwrap_or_default())
                }
            };
            let mut fresh: Vec<&String> =
                new.iter().filter(|(k, n)| **n > known.get(*k).copied().unwrap_or(0)).map(|(k, _)| k).collect();
            if count + fresh.len() > LINES_MAX {
                out.partial = true;
                continue;
            }
            count += fresh.len();
            fresh.sort();
            if !fresh.is_empty() {
                files.insert(c.path, fresh.into_iter().map(String::as_str).collect::<String>());
            }
            for (k, n) in new {
                let most = known.entry(k).or_default();
                *most = n.max(*most);
            }
        }
        if !files.is_empty() {
            out.steps.push(Step {
                seq: e.seq,
                time: e.time.clone(),
                kind: e.kind.clone(),
                tool: e.data["tool"].as_str().map(String::from),
                branch: branch(e),
                agent: e.agent.clone(),
                files,
            });
        }
    }
    Ok(())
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
        Some(b) => parse(&b, session)?,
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

/// Where the clone keeps the server's summaries (`j`: the repository with the refs of the journals).
pub(crate) fn tracking(j: &Repo) -> String {
    format!("refs/spruce/remotes/{}/summaries/journal", j.remote)
}

/// The refspec that brings them.
pub(crate) fn refspec(j: &Repo) -> String {
    format!("+{PREFIX}*:refs/spruce/remotes/{}/summaries/*", j.remote)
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

fn records_at(j: &Repo, commit: &str) -> Result<Vec<Record>> {
    let files = files_at(j, commit)?;
    let of: Vec<(&str, &String)> = files.iter().filter_map(|(n, id)| Some((n.strip_suffix(".json")?, id))).collect();
    let blobs = j.git.read_many(&of.iter().map(|(_, id)| id.to_string()).collect::<Vec<_>>())?;
    Ok(of.iter().zip(blobs).filter_map(|((s, _), b)| parse(&b?, s).ok()).collect())
}

/// The commits of the journals that were pruned on the server: this clone does not send them there again.
pub(crate) fn pruned_there(j: &Repo) -> HashSet<String> {
    let Some(c) = j.git.rev(&tracking(j)) else { return HashSet::new() };
    let all = records_at(j, &c).unwrap_or_default();
    all.into_iter().flat_map(|r| r.parts).flat_map(|p| p.tips).collect()
}

/// A commit with the server's summaries and these ones, after the one this clone last saw there (also returned).
/// Nothing names it yet.
pub(crate) fn commit_with(
    j: &Repo,
    source: &str,
    drafts: &[(String, Draft)],
    now_ms: i64,
) -> Result<(String, Option<String>)> {
    crate::journal_spool::fault("server-summary")?;
    let old = j.git.rev(&tracking(j));
    let mut files = match &old {
        Some(c) => files_at(j, c)?,
        None => BTreeMap::new(),
    };
    for (session, draft) in drafts {
        let names = names(session);
        let ids: Vec<Option<String>> = names.iter().map(|n| files.get(n).cloned()).collect();
        let known: Vec<String> = ids.iter().flatten().cloned().collect();
        let mut blobs = j.git.read_many(&known)?.into_iter();
        let mut read = |id: &Option<String>| match id {
            // (one that is named and not here must not be written over)
            Some(_) => blobs.next().flatten().map(Some).ok_or_else(|| unreadable(session)),
            None => Ok(None),
        };
        let old = [read(&ids[0])?, read(&ids[1])?];
        for (name, bytes) in names.into_iter().zip(joined(source, session, old, draft)?) {
            j.check_record("journal-summary.json", &bytes, "")?;
            files.insert(name, j.write_blob(&bytes)?);
        }
    }
    let tree = j.write_tree(&files.into_iter().collect::<Vec<_>>())?;
    let parent = old.iter().map(|p| format!("parent {p}\n")).collect::<String>();
    let who = format!("spruce <spruce@journal> {} +0000", now_ms.div_euclid(1000).max(0));
    let raw = format!("tree {tree}\n{parent}author {who}\ncommitter {who}\n\n{} pruned session(s)\n", drafts.len());
    let commit = match &j.odb {
        Some(o) => o.write("commit", raw.as_bytes())?,
        None => j.git.write_raw("commit", raw.as_bytes())?,
    };
    Ok((commit, old))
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
    let mut take = |source: &str, r: Record| {
        let parts = found.entry((source.to_string(), r.session)).or_default();
        r.parts.into_iter().for_each(|p| merge_part(parts, p));
    };
    for dir in std::fs::read_dir(base(repo)).into_iter().flatten().flatten() {
        let source = dir.file_name().to_string_lossy().into_owned();
        for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Some(session) = name.strip_suffix(".json") else { continue };
            if let Some(r) = std::fs::read(f.path()).ok().and_then(|b| parse(&b, session).ok()) {
                take(&source, r);
            }
        }
    }
    for from in store::all(repo) {
        let Some(j) = from.refs_repo(repo) else { continue };
        let Some(c) = j.git.rev(&tracking(j)) else { continue };
        records_at(j, &c).unwrap_or_default().into_iter().for_each(|r| take(from.id(), r));
    }
    found.into_iter().map(|((source, session), parts)| Pruned { source, session, parts }).collect()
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
            && let Some(c) = j.git.rev(&tracking(j))
            && let Some(b) = j.git.read_many(&[format!("{c}:{name}")]).ok().and_then(|mut v| v.pop().flatten())
        {
            take(b);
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
        assert!(keys(b"a\0b").is_none());
        assert_eq!(keys(b"let value = 1;\nlet value = 1;\n").unwrap()[&key(&["let value = 1;".into()])], 2);
    }
}

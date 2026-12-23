//! `spruce journal prune` (drop journals of finished work) and `spruce journal stats`.
//!
//! A prune works on one journal source ([`crate::journal_store`]): the active one, or another one of this clone. With
//! `--remote` it is always the active one, on its own remote: the project's with `journal.mode = "normal"`, the
//! journal repository with `remote`. The background prune ([`crate::journal_gc`]) uses the same rules and the same way
//! of deleting: [`evaluate`] says which sessions may go at all, [`choose`] which of them do (by age, then by size), and
//! [`save_summaries`], [`delete_there`] and [`delete_here`] do it.
//!
//! What may be lost is never deleted. A session stays while it is marked keep, a task of it is open or unknown here, a
//! step of it waits to be published, some of it cannot be read, or the server has it without its last steps. Before its
//! journal goes, what `usage` and `why` need of it is written down ([`crate::journal_summary`]); when that fails, it
//! stays. All of this is looked at again, with everyone who writes to the source kept out, right before the deletion.

use crate::error::{Error, GENERAL, LOCKED, Result, USAGE};
use crate::git::Git;
use crate::journal::{self, Events, PREFIX};
use crate::journal_cache::{self as cache, Want};
use crate::journal_dest as dest;
use crate::journal_spool::{self, Spool, fault, hash16};
use crate::journal_store::{self as store, Left, LocalStore, Store};
use crate::journal_summary::{self as summary, Draft};
use crate::journal_sync::{self as sync, BOTH, META_PREFIX, Ns};
use crate::meta::{self, BranchMeta, Status};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::ts_ms;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

pub const DEFAULT_AGE: &str = "30d";

/// How long a prune waits for those who publish steps, and for another prune.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// "30d", "12h", "2w", "90m", "45s"; a bare number is days. Milliseconds.
pub fn parse_age(s: &str) -> Result<i64> {
    let bad = || Error::new(USAGE, "bad_age", format!("bad age '{s}' (examples: 30d, 12h, 2w)"));
    let t = s.trim();
    let (num, unit) = t.find(|c: char| !c.is_ascii_digit()).map(|i| t.split_at(i)).unwrap_or((t, "d"));
    let n: i64 = num.parse().map_err(|_| bad())?;
    let secs = match unit {
        "s" => 1,
        "m" | "min" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        _ => return Err(bad()),
    };
    Ok(n.saturating_mul(secs).saturating_mul(1000))
}

pub(crate) fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

// ---- which sessions may go ----

/// Where a prune deletes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Side {
    /// In this clone.
    Here,
    /// Here and on the server (`--remote`).
    Both,
    /// On the server only.
    Server,
}

/// A copy of a journal: a ref here, or one of the server as this clone knows it.
struct Copy {
    refname: String,
    commit: String,
    /// It is this clone's own (else a remote-tracking ref).
    here: bool,
    ns: Ns,
    evs: Events,
    /// Every event of it could be read.
    whole: bool,
}

impl Copy {
    fn last_seq(&self) -> u64 {
        self.evs.last().map_or(0, |(_, e)| e.seq)
    }
}

/// Why a session stays: a word for programs, and for people.
#[derive(Clone, Debug)]
pub(crate) struct Keep {
    pub kind: &'static str,
    pub why: String,
}

impl Keep {
    pub fn new(kind: &'static str, why: impl Into<String>) -> Keep {
        Keep { kind, why: why.into() }
    }
}

/// A session and what prune thinks of it.
pub(crate) struct Verdict {
    pub session: String,
    copies: Vec<Copy>,
    branches: Vec<String>,
    /// The records of its finished tasks: (task, commit).
    records: Vec<(String, String)>,
    last: String,
    last_ms: i64,
    events: usize,
    /// How many steps wait to be published.
    waiting: usize,
    /// Since when nothing happens in it: its last event, or the end of the last of its tasks when that was later.
    idle_ms: i64,
    /// Why the session stays; `None` = nothing speaks against pruning it.
    pub keep: Option<Keep>,
    /// Which limit takes it: `age` or `size`.
    pub because: Option<&'static str>,
    /// What its deletion gives back, when that was measured.
    pub bytes: Option<u64>,
    /// The journal is deleted.
    pub gone: bool,
}

impl Verdict {
    /// It is to be deleted.
    pub fn goes(&self) -> bool {
        self.keep.is_none() && self.because.is_some()
    }

    /// The server has it, as far as this clone knows.
    fn on_remote(&self) -> bool {
        self.copies.iter().any(|c| !c.here)
    }

    pub fn json(&self) -> Value {
        json!({ "session": self.session, "branches": self.branches, "last": self.last, "events": self.events,
                "pending": self.waiting, "on_remote": self.on_remote(),
                "reason": self.keep.as_ref().map(|k| &k.why), "kind": self.keep.as_ref().map(|k| k.kind),
                "because": self.because.filter(|_| self.keep.is_none()), "idle_since": iso(self.idle_ms) })
    }

    /// [`Verdict::json`] with what the background prune knows more.
    pub fn json_at(&self, place: &str) -> Value {
        let mut v = self.json();
        v["where"] = json!(place);
        v["bytes"] = json!(self.bytes);
        v
    }

    /// For the audit record: nothing of what was said or done in the session.
    pub fn noted(&self, place: &str) -> Value {
        json!({ "session": self.session, "where": place, "events": self.events, "bytes": self.bytes,
                "reason": self.because })
    }

    pub fn line(&self, verb: &str) -> String {
        let br = if self.branches.is_empty() { "-".into() } else { self.branches.join(",") };
        let bytes = self.bytes.map(|b| format!("  {}", human_size(b))).unwrap_or_default();
        format!("  {verb:<11} {}  {br}  last {}  {} events{bytes}\n", self.session, self.last, self.events)
    }

    /// Stay after all.
    fn stays(&mut self, kind: &'static str, why: impl Into<String>) {
        self.keep = Some(Keep::new(kind, why));
    }
}

/// How the sessions are looked at.
#[derive(Clone, Copy)]
pub(crate) struct Rules {
    pub side: Side,
    /// The background prune: only sessions with a task, and nothing the server has another version of.
    pub auto: bool,
}

/// Look at every session of `from` with a journal where the prune deletes. What is left without a reason to stay may
/// go: every task it worked on is merged or closed, nothing of it waits, and all of it can be read. Events on main or
/// outside a task don't hold a session back; an unknown task does.
pub(crate) fn evaluate(repo: &Repo, from: &Store, rules: Rules) -> Vec<Verdict> {
    let spool = Spool::of(repo, from);
    let waiting = spool.waiting();
    let mut queued: BTreeMap<String, Vec<(String, journal::Event)>> = BTreeMap::new();
    if waiting.as_ref().is_ok_and(|w| !w.is_empty()) {
        for (entry, step) in spool.steps(None) {
            queued.entry(step.session.clone()).or_default().push((entry.name, step.event(None, None, false)));
        }
    }
    let (found, unsent) = copies(repo, from, rules);
    let mut found: Vec<(String, Vec<Copy>)> = found.into_iter().collect();
    if rules.side != Side::Server {
        // sessions of which there is nothing but steps that wait
        let only: Vec<String> = queued.keys().filter(|s| !found.iter().any(|(f, _)| f == *s)).cloned().collect();
        found.extend(only.into_iter().map(|s| (s, vec![])));
    }
    let tasks = Tasks::new(repo);
    let judge = |(session, copies): (String, Vec<Copy>)| {
        let mut v = Verdict {
            waiting: waiting.as_ref().map_or(0, |w| w.get(&hash16(&session)).copied().unwrap_or(0)),
            events: copies.iter().map(|c| c.evs.len()).max().unwrap_or(0),
            branches: vec![],
            records: vec![],
            last: String::new(),
            last_ms: i64::MIN,
            idle_ms: 0,
            keep: None,
            because: None,
            bytes: None,
            gone: false,
            session,
            copies,
        };
        let (mut branches, mut kept) = (BTreeSet::new(), false);
        let more = queued.get(&v.session).into_iter().flatten();
        for (_, e) in v.copies.iter().flat_map(|c| c.evs.iter()).chain(more) {
            kept |= e.keep;
            if let Some(b) = e.branch.as_ref().filter(|b| **b != repo.main) {
                branches.insert(b.clone());
            }
            let t = ts_ms(&e.time);
            if t > v.last_ms {
                (v.last_ms, v.last) = (t, e.time.clone());
            }
        }
        v.idle_ms = v.last_ms;
        v.keep = protected(&mut v, &branches, kept, &tasks, rules);
        if v.keep.is_none() && waiting.is_err() {
            v.stays("pending", "the steps that wait to be written cannot be read");
        }
        if v.keep.is_none() && unsent.contains(&v.session) {
            v.stays("unsent", "it has steps that were not pushed yet");
        }
        v.branches = branches.into_iter().collect();
        v
    };
    found.into_iter().map(judge).collect()
}

/// What of the session itself speaks against deleting it.
fn protected(v: &mut Verdict, branches: &BTreeSet<String>, kept: bool, tasks: &Tasks, rules: Rules) -> Option<Keep> {
    if kept {
        return Some(Keep::new("keep", "marked keep"));
    }
    for b in branches {
        match tasks.of(b) {
            Some((m, commit)) if m.status != Status::Open => v.records.push((b.clone(), commit)),
            Some(_) => return Some(Keep::new("open", format!("branch {b} is open"))),
            None => return Some(Keep::new("unknown", format!("branch {b} is unknown here"))),
        }
    }
    if v.waiting > 0 {
        return Some(Keep::new("pending", format!("{} step(s) wait to be written", v.waiting)));
    }
    if v.events == 0 {
        return Some(Keep::new("unreadable", "no readable events"));
    }
    if v.copies.iter().any(|c| !c.whole) {
        return Some(Keep::new("unreadable", "some of its events cannot be read"));
    }
    if rules.auto && branches.is_empty() {
        return Some(Keep::new("no_task", "it belongs to no task"));
    }
    None
}

/// The records of the tasks: all of them read at once; when one of them cannot be read, each by itself.
struct Tasks<'a> {
    repo: &'a Repo,
    all: std::cell::OnceCell<Option<HashMap<String, (BranchMeta, String)>>>,
}

impl Tasks<'_> {
    fn new(repo: &Repo) -> Tasks<'_> {
        Tasks { repo, all: Default::default() }
    }

    fn of(&self, branch: &str) -> Option<(BranchMeta, String)> {
        let list = || {
            let all = meta::list(&self.repo.git).ok()?;
            Some(all.into_iter().map(|(m, c)| (m.name.clone(), (m, c))).collect())
        };
        match self.all.get_or_init(list) {
            Some(all) => all.get(branch).cloned(),
            None => meta::read(&self.repo.git, branch).ok().flatten(),
        }
    }
}

/// The copies of each session's journal, and the sessions with something a push would still send.
fn copies(repo: &Repo, from: &Store, rules: Rules) -> (BTreeMap<String, Vec<Copy>>, BTreeSet<String>) {
    let mut found: BTreeMap<String, Vec<Copy>> = BTreeMap::new();
    if let Store::Local(l) = from {
        for s in l.names() {
            let (steps, evs) = (l.steps(&s), l.events(&s));
            let whole =
                evs.as_ref().is_ok_and(|e| e.len() == steps.len()) && steps.iter().copied().eq(1..=steps.len() as u64);
            let evs = evs.unwrap_or_default();
            let commit = evs.last().map(|(id, _)| id.clone()).unwrap_or_default();
            found.insert(s, vec![Copy { refname: String::new(), commit, here: true, ns: Ns::Full, evs, whole }]);
        }
        return (found, BTreeSet::new());
    }
    let Some(j) = from.refs_repo(repo) else { return (found, BTreeSet::new()) };
    let prefixes: Vec<(Ns, bool, String)> = BOTH
        .iter()
        .map(|ns| (*ns, true, ns.local().to_string()))
        .chain(BOTH.iter().map(|ns| (*ns, false, ns.tracking(j))))
        .collect();
    let lists = sync::list_all(j, &prefixes.iter().map(|(.., p)| p.clone()).collect::<Vec<_>>());
    // a journal elsewhere is evidence for one that is where the prune deletes
    let there = |s: &String| match rules.side {
        Side::Here => lists[0].contains_key(s) || lists[1].contains_key(s),
        Side::Server => lists[2].contains_key(s) || lists[3].contains_key(s),
        Side::Both => true,
    };
    let mut refs: BTreeMap<&String, Vec<(usize, &String)>> = BTreeMap::new();
    for (i, list) in lists.iter().enumerate() {
        for (s, c) in list.iter().filter(|(s, _)| there(s)) {
            refs.entry(s).or_default().push((i, c));
        }
    }
    let all: Vec<(&String, usize, &String)> =
        refs.iter().flat_map(|(s, of)| of.iter().map(move |(i, c)| (*s, *i, *c))).collect();
    let wants: Vec<Want> = all
        .iter()
        .map(|(s, i, c)| Want { refname: format!("{}{s}", prefixes[*i].2), commit: c.to_string(), seq: None })
        .collect();
    for (((s, i, _), want), evs) in all.iter().zip(&wants).zip(cache::read(j, &wants)) {
        let (ns, here, _) = &prefixes[*i];
        let evs = evs.ok();
        let whole = evs.as_ref().is_some_and(|evs| {
            let mut last = 0;
            // (a metadata copy leaves some events out)
            let next = |e: &journal::Event| {
                let ok = if *ns == Ns::Full { e.seq == last + 1 } else { e.seq > last };
                last = e.seq;
                ok
            };
            !evs.is_empty() && evs.iter().map(|(_, e)| e).all(next)
        });
        found.entry(s.to_string()).or_default().push(Copy {
            refname: want.refname.clone(),
            commit: want.commit.clone(),
            here: *here,
            ns: *ns,
            evs: evs.unwrap_or_default(),
            whole,
        });
    }
    let sends = match from {
        Store::Project => store::in_project(repo) && repo.has_remote() && !repo.local_records(),
        Store::Remote(r) => r.dest.is_some(),
        Store::Local(_) => false,
    };
    let mut unsent = BTreeSet::new();
    if sends {
        unsent = sync::unsent(j, &repo.config.journal.push, &lists[0], &lists[2], &lists[3]);
        // one the server never had is this clone's own affair: by itself spruce keeps it (`Server::confirm`), a person
        // may delete it
        unsent.retain(|s| lists[2].contains_key(s) || lists[3].contains_key(s));
        // the server may be ahead of this clone
        unsent.retain(|s| !lists[2].get(s).is_some_and(|t| j.git.is_ancestor(&lists[0][s], t)));
    }
    if rules.side == Side::Server {
        // the journal here and the one there went apart
        for (s, c) in lists[0].iter().filter(|(s, _)| lists[2].contains_key(*s)) {
            if lists[2][s] != *c && !j.git.is_ancestor(c, &lists[2][s]) {
                unsent.insert(s.clone());
            }
        }
    }
    (found, unsent)
}

// ---- which of them go ----

/// The limits of one prune. `None`: there is no such limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Limits {
    pub age_ms: Option<i64>,
    pub max_bytes: Option<u64>,
}

/// The space journals take, before and after a prune.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Space {
    pub limit: Option<u64>,
    pub size: u64,
    /// When all that was chosen is gone.
    pub after: u64,
}

impl Space {
    pub fn json(&self) -> Value {
        json!({ "limit_bytes": self.limit, "size_bytes": self.size, "estimated_bytes": self.size - self.after,
                "size_after_bytes": self.after, "unavoidable_excess_bytes": self.excess() })
    }

    /// What stays over the limit: it belongs to sessions that must not go.
    pub fn excess(&self) -> u64 {
        self.limit.map_or(0, |l| self.after.saturating_sub(l))
    }
}

/// Choose what goes, among the sessions nothing speaks against: those idle for the age, then the ones idle for longest
/// until the journals take no more than the limit. `exact`: when each task ended is looked up for all of them, and
/// their bytes are measured.
pub(crate) fn choose(
    repo: &Repo,
    from: &Store,
    side: Side,
    all: &mut [Verdict],
    limits: Limits,
    now: i64,
    exact: bool,
) -> Result<Option<Space>> {
    settle_idle(repo, all, limits.age_ms, now, exact);
    let mut order: Vec<usize> = (0..all.len()).filter(|&i| all[i].keep.is_none()).collect();
    order.sort_by(|&a, &b| (all[a].idle_ms, &all[a].session).cmp(&(all[b].idle_ms, &all[b].session)));
    // (written so that no time, however far off, overflows)
    let old = |v: &Verdict| limits.age_ms.is_some_and(|a| now.saturating_sub(v.idle_ms) >= a);
    let aged: Vec<usize> = order.iter().copied().filter(|&i| old(&all[i])).collect();
    aged.iter().for_each(|&i| all[i].because = Some("age"));
    let mut space = None;
    if exact {
        let size = total(repo, from, side)?;
        let mut weights = Weights::of(repo, from, side, all, &aged)?;
        let mut after = size;
        for &i in &aged {
            let bytes = weights.remove(i);
            all[i].bytes = Some(bytes);
            after = after.saturating_sub(bytes);
        }
        if let Some(max) = limits.max_bytes.filter(|m| after > *m) {
            // what two of them share goes with the last one: all that may go are weighed together
            weights = Weights::of(repo, from, side, all, &order)?;
            after = size;
            for i in aged.iter().copied().chain(order.iter().copied().filter(|i| !aged.contains(i))) {
                if all[i].because.is_none() && after <= max {
                    break;
                }
                let bytes = weights.remove(i);
                all[i].because = all[i].because.or(Some("size"));
                all[i].bytes = Some(bytes);
                after = after.saturating_sub(bytes);
            }
        }
        space = Some(Space { limit: limits.max_bytes, size, after });
    }
    for v in all.iter_mut().filter(|v| v.keep.is_none() && v.because.is_none()) {
        let why = match v.idle_ms > v.last_ms {
            true => format!("its task ended {}", iso(v.idle_ms)),
            false => format!("active since {}", v.last),
        };
        v.stays("recent", why);
    }
    Ok(space)
}

/// Find when the last task of each session ended ([`Verdict::idle_ms`]). Without `exact`, only where the age depends on
/// it.
fn settle_idle(repo: &Repo, all: &mut [Verdict], age_ms: Option<i64>, now: i64, exact: bool) {
    let old = |t: i64| age_ms.is_some_and(|a| now.saturating_sub(t) >= a);
    let mut ask: Vec<&mut Verdict> =
        all.iter_mut().filter(|v| v.keep.is_none() && !v.records.is_empty() && (exact || old(v.last_ms))).collect();
    if ask.is_empty() {
        return;
    }
    // when each record was last written: its task ended then or before
    let format = "--format=%(objectname) %(committerdate:unix)";
    let said = repo.git.run(&["for-each-ref", format, "refs/spruce/branches/"]).unwrap_or_default();
    let written: HashMap<&str, i64> = said
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter_map(|(c, t)| Some((c, t.parse::<i64>().ok()? * 1000)))
        .collect();
    let mut ended: HashMap<String, i64> = HashMap::new();
    for v in &mut ask {
        // (a record that changed since it was read: the prune finds out before it deletes)
        let latest = v.records.iter().map(|(_, c)| written.get(c.as_str()).copied().unwrap_or(now)).max();
        let latest = latest.unwrap_or(i64::MIN).max(v.last_ms);
        if !exact && old(latest) {
            v.idle_ms = latest;
            continue;
        }
        for (_, c) in &v.records {
            let at = *ended.entry(c.clone()).or_insert_with(|| {
                completed(&repo.git, c).unwrap_or_else(|| written.get(c.as_str()).copied().unwrap_or(now))
            });
            v.idle_ms = v.idle_ms.max(at);
        }
    }
}

/// When the task whose record is at `commit` was merged or closed: the record may have changed after that.
fn completed(git: &Git, commit: &str) -> Option<i64> {
    let mut found = None;
    let mut seen = 0;
    // (the first record of a task follows a commit of the project: that history is not walked)
    for count in [32, 1024] {
        let (skip, n) = (format!("--skip={seen}"), format!("--max-count={count}"));
        let log = git.run(&["log", "--first-parent", "--format=%H %ct", &skip, &n, commit, "--"]).ok()?;
        let all: Vec<(&str, i64)> =
            log.lines().filter_map(|l| l.split_once(' ')).filter_map(|(c, t)| Some((c, t.parse().ok()?))).collect();
        let specs: Vec<String> = all.iter().map(|(c, _)| format!("{c}:branch.toml")).collect();
        for ((_, t), blob) in all.iter().zip(git.read_many(&specs).ok()?) {
            let record = blob.and_then(|b| toml::from_str::<BranchMeta>(&String::from_utf8_lossy(&b)).ok());
            match record {
                Some(m) if m.status != Status::Open => found = Some(t * 1000),
                _ => return found,
            }
        }
        if all.len() < count {
            return found;
        }
        seen += count;
    }
    found
}

// ---- how much they take ----

/// The refs whose journals are counted.
fn globs(j: &Repo, side: Side) -> [String; 2] {
    let of = |ns: Ns| match side {
        Side::Server => ns.tracking(j),
        _ => ns.local().to_string(),
    };
    [Ns::Full, Ns::Meta].map(|ns| of(ns).trim_end_matches('/').to_string())
}

/// Bytes of the journals of a source here, or on its server, as `spruce journal stats` counts them.
pub(crate) fn total(repo: &Repo, from: &Store, side: Side) -> Result<u64> {
    if let Store::Local(l) = from {
        return Ok(l.size());
    }
    let Some(j) = from.refs_repo(repo) else { return Ok(0) };
    try_disk_usage(j, &globs(j, side).each_ref().map(String::as_str))
}

/// What the deletion of sessions gives back: what none of the others, and nothing of the code, needs.
struct Weights {
    /// The contents only sessions of this list have: how many of those still do, and their bytes.
    shared: HashMap<String, (usize, u64)>,
    /// The contents of each session, and the bytes that are its own.
    of: HashMap<usize, (Vec<String>, u64)>,
}

impl Weights {
    fn of(repo: &Repo, from: &Store, side: Side, all: &[Verdict], list: &[usize]) -> Result<Weights> {
        let mut w = Weights { shared: HashMap::new(), of: HashMap::new() };
        if list.is_empty() {
            return Ok(w);
        }
        let ours: HashSet<&str> = list.iter().map(|&i| all[i].session.as_str()).collect();
        if let Store::Local(l) = from {
            let snaps = |evs: &Events| evs.iter().filter_map(|(_, e)| e.snapshot.clone()).collect::<Vec<_>>();
            let mut rest = Spool::of(repo, from).snapshots()?;
            for s in l.names().iter().filter(|s| !ours.contains(s.as_str())) {
                rest.extend(snaps(&l.events(s)?));
            }
            let rest = l.reached(rest);
            for &i in list {
                let evs = all[i].copies.first().map(|c| snaps(&c.evs)).unwrap_or_default();
                let mine = l.reached(evs);
                let mine: Vec<(String, &str)> = mine.into_iter().filter(|(id, _)| !rest.contains_key(id)).collect();
                for (id, kind) in &mine {
                    w.shared.entry(id.clone()).or_insert_with(|| (0, l.content_bytes(kind, id))).0 += 1;
                }
                let ids = mine.into_iter().map(|(id, _)| id).collect();
                w.of.insert(i, (ids, l.steps_bytes(&all[i].session)));
            }
            return Ok(w);
        }
        let Some(j) = from.refs_repo(repo) else { return Ok(w) };
        let mut args = vec!["for-each-ref".to_string(), "--format=^%(objectname)".into()];
        args.extend(CODE.map(|(_, prefix)| prefix.to_string()));
        let code = j.git.run_owned(&args)?;
        let reach = |tips: Vec<String>| -> Result<Vec<String>> {
            if tips.is_empty() {
                return Ok(vec![]);
            }
            let ask = format!("{}\n{code}\n", tips.join("\n"));
            let said =
                j.git.run_input(&["rev-list", "--objects", "--no-object-names", "--stdin"], Some(ask.as_bytes()))?;
            Ok(said.lines().map(String::from).collect())
        };
        let lists = sync::list_all(j, &globs(j, side).map(|g| format!("{g}/")));
        let rest = lists.iter().flatten().filter(|(s, _)| !ours.contains(s.as_str())).map(|(_, c)| c.clone());
        let rest: HashSet<String> = reach(rest.collect())?.into_iter().collect();
        for &i in list {
            let tips = all[i].copies.iter().filter(|c| c.here != (side == Side::Server)).map(|c| c.commit.clone());
            let ids: Vec<String> = reach(tips.collect())?.into_iter().filter(|id| !rest.contains(id)).collect();
            ids.iter().for_each(|id| w.shared.entry(id.clone()).or_default().0 += 1);
            w.of.insert(i, (ids, 0));
        }
        let ask: String = w.shared.keys().map(|id| format!("{id}\n")).collect();
        let check = "--batch-check=%(objectname) %(objectsize:disk)";
        let said = j.git.run_input(&["cat-file", "--buffer", check], Some(ask.as_bytes()))?;
        for (id, size) in said.lines().filter_map(|l| l.split_once(' ')) {
            if let (Some(s), Ok(n)) = (w.shared.get_mut(id), size.parse()) {
                s.1 = n;
            }
        }
        Ok(w)
    }

    /// The bytes that go when this session goes too, after those that were asked for before.
    fn remove(&mut self, i: usize) -> u64 {
        let Some((ids, mut bytes)) = self.of.remove(&i) else { return 0 };
        for id in ids {
            if let Some((n, size)) = self.shared.get_mut(&id) {
                *n -= 1;
                if *n == 0 {
                    bytes += *size;
                }
            }
        }
        bytes
    }
}

// ---- the server ----

/// What the server of a source has at this moment: session or task → commit.
pub(crate) struct Server {
    full: BTreeMap<String, String>,
    meta: BTreeMap<String, String>,
    records: BTreeMap<String, String>,
}

const RECORDS: &str = "refs/spruce/branches/";

/// Ask the active source's own server what it has. Nothing is fetched and no ref here changes.
pub(crate) fn ask_server(repo: &Repo, from: &Store) -> Result<Server> {
    let none = || Error::new(crate::error::NETWORK, "no_server", "there is no server that could have it");
    let list = |git: &Git, address: &str, prefixes: &[&str]| -> Result<Vec<BTreeMap<String, String>>> {
        let mut args: Vec<String> = ["ls-remote", "--quiet", address].map(String::from).to_vec();
        args.extend(prefixes.iter().map(|p| format!("{p}*")));
        let said = git.run_owned(&args)?;
        let mut maps = vec![BTreeMap::new(); prefixes.len()];
        for (c, r) in said.lines().filter_map(|l| l.split_once('\t')) {
            if let Some((i, s)) = prefixes.iter().enumerate().find_map(|(i, p)| Some((i, r.strip_prefix(p)?))) {
                maps[i].insert(s.to_string(), c.to_string());
            }
        }
        Ok(maps)
    };
    let mut maps = match from {
        Store::Local(_) => return Err(none()),
        Store::Project if !repo.has_remote() => return Err(none()),
        Store::Project => list(&repo.git, &repo.remote, &[PREFIX, META_PREFIX, RECORDS])?,
        Store::Remote(r) => {
            let to = sync::address(repo, r)?;
            let mut maps = list(&r.repo.git, &to, &[PREFIX, META_PREFIX]).map_err(dest::scrub_error)?;
            let tasks = repo.has_remote() && !repo.local_records();
            maps.extend(if tasks { list(&repo.git, &repo.remote, &[RECORDS])? } else { vec![BTreeMap::new()] });
            maps
        }
    };
    let mut next = || maps.remove(0);
    Ok(Server { full: next(), meta: next(), records: next() })
}

impl Server {
    /// Why the journal here must not go: the server does not have all of it, or knows more of its tasks. (A metadata
    /// copy there is not the journal.)
    fn lacks(&self, j: &Repo, v: &Verdict) -> Option<Keep> {
        let Some(there) = self.full.get(&v.session) else {
            return Some(match self.meta.contains_key(&v.session) {
                true => Keep::new("metadata_only", "the server has only its metadata copy"),
                false => Keep::new("not_on_server", "the server does not have it"),
            });
        };
        let held = |c: &Copy| c.commit == *there || j.git.is_ancestor(&c.commit, there);
        let ours = v.copies.iter().filter(|c| c.here && c.ns == Ns::Full);
        if !ours.clone().all(held) {
            return Some(Keep::new("not_on_server", "the server has another version of it"));
        }
        // the end of the journal there, as far as it was read here
        let full = v.copies.iter().filter(|c| c.ns == Ns::Full && (c.here || c.commit == *there));
        let known = full.map(Copy::last_seq).max().unwrap_or(0);
        if v.copies.iter().any(|c| c.here && c.ns == Ns::Meta && c.last_seq() > known) {
            return Some(Keep::new("not_on_server", "what the server has of it is not known here"));
        }
        let changed = v.records.iter().find(|(b, c)| self.records.get(b).is_some_and(|there| there != c));
        changed.map(|(b, _)| Keep::new("unknown", format!("branch {b} is another one on the server")))
    }

    /// Keep the sessions the server does not have as they are here.
    pub fn confirm(&self, repo: &Repo, from: &Store, all: &mut [Verdict]) {
        let Some(j) = from.refs_repo(repo) else { return };
        for v in all.iter_mut().filter(|v| v.keep.is_none()) {
            v.keep = self.lacks(j, v);
        }
    }
}

// ---- deleting ----

/// The lock of the one prune that may run in all worktrees of a repository. `None`: another one runs.
pub(crate) fn only_one(repo: &Repo, patience: std::time::Duration) -> Result<Option<std::fs::File>> {
    let dir = repo.common_dir.join("spruce");
    std::fs::create_dir_all(&dir)?;
    journal_spool::lock(&dir.join("journal-prune.lock"), patience)
}

/// What an earlier step of a prune hands to a later one.
#[derive(Default)]
pub(crate) struct Deleted {
    pub state_files: usize,
    /// What is still on disk.
    pub left: Vec<Left>,
    /// Sessions that were not as judged any more.
    pub changed: usize,
    /// Sessions whose summary could not be written, and why.
    pub unsaved: Option<Error>,
}

/// The copy that says most of a session, of those `which` takes.
fn fullest(v: &Verdict, which: impl Fn(&Copy) -> bool) -> Option<&Copy> {
    v.copies.iter().filter(|c| which(c)).max_by_key(|c| (c.last_seq(), c.ns == Ns::Full, c.here))
}

/// The summary of a session, made of the copy `c`.
fn draft(repo: &Repo, from: &Store, tasks: &Tasks, v: &Verdict, c: &Copy, now: i64) -> Result<Draft> {
    let records = v.records.iter().filter_map(|(b, _)| Some((b.clone(), tasks.of(b)?.0))).collect();
    let mut tips: Vec<String> = v.copies.iter().map(|c| c.commit.clone()).collect();
    tips.sort();
    tips.dedup();
    summary::draft(repo, from, &c.evs, c.ns == Ns::Meta, tips, &records, &iso(now))
}

/// Write down what stays of the sessions whose journal goes from this clone. One that cannot be written keeps its
/// journal.
pub(crate) fn save_summaries(repo: &Repo, from: &Store, all: &mut [Verdict], now: i64, done: &mut Deleted) {
    let tasks = Tasks::new(repo);
    for v in all.iter_mut().filter(|v| v.goes()) {
        let Some(c) = fullest(v, |_| true).filter(|_| v.copies.iter().any(|c| c.here)) else { continue };
        let saved = draft(repo, from, &tasks, v, c, now).and_then(|d| summary::save(repo, from.id(), &v.session, &d));
        if let Err(e) = saved {
            v.stays("summary_failed", "what has to stay of it could not be written");
            done.unsaved = Some(e);
        }
    }
}

/// The session is still what was judged: no step waits, no journal and no record of a task moved.
fn unchanged(repo: &Repo, from: &Store, spool: &Spool, v: &Verdict) -> bool {
    let same = match (from, from.refs_repo(repo)) {
        (Store::Local(l), _) => l.last(&v.session) == v.copies.first().map(Copy::last_seq),
        (_, Some(j)) => BOTH.iter().all(|ns| {
            let was = v.copies.iter().find(|c| c.here && c.ns == *ns).map(|c| c.commit.clone());
            j.git.rev(&format!("{}{}", ns.local(), v.session)) == was
        }),
        _ => v.copies.is_empty(),
    };
    same && spool.entries(Some(&v.session)).is_ok_and(|e| e.is_empty())
        && v.records.iter().all(|(b, c)| repo.git.rev(&format!("{RECORDS}{b}")).as_ref() == Some(c))
}

fn busy() -> Error {
    Error::new(LOCKED, "locked", "some journals changed while pruning")
}

/// Delete the chosen sessions on the active source's own server: one atomic push takes them all, each only if the
/// server still has what was judged, and leaves their summaries there. The remote-tracking refs follow.
pub(crate) fn delete_there(repo: &Repo, from: &Store, all: &mut [Verdict], now: i64, done: &mut Deleted) -> Result<()> {
    let Some(j) = from.refs_repo(repo) else { return Ok(()) };
    let chosen = |v: &Verdict| v.goes() && v.on_remote();
    if !all.iter().any(chosen) {
        return Ok(());
    }
    let address = match from {
        Store::Remote(r) => sync::address(repo, r)?,
        _ => repo.remote.clone(),
    };
    // (nothing of a store may be written while it is pruned, nor the other way round)
    let writing = from.begin(repo)?;
    let tasks = Tasks::new(repo);
    let mut drafts = vec![];
    for v in all.iter().filter(|v| chosen(v)) {
        // of what is there, and of nothing else: what is only here is not published by its deletion
        if let Some(c) = fullest(v, |c| !c.here) {
            drafts.push((v.session.clone(), draft(repo, from, &tasks, v, c, now)?));
        }
    }
    let spool = Spool::of(repo, from);
    {
        let _quiet = spool.quiet(PATIENCE)?.ok_or_else(busy)?;
        let _closed = spool.closed(PATIENCE)?.ok_or_else(busy)?;
        for v in all.iter_mut().filter(|v| chosen(v)) {
            if !unchanged(repo, from, &spool, v) {
                v.stays("changed", "it changed while pruning");
                done.changed += 1;
            }
        }
    }
    drafts.retain(|(s, _)| all.iter().any(|v| v.session == *s && v.goes()));
    if drafts.is_empty() {
        return Ok(());
    }
    j.holding(|| {
        let (commit, old) = summary::commit_with(j, from.id(), &drafts, now)?;
        let up = RefUpdate { src: Some(commit.clone()), dst: summary::REF.into(), expect: old.clone() };
        crate::safe::history::publish(j, Some(&address), std::slice::from_ref(&up), "journal prune")?;
        j.git.release_held()?;
        let mut args: Vec<String> = ["push", "--atomic", "--quiet"].map(String::from).to_vec();
        if !from.is_project() {
            args.extend(["--no-follow-tags", "--recurse-submodules=no", "--no-signed"].map(String::from));
        }
        args.push(address.clone());
        args.push(format!("--force-with-lease={}:{}", summary::REF, old.unwrap_or_default()));
        let mut specs = vec![format!("{commit}:{}", summary::REF)];
        let mut cmds = vec![format!("update {} {commit}", summary::tracking(j))];
        for c in all.iter().filter(|v| chosen(v)).flat_map(|v| &v.copies).filter(|c| !c.here) {
            let session = c.refname.strip_prefix(&c.ns.tracking(j)).unwrap_or_default();
            let dst = format!("{}{session}", c.ns.local());
            args.push(format!("--force-with-lease={dst}:{}", c.commit));
            specs.push(format!(":{dst}"));
            cmds.push(format!("delete {}", c.refname));
        }
        args.extend(specs);
        fault("server-push")?;
        j.git.vetted().run_owned(&args).map_err(|e| if from.is_project() { e } else { dest::scrub_error(e) })?;
        // mirrors: the push may have moved them already
        sync::apply_ref_cmds(j, &cmds);
        Ok(())
    })?;
    all.iter_mut().filter(|v| chosen(v)).for_each(|v| v.gone = true);
    drop(writing);
    Ok(())
}

/// Delete the chosen journals of this clone, and what belongs to them; also what an earlier prune left.
pub(crate) fn delete_here(repo: &Repo, from: &Store, all: &mut [Verdict], done: &mut Deleted) -> Result<()> {
    // an earlier prune may have left something, also when there is nothing to prune now
    let unfinished = from.unfinished(repo);
    if unfinished.is_none() && !all.iter().any(Verdict::goes) {
        return Ok(());
    }
    let spool = Spool::of(repo, from);
    // from here on nobody publishes a step; nobody who writes contents is in the middle of it; nobody has a new step
    // accepted. In this order: whoever writes contents may wait for the last of them, and for nothing else
    let quiet = spool.quiet(PATIENCE)?.ok_or_else(busy)?;
    let alone = match from {
        Store::Local(l) => Some((l, l.alone()?)),
        _ => None,
    };
    let closed = spool.closed(PATIENCE)?.ok_or_else(busy)?;
    for v in all.iter_mut().filter(|v| v.goes()) {
        if !unchanged(repo, from, &spool, v) {
            v.stays("changed", "it changed while pruning");
            done.changed += 1;
        }
    }
    let mut go: Vec<&mut Verdict> = all.iter_mut().filter(|v| v.goes()).collect();
    fault("prune-begin")?;
    from.prune_begins(repo, &go.iter().map(|v| v.session.as_str()).collect::<Vec<_>>())?;
    fault("prune-refs")?;
    let gone = match (&alone, from.refs_repo(repo)) {
        (Some((l, alone)), _) => {
            let list: Vec<(String, u64)> = go.iter().map(|v| (v.session.clone(), v.copies[0].last_seq())).collect();
            let taken = l.take(alone, &list)?;
            done.left.extend(taken.left);
            taken.gone
        }
        (None, Some(j)) => delete_refs(j, from, &go),
        (None, None) => vec![true; go.len()],
    };
    for (v, gone) in go.iter_mut().zip(gone) {
        v.gone = gone;
        if !gone {
            v.stays("changed", "it changed while pruning");
            done.changed += 1;
        }
    }
    // the rest may take long: steps are accepted again
    drop(closed);
    if let Err(e) = fault("prune-files") {
        done.left.push(Left::new(&repo.common_dir.join("spruce"), e));
    }
    if let Some((l, alone)) = &alone {
        done.left.extend(l.clear(repo, alone));
    }
    drop(alone);
    let quiet = match from {
        Store::Remote(r) if r.exists() => {
            drop(quiet);
            match r.sweep(repo) {
                Ok(left) => done.left.extend(left),
                Err(e) => done.left.push(Left::new(&r.dir, e)),
            }
            None
        }
        _ => Some(quiet),
    };
    // the other files of these sessions: never of one that has a journal
    let mut taken: BTreeSet<String> = unfinished.into_iter().flatten().collect();
    taken.extend(all.iter().filter(|v| v.gone).map(|v| v.session.clone()));
    taken.retain(|s| !store::known(repo, from, s));
    let dirs = git_dirs(repo);
    let mut files: Vec<PathBuf> = taken.iter().flat_map(|s| state_files(&dirs, from.id(), s)).collect();
    done.state_files = files.len();
    if let Some(j) = from.refs_repo(repo) {
        files.extend(taken.iter().map(|s| crate::search::cache_file(j, s)));
        files.extend(cache::files_of(j, taken.iter()));
    }
    done.left.extend(store::erase(files));
    if done.left.is_empty() {
        from.prune_ends(repo);
    }
    drop(quiet);
    Ok(())
}

/// Delete the refs of these sessions, each session as a whole and only as it was judged; says which are gone.
fn delete_refs(j: &Repo, from: &Store, go: &[&mut Verdict]) -> Vec<bool> {
    let cmds = |v: &Verdict| -> Vec<String> {
        let mut cmds: Vec<String> = BOTH
            .iter()
            .map(|ns| match v.copies.iter().find(|c| c.here && c.ns == *ns) {
                Some(c) => format!("delete {} {}", c.refname, c.commit),
                None => {
                    let none = "0".repeat(if j.sha256 { 64 } else { 40 });
                    format!("verify {}{} {none}", ns.local(), v.session)
                }
            })
            .collect();
        if from.is_project() {
            cmds.extend(v.records.iter().map(|(b, c)| format!("verify {RECORDS}{b} {c}")));
        }
        cmds
    };
    let apply = |cmds: &[String]| {
        let mut seen = HashSet::new();
        let text: String = cmds.iter().filter(|c| seen.insert(*c)).map(|c| format!("{c}\n")).collect();
        j.git.run_input(&["update-ref", "--stdin"], Some(text.as_bytes())).is_ok()
    };
    if go.is_empty() {
        return vec![];
    }
    let each: Vec<Vec<String>> = go.iter().map(|v| cmds(v)).collect();
    if apply(&each.concat()) { vec![true; go.len()] } else { each.iter().map(|c| apply(c)).collect() }
}

/// Git dirs of the main worktree and every linked one: sessions keep their state files in `<git dir>/spruce`.
fn git_dirs(repo: &Repo) -> Vec<PathBuf> {
    let Ok(common) = repo.git.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"]) else {
        return vec![repo.git_dir.clone()];
    };
    let common = PathBuf::from(common);
    let mut dirs = vec![common.clone()];
    if let Ok(rd) = std::fs::read_dir(common.join("worktrees")) {
        dirs.extend(rd.flatten().map(|e| e.path()));
    }
    dirs
}

/// The state files there are of a session of the journal source `source` (another source may have a session of that
/// name).
fn state_files(dirs: &[PathBuf], source: &str, session: &str) -> Vec<PathBuf> {
    let names = [format!("journal-{session}.json"), format!("journal-{session}.index")];
    let ours = |d: &&PathBuf| {
        let text = std::fs::read_to_string(d.join("spruce").join(&names[0])).unwrap_or_default();
        let st: journal::State = serde_json::from_str(&text).unwrap_or_default();
        st.source.is_none_or(|s| s == source)
    };
    dirs.iter()
        .filter(ours)
        .flat_map(|d| names.iter().map(move |n| d.join("spruce").join(n)))
        .filter(|p| p.symlink_metadata().is_ok())
        .collect()
}

/// The error of a prune that could not delete everything: it names what is left (all of it in `data`, within reason).
pub(crate) fn incomplete(left: &[Left]) -> Error {
    let few: Vec<String> = left.iter().take(5).map(|l| format!("{} ({})", l.path.display(), l.why)).collect();
    let more = if left.len() > few.len() { format!("; and {} more", left.len() - few.len()) } else { String::new() };
    let all: Vec<Value> = left.iter().take(1000).map(|l| json!({ "path": l.path, "reason": l.why })).collect();
    Error::new(
        GENERAL,
        "prune_incomplete",
        format!("the prune did not finish; still on disk, maybe with parts of a journal: {}{more}", few.join("; ")),
    )
    .data(json!({ "left": all }))
}

/// `spruce journal prune` of the active journal source.
pub fn prune_cmd(repo: &Repo, older_than: Option<String>, dry_run: bool, remote: bool) -> Result<Out> {
    prune_source_cmd(repo, None, older_than, dry_run, remote)
}

/// `spruce journal prune` of the journal source `source` (`None`: the active one). `remote` (delete on its remote too)
/// is for the active source only, and not for `local`, which has none.
pub fn prune_source_cmd(
    repo: &Repo,
    source: Option<&str>,
    older_than: Option<String>,
    dry_run: bool,
    remote: bool,
) -> Result<Out> {
    prune_source_at(repo, source, older_than, dry_run, remote, chrono::Utc::now().timestamp_millis())
}

/// [`prune_source_cmd`] at the time `now` (epoch ms).
pub fn prune_source_at(
    repo: &Repo,
    source: Option<&str>,
    older_than: Option<String>,
    dry_run: bool,
    remote: bool,
    now: i64,
) -> Result<Out> {
    let age = older_than.unwrap_or_else(|| DEFAULT_AGE.into());
    let limit = parse_age(&age)?;
    let from = match source {
        Some(s) if remote => {
            let (from, active) = (store::by_id(repo, s)?, store::active(repo)?);
            if from.id() != active.id() {
                return Err(Error::new(
                    USAGE,
                    "source_not_active",
                    format!(
                        "journals go to '{}' now: --remote deletes nothing on the remote of '{}'",
                        active.id(),
                        from.id()
                    ),
                )
                .next(format!("spruce journal prune --journal-source {}", from.id())));
            }
            active
        }
        Some(s) => store::by_id(repo, s)?,
        None => store::active(repo)?,
    };
    if remote && matches!(from, Store::Local(_)) {
        return Err(Error::new(USAGE, "no_journal_remote", "journals of the source 'local' are on no remote")
            .next("spruce journal prune"));
    }
    let name = match source {
        Some(_) => format!(" --journal-source {}", from.id()),
        None => String::new(),
    };
    let again = format!("spruce journal prune{name}");
    let _one = match dry_run {
        true => None,
        false => Some(only_one(repo, PATIENCE)?.ok_or_else(|| {
            Error::new(LOCKED, "locked", "another prune of the journals is running").next(again.clone())
        })?),
    };
    match &from {
        _ if remote => fetch_server(repo, &from)?,
        _ if repo.has_remote() => {
            repo.fetch_soft()?; // fresh branch statuses when online
        }
        _ => {}
    }
    let side = if remote { Side::Both } else { Side::Here };
    let mut all = evaluate(repo, &from, Rules { side, auto: false });
    choose(repo, &from, side, &mut all, Limits { age_ms: Some(limit), max_bytes: None }, now, false)?;
    let mut done = Deleted::default();
    if !dry_run {
        let before = all.iter().any(Verdict::goes).then(|| total(repo, &from, Side::Here).unwrap_or(0));
        let deleted = (|| {
            save_summaries(repo, &from, &mut all, now, &mut done);
            if remote {
                delete_there(repo, &from, &mut all, now, &mut done).map_err(|e| match e.slug.as_str() {
                    "remote_moved" => e.next(format!("spruce journal prune --remote --older-than {age}")),
                    _ => e,
                })?;
            }
            delete_here(repo, &from, &mut all, &mut done)
        })();
        if let Some(before) = before {
            let after = total(repo, &from, Side::Here).unwrap_or(before);
            let place = if remote { "both" } else { "here" };
            let outcome = outcome(&deleted, &done);
            let bytes = before.saturating_sub(after);
            crate::journal_gc::note(repo, now, "manual", from.id(), &[(place, &all)], bytes, &outcome);
        }
        deleted.map_err(|e| if e.slug == "locked" { e.next(again.clone()) } else { e })?;
        // what is left is told after everything else was tried
        if !done.left.is_empty() {
            return Err(incomplete(&done.left).next(again));
        }
        if let Some(e) = done.unsaved {
            return Err(unsaved(&e).next(again));
        }
        if done.changed > 0 {
            return Err(busy().next(again));
        }
    }
    let (prune, kept): (Vec<&Verdict>, Vec<&Verdict>) = all.iter().partition(|v| v.goes());
    let still_on_remote = if remote { 0 } else { prune.iter().filter(|v| v.on_remote()).count() };
    let verb = if dry_run { "would prune" } else { "pruned" };
    let mut human = format!(
        "{verb} {} journal session(s){}{}, kept {} (older than {age}, every branch merged or closed)\n",
        prune.len(),
        if from.is_project() { String::new() } else { format!(" of {}", from.id()) },
        if remote { " here and on the remote" } else { "" },
        kept.len()
    );
    prune.iter().for_each(|v| human.push_str(&v.line(verb)));
    for v in &kept {
        human.push_str(&format!("  {:<11} {}  {}\n", "kept", v.session, v.keep.as_ref().map_or("", |k| &k.why)));
    }
    if still_on_remote > 0 && !dry_run {
        human.push_str(&format!(
            "{still_on_remote} of them are still on the remote (they stay pruned here until they change there)\n"
        ));
    }
    let mut out = Out::new(
        human,
        json!({ "source": from.id(), "dry_run": dry_run, "remote": remote, "older_than": age,
                "pruned": prune.iter().map(|v| v.json()).collect::<Vec<_>>(),
                "kept": kept.iter().map(|v| v.json()).collect::<Vec<_>>(),
                "state_files_removed": done.state_files, "still_on_remote": still_on_remote }),
    );
    if dry_run && !prune.is_empty() {
        out =
            out.next(format!("spruce journal prune{name} --older-than {age}{}", if remote { " --remote" } else { "" }));
    }
    if still_on_remote > 0 && store::active_id(repo).as_deref() == Some(from.id()) {
        out = out.next(format!("spruce journal prune --remote --older-than {age}"));
    }
    Ok(out)
}

/// Bring the records of the tasks here, and what the server of the active source has of journals.
pub(crate) fn fetch_server(repo: &Repo, from: &Store) -> Result<()> {
    match from {
        Store::Remote(r) => {
            if repo.has_remote() {
                repo.fetch_soft()?;
            }
            sync::fetch_store(repo, r)
        }
        _ => {
            repo.fetch()?;
            sync::fetch_tracking(repo)
        }
    }
}

/// In a word, how a prune ended.
pub(crate) fn outcome(deleted: &Result<()>, done: &Deleted) -> String {
    match deleted {
        Err(e) => format!("failed: {}", e.slug),
        Ok(()) if !done.left.is_empty() => "incomplete".into(),
        Ok(()) if done.unsaved.is_some() || done.changed > 0 => "partial".into(),
        Ok(()) => "done".into(),
    }
}

/// The error of a prune that kept journals because their summaries could not be written.
fn unsaved(e: &Error) -> Error {
    Error::new(
        GENERAL,
        "summary_failed",
        format!("some journals stay: what has to be left of them could not be written ({})", e.message),
    )
}

/// Bytes of a store's journals: (all, those of the metadata copies).
pub(crate) fn sizes(repo: &Repo, from: &Store) -> (u64, u64) {
    if let Store::Local(l) = from {
        return (LocalStore::size(l), 0);
    }
    let Some(j) = from.refs_repo(repo) else { return (0, 0) };
    let (full, meta) = (PREFIX.trim_end_matches('/'), META_PREFIX.trim_end_matches('/'));
    (disk_usage(j, &[full, meta]), disk_usage(j, &[meta]))
}

/// What is not a journal's own: the code, the records of the tasks and the marks (as `git rev-list` takes them, and as
/// the refs they are).
const CODE: [(&str, &str); 5] = [
    ("--branches", "refs/heads/"),
    ("--remotes", "refs/remotes/"),
    ("--tags", "refs/tags/"),
    ("--glob=refs/spruce/branches", "refs/spruce/branches/"),
    ("--glob=refs/marks", "refs/marks/"),
];

/// Disk usage of objects reachable from `globs` and not from code (branches, main, metadata, marks).
fn try_disk_usage(repo: &Repo, globs: &[&str]) -> Result<u64> {
    let mut args: Vec<String> = vec!["rev-list".into(), "--objects".into(), "--disk-usage".into()];
    args.extend(globs.iter().map(|g| format!("--glob={g}")));
    args.push("--not".into());
    args.extend(CODE.map(|(option, _)| option.to_string()));
    let said = repo.git.run_owned(&args)?;
    said.trim().parse().map_err(|_| Error::new(GENERAL, "git", "git rev-list told no disk usage"))
}

fn disk_usage(repo: &Repo, globs: &[&str]) -> u64 {
    try_disk_usage(repo, globs).unwrap_or(0)
}

pub(crate) fn human_size(b: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB"];
    let (mut v, mut i) = (b as f64, 0);
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", units[i]) }
}

pub fn stats_cmd(repo: &Repo) -> Result<Out> {
    stats_cmd_at(repo, crate::journal_trajectory_stats::DEFAULT_DAYS, chrono::Utc::now().timestamp_millis())
}

/// `spruce journal stats` with the trajectory periods of `days` days before `now_ms`
/// ([`crate::journal_trajectory_stats`]).
pub fn stats_cmd_at(repo: &Repo, days: u32, now_ms: i64) -> Result<Out> {
    let all = store::listed(repo)?;
    let limit = parse_age(DEFAULT_AGE)?;
    let active = store::active_id(repo);
    let (mut meta_only, mut size, mut meta_size, mut prunable, mut hint) = (0, 0, 0, 0, None);
    let mut sources = vec![];
    for from in store::all(repo) {
        let of: Vec<&store::Listed> = all.iter().filter(|l| l.store.id() == from.id()).collect();
        if let Some(j) = from.refs_repo(repo) {
            let full = sync::list(j, PREFIX);
            meta_only += of.iter().filter(|l| !full.contains_key(&l.session)).count();
        }
        let (bytes, meta_bytes) = sizes(repo, &from);
        let mut judged = evaluate(repo, &from, Rules { side: Side::Here, auto: false });
        let limits = Limits { age_ms: Some(limit), max_bytes: None };
        choose(repo, &from, Side::Here, &mut judged, limits, chrono::Utc::now().timestamp_millis(), false)?;
        let old = judged.iter().filter(|v| v.goes()).count();
        size += bytes;
        meta_size += meta_bytes;
        prunable += old;
        if old > 0 {
            let is_active = active.as_deref() == Some(from.id());
            let cmd = if is_active { String::new() } else { format!(" --journal-source {}", from.id()) };
            hint = hint.filter(|_| !is_active).or(Some(format!("spruce journal prune{cmd} --dry-run")));
        }
        sources.push(json!({ "id": from.id(), "active": active.as_deref() == Some(from.id()), "sessions": of.len(),
                             "events": of.iter().map(|l| l.tip.seq).sum::<u64>(), "size_bytes": bytes,
                             "prunable": old }));
    }
    let events: u64 = all.iter().map(|l| l.tip.seq).sum();
    let oldest = all.last().map(|l| l.tip.time.clone());
    let newest = all.first().map(|l| l.tip.time.clone());
    let trajectory = crate::journal_trajectory_stats::of_repo(repo, days, now_ms)?;
    let human = format!(
        "sessions   {}{}\nevents     {events}\nsize       {} in journal objects not shared with code{}{}\nprunable   {prunable} (every branch merged or closed, idle for {DEFAULT_AGE}+)\ntrajectory {} of {} sessions",
        all.len(),
        if meta_only > 0 { format!(" ({meta_only} as metadata copies only)") } else { String::new() },
        human_size(size),
        if meta_size > 0 { format!(" (metadata copies: {})", human_size(meta_size)) } else { String::new() },
        if sources.len() > 1 { format!("\nsources    {}", sources.len()) } else { String::new() },
        trajectory.runs.len(),
        trajectory.sessions,
    );
    let out = Out::new(
        human,
        json!({ "sessions": all.len(), "metadata_only": meta_only, "events": events, "size_bytes": size,
                "metadata_size_bytes": meta_size, "prunable": prunable, "prunable_older_than": DEFAULT_AGE,
                "oldest_last_event": oldest, "newest_last_event": newest,
                "trajectory_format": crate::journal_trajectory::FORMAT, "trajectory": trajectory,
                "sources": sources }),
    );
    Ok(match hint {
        Some(h) => out.next(h),
        None => out,
    })
}

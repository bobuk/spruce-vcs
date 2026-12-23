//! How this clone's records (see [`crate::records`]) and the remote's come together, so that neither side loses a
//! version the other has not seen.
//!
//! A record is one unit: a task's metadata, a mark with the commit it points to, the lock table. Its working ref
//! (`refs/spruce/{branches,marks,locks}/*`, `refs/marks/*`) is this clone's version. A fetch writes the remote's to
//! refs of their own (`refs/spruce/remotes/<remote>/records/`) and [`settle`] compares three versions: the last one the
//! remote is known to have had, the one here and the one fetched. What changed there only is taken over, what changed here
//! only waits for a push ([`deliver`]), and what changed on both sides is a conflict: the version here stays, the remote's
//! is kept in `refs/spruce/remotes/<remote>/conflicts/`, and a person decides (`spruce records publish | discard`).
//!
//! `<common dir>/spruce/records/<remote>.json` ([`Known`]) has what no ref says: the last confirmed version (a commit,
//! "none there", or unknown: a clone of an older spruce, another address), which versions wait to be sent and which stay
//! here, deletions, conflicts. It is written under a lock of the clone (all its worktrees and processes), after the refs
//! when a remote version is taken over and before them when a change is accepted here: a process killed between the two
//! leaves a state the next fetch settles without a loss.

use crate::error::{CONFLICT, Error, LOCKED, Result};
use crate::record_public::{Sent, outgoing};
use crate::records::{ALL, BRANCHES, LOCKS, MARKS, Refs, TARGETS, called, parse, refs_under};
use crate::repo::{RefUpdate, Repo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const FORMAT: u32 = 1;
/// How long a command waits for another one that writes records.
const PATIENCE: Duration = Duration::from_secs(30);

/// A version of a record; both `None`: there is none (deleted, or never made).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub(crate) struct Side {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Of a mark: the commit it points to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

impl Side {
    pub(crate) fn absent(&self) -> bool {
        self.id.is_none() && self.target.is_none()
    }

    pub(crate) fn get(&self, target: bool) -> &Option<String> {
        if target { &self.target } else { &self.id }
    }

    pub(crate) fn set(&mut self, target: bool, id: Option<String>) {
        *(if target { &mut self.target } else { &mut self.id }) = id;
    }

    /// The commit that stands for it.
    pub(crate) fn oid(&self) -> Option<&String> {
        self.id.as_ref().or(self.target.as_ref())
    }

    fn said(&self) -> &str {
        self.oid().map_or("deleted", String::as_str)
    }
}

/// Why a record stays in this clone although records go to the remote.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Hold {
    /// [`Adopt::push`](crate::Adopt) was not set.
    Adopted,
    /// Written with [`Options::local_records`](crate::Options).
    Options,
    /// Found here and not on the remote, with nothing that says whether it was ever there.
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Entry {
    /// What the remote was last known to have; `None`: unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<Side>,
    /// [`Known::seq`] when `base` was learned.
    seq: u64,
    /// A change made here was accepted for the remote.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    send: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    hold: Option<Hold>,
    /// It was deleted here: the version that was.
    #[serde(skip_serializing_if = "Option::is_none")]
    deleted: Option<Side>,
    /// Changed on both sides: what the remote has.
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict: Option<Side>,
    /// This version of the clone may be replaced by the remote's: a person said so.
    #[serde(skip_serializing_if = "Option::is_none")]
    replace: Option<Side>,
}

/// What is known of the records of one remote.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Known {
    format: u32,
    /// The remote's address, hashed: what another one had says nothing of this one.
    url: String,
    /// All records were fetched once: the remote has none that is not listed.
    complete: bool,
    /// Goes up with every change of a `base`.
    seq: u64,
    records: BTreeMap<String, Entry>,
}

impl Known {
    fn base(&self, unit: &str) -> Option<Side> {
        let known = self.records.get(unit).and_then(|e| e.base.clone());
        known.or_else(|| self.complete.then(Side::default))
    }

    fn entry(&self, unit: &str) -> Entry {
        self.records.get(unit).cloned().unwrap_or_default()
    }

    fn put(&mut self, unit: &str, mut e: Entry) {
        let old = self.records.get(unit);
        let was = old.and_then(|o| o.base.clone());
        if e.base != was {
            self.seq += 1;
            e.seq = self.seq;
        }
        if e == Entry::default() {
            self.records.remove(unit);
        } else if old != Some(&e) {
            self.records.insert(unit.into(), e);
        }
    }
}

fn file(repo: &Repo) -> PathBuf {
    let name = crate::revisions::desc_hash(&repo.remote);
    repo.common_dir.join("spruce/records").join(format!("{name}.json"))
}

/// The remote's address as it is configured now (a handle may be older than the last `git remote set-url`).
fn url(repo: &Repo) -> String {
    let key = format!("remote.{}.url", repo.remote);
    let url = match crate::gitfiles::config(&repo.git_dir, &repo.common_dir, repo.git.envs()) {
        Some(list) => list.into_iter().rev().find(|(k, _)| *k == key).map(|(_, v)| v),
        None => repo.git.run(&["config", "--get", &key]).ok(),
    };
    crate::revisions::desc_hash(&format!("{} {}", repo.remote, url.unwrap_or_default()))
}

fn load(repo: &Repo) -> Result<Known> {
    let mut k: Known = match std::fs::read(file(repo)) {
        // (one that cannot be read: nothing is known, so nothing here is given up)
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Known::default(),
        Err(e) => return Err(e.into()),
    };
    crate::util::check_format("what is known of the remote's records", "this clone", k.format, FORMAT)?;
    let url = url(repo);
    if k.url != url {
        // another repository: what was accepted here stays accepted
        k.complete = false;
        for e in k.records.values_mut() {
            e.base = None;
            e.replace = None;
        }
        k.url = url;
    }
    k.format = FORMAT;
    Ok(k)
}

fn save(repo: &Repo, k: &Known) -> Result<()> {
    Ok(crate::journal::write_atomic(&file(repo), &serde_json::to_vec(k)?)?)
}

/// The clone's lock on its records, given back when dropped (or when the process ends in whatever way).
pub(crate) struct Locked(#[allow(dead_code)] std::fs::File);

pub(crate) fn lock_file(repo: &Repo, name: &str, patience: Duration) -> Result<Locked> {
    let path = repo.common_dir.join("spruce").join(name);
    std::fs::create_dir_all(path.parent().expect("a folder"))?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
    let (start, mut pause) = (Instant::now(), Duration::from_millis(1));
    while cfg!(unix) && !crate::safe::hold::try_lock(&f) {
        if start.elapsed() >= patience {
            return Err(Error::new(LOCKED, "busy", "another command is writing records of this clone; try again"));
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
    Ok(Locked(f))
}

fn lock(repo: &Repo) -> Result<Locked> {
    lock_file(repo, "records.lock", PATIENCE)
}

// ---- names ----

pub(crate) fn is_record(r: &str) -> bool {
    ALL.iter().any(|p| r.starts_with(p))
}

/// The record a ref belongs to, and whether it is a mark's target.
pub(crate) fn unit_of(r: &str) -> (String, bool) {
    match r.strip_prefix(TARGETS) {
        Some(m) => (format!("{MARKS}{m}"), true),
        None => (r.to_string(), false),
    }
}

pub(crate) fn ref_of(unit: &str, target: bool) -> Option<String> {
    if !target {
        return Some(unit.into());
    }
    unit.strip_prefix(MARKS).map(|m| format!("{TARGETS}{m}"))
}

/// Refs of units, with whether each is a mark's target.
pub(crate) fn refs_of(unit: &str) -> impl Iterator<Item = (String, bool)> {
    [false, true].into_iter().filter_map(|t| ref_of(unit, t).map(|r| (r, t))).collect::<Vec<_>>().into_iter()
}

pub(crate) fn units(refs: &Refs) -> BTreeMap<String, Side> {
    let mut found: BTreeMap<String, Side> = BTreeMap::new();
    for (r, id) in refs {
        let (u, target) = unit_of(r);
        found.entry(u).or_default().set(target, Some(id.clone()));
    }
    found
}

/// The records this clone has or knows something of.
pub(crate) fn known_units(repo: &Repo) -> BTreeSet<String> {
    let here = units(&refs_under(repo, &ALL).unwrap_or_default());
    let known = load(repo).unwrap_or_default().records;
    here.into_keys().chain(known.into_keys()).collect()
}

/// The versions known here of a record: the last one the remote had first, then the one here.
pub(crate) fn last_known(repo: &Repo, unit: &str) -> Vec<String> {
    let known = load(repo).unwrap_or_default();
    let e = known.entry(unit);
    let sides = [known.base(unit), here_of(repo, unit).ok(), e.deleted, e.conflict];
    sides.into_iter().flatten().filter_map(|s| s.id).collect()
}

fn apart(repo: &Repo, what: &str, r: &str) -> String {
    let rest = match r.strip_prefix(TARGETS) {
        Some(m) => format!("targets/{m}"),
        None => r.strip_prefix("refs/spruce/").unwrap_or(r).to_string(),
    };
    format!("refs/spruce/remotes/{}/{what}/{rest}", repo.remote)
}

/// Where the version of the remote is kept for the record ref `r`.
pub(crate) fn tracking(repo: &Repo, r: &str) -> String {
    apart(repo, "records", r)
}

/// What a fetch asks for.
#[derive(Clone, Debug)]
pub(crate) enum Scope {
    All,
    /// The tasks whose names begin with this.
    Tasks(String),
    /// One record, which is there.
    One(String),
}

impl Scope {
    pub(crate) fn specs(&self, repo: &Repo) -> Vec<String> {
        let spec = |r: String| format!("+{r}:{}", tracking(repo, &r));
        match self {
            Scope::All => ALL.iter().map(|p| spec(format!("{p}*"))).collect(),
            Scope::Tasks(name) => {
                // (and those of them the remote has as public copies, under other names)
                let copies = crate::record_public::also(repo, &|u| self.has(u)).into_iter().map(|p| format!("{p}*"));
                copies.chain([format!("{BRANCHES}{name}*")]).map(spec).collect()
            }
            Scope::One(r) => vec![spec(crate::record_public::public_name(repo, r).unwrap_or_else(|| r.clone()))],
        }
    }

    fn has(&self, unit: &str) -> bool {
        match self {
            Scope::All => true,
            Scope::Tasks(name) => unit.strip_prefix(BRANCHES).is_some_and(|u| u.starts_with(name.as_str())),
            Scope::One(r) => unit == r,
        }
    }
}

// ---- fetch ----

/// Before a fetch of records: what [`settle`] needs to know of the time it began.
pub(crate) struct Began(u64);

pub(crate) fn begin(repo: &Repo) -> Result<Began> {
    heal(repo)?;
    Ok(Began(load(repo)?.seq))
}

/// A fetch by spruce 0.9.2 that was killed after git had pruned: the records it had noted are put back.
fn heal(repo: &Repo) -> Result<()> {
    let note = repo.common_dir.join("spruce/records-fetching");
    let Ok(text) = std::fs::read_to_string(&note) else { return Ok(()) };
    let _lock = lock(repo)?;
    if let Some(now) = refs_under(repo, &ALL) {
        let back = parse(&text, ' ').into_iter().filter(|(r, _)| is_record(r) && !now.contains_key(r));
        crate::journal_sync::apply_ref_cmds(repo, &back.map(|(r, id)| format!("create {r} {id}")).collect::<Vec<_>>());
        let _ = std::fs::remove_file(&note);
    }
    Ok(())
}

/// The options with which `git fetch` says itself what it found: refs of other fetches in this clone, running or
/// interrupted, are not taken for its answer.
pub(crate) const ANSWER: [&str; 2] = ["--porcelain", "--verbose"];

/// Fetches whose answer has to be read from the refs come one after the other.
pub(crate) fn alone(repo: &Repo) -> Result<Locked> {
    lock_file(repo, "records-fetch.lock", Duration::from_secs(600))
}

/// The records a fetch found, by their names here: from what it said (`said`), else from the refs it wrote.
pub(crate) fn answer(repo: &Repo, scope: &Scope, said: Option<&str>) -> Result<Refs> {
    let real: Vec<(String, String)> = ALL.iter().map(|p| (tracking(repo, p), p.to_string())).collect();
    let name = |r: &str| real.iter().find_map(|(t, p)| r.strip_prefix(t.as_str()).map(|n| format!("{p}{n}")));
    let found: Refs = match said {
        // `<flag> <old id> <new id> <ref>`; a pruned one has the id of nothing
        Some(text) => {
            let lines = text.lines().filter_map(|l| {
                let mut words = l.split_whitespace().rev();
                let (r, new) = (words.next()?, words.next()?);
                let some = new.bytes().any(|b| b != b'0') && !l.starts_with('!');
                some.then(|| Some((name(r)?, new.to_string()))).flatten()
            });
            lines.collect()
        }
        None => {
            let prefixes: Vec<&str> = real.iter().map(|(t, _)| t.as_str()).collect();
            let refs = refs_under(repo, &prefixes).ok_or_else(unreadable)?;
            refs.into_iter().filter_map(|(r, id)| Some((name(&r)?, id))).collect()
        }
    };
    let found = crate::record_public::incoming(repo, found)?;
    Ok(found.into_iter().filter(|(r, _)| scope.has(&unit_of(r).0)).collect())
}

pub(crate) fn unreadable() -> Error {
    Error::new(crate::error::GENERAL, "refs", "the refs of this clone cannot be read")
}

#[derive(Debug, PartialEq)]
enum Verdict {
    /// Both sides have it.
    Same,
    /// The remote's version replaces the one here.
    Take,
    /// The version here waits; the remote is as it was before that change.
    Keep,
    Conflict,
}

/// What becomes of a record: `base` as the remote was last known, `here` and `there`. `deleted`: what was deleted here;
/// `includes(a, b)`: version `b` was made from `a`.
fn decide(
    base: Option<&Side>,
    here: &Side,
    there: &Side,
    deleted: Option<&Side>,
    includes: &dyn Fn(&Side, &Side) -> bool,
) -> Verdict {
    if here == there {
        return Verdict::Same;
    }
    if here.absent() && deleted.is_none() {
        return Verdict::Take; // (gone from here without a word: not a deletion anyone asked for)
    }
    match base {
        Some(b) if b == here => return Verdict::Take,
        Some(b) if b == there => return Verdict::Keep,
        None if there.absent() => return Verdict::Keep,
        None if here.absent() && deleted == Some(there) => return Verdict::Keep,
        _ => {}
    }
    if here.absent() || there.absent() {
        return Verdict::Conflict;
    }
    // one of them was made from the other, and not by going back behind what both knew
    let back = |s: &Side| base.is_some_and(|b| !b.absent() && includes(s, b));
    if includes(there, here) && !back(there) {
        Verdict::Keep
    } else if includes(here, there) && !back(here) {
        Verdict::Take
    } else {
        Verdict::Conflict
    }
}

pub(crate) fn made_from(repo: &Repo, a: &Side, b: &Side) -> bool {
    match (&a.id, &b.id) {
        (Some(x), Some(y)) => x != y && repo.git.is_ancestor(x, y),
        // (a mark without a history: someone pushed the pointer with plain git)
        (None, None) => match (&a.target, &b.target) {
            (Some(x), Some(y)) => x != y && repo.git.is_ancestor(x, y),
            _ => false,
        },
        _ => false,
    }
}

/// `update-ref --stdin` commands that move `unit` from `old` to `new`.
fn moves(unit: &str, old: &Side, new: &Side) -> Vec<String> {
    let one = |(r, t): (String, bool)| match (old.get(t), new.get(t)) {
        (a, b) if a == b => None,
        (None, Some(n)) => Some(format!("create {r} {n}")),
        (Some(o), Some(n)) => Some(format!("update {r} {n} {o}")),
        (Some(o), None) => Some(format!("delete {r} {o}")),
        (None, None) => None,
    };
    refs_of(unit).filter_map(one).collect()
}

fn run_cmds(repo: &Repo, cmds: &[String]) -> bool {
    let text: String = cmds.iter().map(|c| format!("{c}\n")).collect();
    cmds.is_empty() || repo.git.run_input(&["update-ref", "--stdin"], Some(text.as_bytes())).is_ok()
}

/// Move each unit, all at once or else each by itself. The units that could not be moved.
fn move_all(repo: &Repo, todo: &[(String, Vec<String>)]) -> BTreeSet<String> {
    let all: Vec<String> = todo.iter().flat_map(|(_, c)| c.iter().cloned()).collect();
    if run_cmds(repo, &all) {
        return BTreeSet::new();
    }
    // deletions first: they may free the name of a folder
    let (gone, rest): (Vec<_>, Vec<_>) = todo.iter().partition(|(_, c)| c.iter().all(|c| c.starts_with("delete ")));
    let failed = gone.into_iter().chain(rest).filter(|(_, c)| !run_cmds(repo, c));
    failed.map(|(u, _)| u.clone()).collect()
}

/// Keep the remote's side of a conflict reachable, or let it go (`None`).
fn pin(repo: &Repo, unit: &str, side: Option<&Side>) -> bool {
    let cmds: Vec<String> = refs_of(unit)
        .map(|(r, t)| (apart(repo, "conflicts", &r), side.and_then(|s| s.get(t).clone())))
        .map(|(r, id)| id.map_or_else(|| format!("delete {r}"), |id| format!("update {r} {id}")))
        .collect();
    run_cmds(repo, &cmds)
}

/// After a good fetch of `scope` that found `found`: bring the records here and there together. `true`: the remote has
/// lost its records, and this clone keeps its own to itself from now on.
pub(crate) fn settle(repo: &Repo, scope: &Scope, found: &Refs, began: Began) -> Result<bool> {
    let there = units(found);
    // everything the remote has, when one task's fetch says that it is gone
    let mut wide: Option<BTreeMap<String, Side>> = None;
    loop {
        let _lock = lock(repo)?;
        let mut known = load(repo)?;
        let here = units(&refs_under(repo, &ALL).ok_or_else(unreadable)?);
        // what a push or another fetch confirmed meanwhile is newer than this answer
        let old = |u: &str, k: &Known| k.records.get(u).is_some_and(|e| e.seq > began.0);
        let confirmed = |u: &String| {
            known.base(u).is_some_and(|b| !b.absent())
                && known.records.get(u).is_some_and(|e| e.replace.as_ref() != here.get(u))
        };
        let all = matches!(scope, Scope::All);
        let gone = |there: &BTreeMap<String, Side>, scope: &Scope| -> BTreeSet<String> {
            let mine = here.keys().filter(|u| scope.has(u) && !there.contains_key(*u));
            mine.filter(|u| confirmed(u) && !old(u, &known)).cloned().collect()
        };
        let mut lost = gone(&there, scope);
        if !lost.is_empty() && !all && wide.is_none() {
            drop(_lock);
            // (the remote does not answer: only what was asked for is known to be gone)
            let rest = || here.iter().filter(|(u, _)| !scope.has(u)).map(|(u, s)| (u.clone(), s.clone())).collect();
            wide = Some(crate::records::on_remote(repo).map_or_else(|_| rest(), |r| units(&r)));
            continue;
        }
        let remote = wide.as_ref().unwrap_or(&there);
        if !lost.is_empty() && !all {
            lost = gone(remote, &Scope::All);
        }
        let had = here.keys().filter(|u| confirmed(u)).count();
        if crate::records::emptied(&lost, remote, had) {
            crate::records::keep_here(repo, lost.len(), had);
            return Ok(true);
        }
        let before = known.clone();
        let names: BTreeSet<&String> = here.keys().chain(there.keys()).chain(before.records.keys()).collect();
        let nothing = Side::default();
        // a full record is not given up where only its public copy, or what an older spruce sent, can have been deleted
        let alone = std::cell::OnceCell::new();
        let alone = || *alone.get_or_init(|| crate::record_public::only_here(repo));
        let mut takes: Vec<(String, Vec<String>)> = vec![];
        let mut next: Vec<(String, Entry)> = vec![];
        for u in names.into_iter().filter(|u| scope.has(u) && !old(u, &before)) {
            let (h, t) = (here.get(u).unwrap_or(&nothing), there.get(u).unwrap_or(&nothing));
            let mut e = before.entry(u);
            let base = before.base(u);
            let from = if e.replace.as_ref() == Some(h) { e.replace.as_ref() } else { base.as_ref() };
            let mut verdict = decide(from, h, t, e.deleted.as_ref(), &|a, b| made_from(repo, a, b));
            if verdict == Verdict::Keep && base.is_none() && t.absent() && e.conflict.is_some() {
                verdict = Verdict::Conflict; // (from before the address changed)
            }
            if verdict == Verdict::Take && t.absent() && crate::record_public::is_own(u) && alone() {
                verdict = Verdict::Keep;
            }
            match verdict {
                Verdict::Same | Verdict::Take => {
                    e = Entry { base: Some(t.clone()), seq: e.seq, ..Entry::default() };
                    if verdict == Verdict::Take {
                        takes.push((u.clone(), moves(u, h, t)));
                    }
                }
                Verdict::Keep => {
                    e.base = Some(t.clone());
                    e.conflict = None;
                    e.replace = None;
                    if t.absent() && !e.send && e.hold.is_none() {
                        e.hold = Some(Hold::Unknown);
                    }
                }
                Verdict::Conflict => {
                    let new = e.conflict.as_ref() != Some(t);
                    e.conflict = Some(t.clone());
                    e.replace = None;
                    if new {
                        if !pin(repo, u, Some(t)) {
                            continue; // the next fetch finds it again
                        }
                        repo.journal_warning(format!(
                            "{} changed here and on {}: here {}, there {}. Both are kept and neither is sent. What to \
                             do: spruce records",
                            called(u),
                            repo.remote,
                            h.said(),
                            t.said()
                        ));
                    }
                }
            }
            next.push((u.clone(), e));
        }
        let failed = move_all(repo, &takes);
        for u in &failed {
            repo.journal_warning(format!("{} could not follow {}; the next fetch tries again", called(u), repo.remote));
        }
        known.complete |= all;
        for (u, e) in next.into_iter().filter(|(u, _)| !failed.contains(u)) {
            if e.conflict.is_none() && before.entry(&u).conflict.is_some() {
                pin(repo, &u, None);
            }
            known.put(&u, e);
        }
        if all {
            // gone on both sides, and no fetch that may still see it is running from before
            let is_gone = |e: &Entry| *e == Entry { base: Some(Side::default()), seq: e.seq, ..Entry::default() };
            known.records.retain(|u, e| here.contains_key(u) || e.seq > began.0 || !is_gone(e));
        }
        if known != before || !file(repo).exists() {
            save(repo, &known)?;
        }
        return Ok(false);
    }
}

// ---- changes made here ----

/// This clone's version of one unit.
pub(crate) fn here_of(repo: &Repo, unit: &str) -> Result<Side> {
    let mut side = Side::default();
    let files = crate::git::Files::new(&repo.common_dir, &repo.common_dir, repo.git.envs());
    for (r, t) in refs_of(unit) {
        let known = files.as_ref().filter(|_| !crate::journal::git_reads_forced()).and_then(|f| f.ref_id(&r));
        let id = match known {
            Some(id) => id,
            None => parse(&repo.git.run(&["for-each-ref", "--format=%(objectname) %(refname)", &r])?, ' ').remove(&r),
        };
        side.set(t, id);
    }
    Ok(side)
}

/// Run `write`, which makes `updates` of refs here, and note the records among them as accepted for the remote, or as
/// ones that stay here (`held`: whatever the options say).
pub(crate) fn accept(
    repo: &Repo,
    updates: &[RefUpdate],
    held: Option<Hold>,
    write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut touched: BTreeMap<String, Vec<(bool, &RefUpdate)>> = BTreeMap::new();
    for u in updates.iter().filter(|u| is_record(&u.dst)) {
        let (unit, target) = unit_of(&u.dst);
        touched.entry(unit).or_default().push((target, u));
    }
    if touched.is_empty() {
        return write();
    }
    repo.records.refresh(&repo.common_dir);
    // (records that are local by the clone's config or note are compared as a whole when a person shares them again)
    if repo.records.kept_here() || !repo.has_remote() {
        return write();
    }
    let _lock = lock(repo)?;
    let before = load(repo)?;
    let mut known = before.clone();
    let held = held.or(repo.opts.local_records.then_some(Hold::Options));
    for (unit, ups) in &touched {
        let was = here_of(repo, unit)?;
        let mut new = was.clone();
        ups.iter().for_each(|(t, u)| new.set(*t, u.src.clone()));
        let (base, mut e) = (known.base(unit), known.entry(unit));
        e.replace = None;
        if held.is_some() && !new.absent() {
            e.hold = e.hold.filter(|h| *h != Hold::Unknown).or(held);
            (e.send, e.deleted) = (false, None);
        } else if new.absent() {
            let sent = held.is_none() && e.hold.is_none() && base.as_ref().is_none_or(|b| !b.absent());
            e.deleted = if sent { e.deleted.or(Some(was)) } else { None };
            (e.send, e.hold) = (sent, None);
        } else {
            e.deleted = None;
            e.hold = e.hold.filter(|h| *h != Hold::Unknown);
            e.send = e.hold.is_none();
        }
        if base.as_ref() == Some(&new) {
            (e.send, e.hold, e.deleted) = (false, None, None);
        }
        known.put(unit, e);
    }
    if known != before {
        save(repo, &known)?;
    }
    write().inspect_err(|_| {
        if known != before {
            let _ = save(repo, &before);
        }
    })
}

// ---- push ----

/// A record both sides changed is not sent before a person has decided.
pub(crate) fn refuse_conflicts(repo: &Repo, updates: &[RefUpdate]) -> Result<()> {
    if !updates.iter().any(|u| is_record(&u.dst)) {
        return Ok(());
    }
    let known = load(repo)?;
    for u in updates.iter().filter(|u| is_record(&u.dst)) {
        let unit = unit_of(&u.dst).0;
        let here = here_of(repo, &unit)?;
        if let Some(there) = known.records.get(&unit).and_then(|e| e.conflict.as_ref()).filter(|t| **t != here) {
            let why =
                format!("{} changed here and on {}: decide first which version stays", called(&unit), repo.remote);
            return Err(Error::new(CONFLICT, "record_conflict", why)
                .data(serde_json::json!({ "ref": unit, "here": here.oid(), "remote": there.oid() }))
                .next("spruce records"));
        }
    }
    Ok(())
}

/// What each update may replace on the remote: what its caller expects, but for a record whose version here (the one the
/// caller changed) the remote has not got yet: there it is the last one it is known to have.
pub(crate) fn leases(repo: &Repo, updates: &[&RefUpdate]) -> Vec<Option<String>> {
    let mut known = None;
    let mut lease = |u: &RefUpdate| -> Option<Option<String>> {
        if !is_record(&u.dst) {
            return None;
        }
        let known = known.get_or_insert_with(|| load(repo).ok()).as_ref()?;
        let (unit, target) = unit_of(&u.dst);
        let (base, here) = (known.base(&unit)?, here_of(repo, &unit).ok()?);
        let mine = *here.get(target) == u.expect && (!here.absent() || known.entry(&unit).deleted.is_some());
        mine.then(|| base.get(target).clone())
    };
    updates.iter().map(|u| lease(u).unwrap_or_else(|| u.expect.clone())).collect()
}

/// The remote has taken `updates`. The refs here follow; a version someone wrote here meanwhile stays, and waits.
/// `accepted`: what was sent was the version here, so such a version was made knowing it. `sent`: the refs as they are
/// on the remote now.
pub(crate) fn confirm(repo: &Repo, updates: &[&RefUpdate], wire: &[Sent], accepted: bool) -> Result<()> {
    let mut sent: BTreeMap<String, Vec<(bool, &RefUpdate)>> = BTreeMap::new();
    for u in updates.iter().filter(|u| is_record(&u.dst)) {
        let (unit, target) = unit_of(&u.dst);
        sent.entry(unit).or_default().push((target, u));
    }
    if sent.is_empty() {
        return Ok(());
    }
    let _lock = lock(repo)?;
    let before = load(repo)?;
    let mut known = before.clone();
    for (unit, ups) in &sent {
        let here = here_of(repo, unit)?;
        let mut there = before.base(unit).unwrap_or_else(|| here.clone());
        ups.iter().for_each(|(t, u)| there.set(*t, u.src.clone()));
        let mut e = before.entry(unit);
        let mut now = here.clone();
        if here != there {
            let as_left = ups.iter().all(|(t, u)| *here.get(*t) == u.expect);
            let take = if accepted {
                false
            } else if as_left {
                ups.iter().for_each(|(t, u)| now.set(*t, u.src.clone()));
                true
            } else if !here.absent() && made_from(repo, &there, &here) {
                false
            } else if made_from(repo, &here, &there) {
                now = there.clone();
                true
            } else {
                e.conflict = Some(there.clone());
                if pin(repo, unit, Some(&there)) {
                    known.put(unit, e);
                }
                continue;
            };
            // (one that cannot follow stays as it is known: the next fetch settles it)
            if take && !run_cmds(repo, &moves(unit, &here, &now)) {
                continue;
            }
        }
        if e.conflict.take().is_some() {
            pin(repo, unit, None);
        }
        e.base = Some(there.clone());
        e.replace = None;
        if now == there {
            (e.send, e.hold, e.deleted) = (false, None, None);
        }
        known.put(unit, e);
        let seen = wire.iter().filter(|w| updates.get(w.of).is_some_and(|u| unit_of(&u.dst).0 == *unit));
        let seen = seen.map(|w| (tracking(repo, &w.dst), &w.src));
        let seen =
            seen.map(|(r, id)| id.as_ref().map_or_else(|| format!("delete {r}"), |id| format!("update {r} {id}")));
        run_cmds(repo, &seen.collect::<Vec<_>>());
    }
    if known != before { save(repo, &known) } else { Ok(()) }
}

/// A record that is not the same here and on the remote.
#[derive(Clone, Debug)]
pub(crate) struct Waiting {
    pub unit: String,
    pub here: Side,
    /// What the remote has (or had last); `None`: unknown.
    pub there: Option<Side>,
}

#[derive(Default, Debug)]
pub(crate) struct Left {
    pub pending: Vec<Waiting>,
    pub conflicts: Vec<Waiting>,
    pub held: Vec<Waiting>,
}

impl Left {
    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.conflicts.is_empty() && self.held.is_empty()
    }
}

/// The records of this clone that the remote does not have as they are here. Nothing when records are local.
pub(crate) fn left(repo: &Repo) -> Result<Left> {
    if repo.local_records() || !repo.has_remote() {
        return Ok(Left::default());
    }
    let known = load(repo)?;
    let here = units(&refs_under(repo, &ALL).ok_or_else(unreadable)?);
    let names: BTreeSet<&String> = here.keys().chain(known.records.keys()).collect();
    let mut left = Left::default();
    for u in names {
        let (h, e, base) = (here.get(u).cloned().unwrap_or_default(), known.entry(u), known.base(u));
        let wait = |there: Option<Side>| Waiting { unit: u.clone(), here: h.clone(), there };
        if let Some(t) = &e.conflict {
            if *t != h {
                left.conflicts.push(wait(Some(t.clone())));
            }
        } else if base.as_ref() == Some(&h) || e.replace.as_ref() == Some(&h) || h.absent() && e.deleted.is_none() {
            // the same, or about to be
        } else if e.hold.is_some() {
            left.held.push(wait(base));
        } else if e.send || base.as_ref().is_some_and(|b| !b.absent()) {
            left.pending.push(wait(base));
        } else if base.is_some() {
            left.held.push(wait(base));
        }
        // (else: nothing is known of it before the first fetch)
    }
    Ok(left)
}

/// The record `r` is here and was not sent as it is.
pub(crate) fn waits(repo: &Repo, r: &str) -> bool {
    left(repo).is_ok_and(|l| l.pending.iter().chain(&l.held).any(|w| w.unit == r))
}

fn updates_of(w: &Waiting) -> Vec<RefUpdate> {
    let none = Side::default();
    let base = w.there.as_ref().unwrap_or(&none);
    refs_of(&w.unit)
        .filter(|(_, t)| w.here.get(*t) != base.get(*t))
        .map(|(r, t)| RefUpdate { src: w.here.get(t).clone(), dst: r, expect: base.get(t).clone() })
        .collect()
}

/// Send the records that wait, each only over the version the remote is known to have. Returns those it took, and why
/// others were not. Asks nothing of the remote when none waits.
pub(crate) fn deliver(repo: &Repo) -> Result<(Vec<String>, Option<Error>)> {
    let waiting = left(repo)?.pending;
    let (mut taken, mut failed) = (vec![], None);
    let mut together: Vec<(String, RefUpdate)> = vec![];
    for w in waiting.iter().filter(|w| w.there.is_some()) {
        let mut ups = updates_of(w);
        if let Err(e) = repo.check_sent(&ups) {
            failed = failed.or(Some(e));
            continue;
        }
        if ups.len() == 1 {
            together.extend(ups.pop().map(|u| (w.unit.clone(), u)));
            continue;
        }
        // a mark and its commit go together or not at all
        match send(repo, &ups.iter().collect::<Vec<_>>(), true) {
            (_, wire, None) => {
                confirm(repo, &ups.iter().collect::<Vec<_>>(), &wire, true)?;
                taken.push(w.unit.clone());
            }
            (_, _, e) => failed = failed.or(e),
        }
    }
    // (a command line has a limit)
    for some in together.chunks(400) {
        let ups: Vec<&RefUpdate> = some.iter().map(|(_, u)| u).collect();
        let (sent, mut wire, e) = send(repo, &ups, false);
        // (numbered by what was sent)
        wire.retain_mut(|w| sent.iter().position(|i| *i == w.of).inspect(|n| w.of = *n).is_some());
        confirm(repo, &sent.iter().map(|i| ups[*i]).collect::<Vec<_>>(), &wire, true)?;
        taken.extend(sent.iter().map(|i| some[*i].0.clone()));
        failed = failed.or(e);
    }
    Ok((taken, failed))
}

/// What [`deliver`] would send after a push of `with`.
pub(crate) fn would_deliver(repo: &Repo, with: &[RefUpdate]) -> Result<Vec<RefUpdate>> {
    let sent: BTreeSet<String> = with.iter().filter(|u| is_record(&u.dst)).map(|u| unit_of(&u.dst).0).collect();
    let mut found = vec![];
    for w in left(repo)?.pending.iter().filter(|w| w.there.is_some() && !sent.contains(&w.unit)) {
        let ups = updates_of(w);
        if repo.check_sent(&ups).is_ok() {
            found.extend(ups);
        }
    }
    Ok(found)
}

/// Push `updates`, each with its lease: which of them the remote has now, as what, and what went wrong with others.
fn send(repo: &Repo, updates: &[&RefUpdate], atomic: bool) -> (Vec<usize>, Vec<Sent>, Option<Error>) {
    let wire = match outgoing(repo, updates) {
        Ok(w) => w,
        Err(e) => return (vec![], vec![], Some(e)),
    };
    let all = || (0..updates.len()).collect::<Vec<_>>();
    if wire.is_empty() {
        return (all(), wire, None);
    }
    let mut args: Vec<String> = vec!["push".into(), "--porcelain".into()];
    args.extend(atomic.then(|| "--atomic".to_string()));
    args.push(repo.remote.clone());
    args.extend(wire.iter().map(Sent::lease));
    args.extend(wire.iter().map(Sent::spec));
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match repo.git.vetted().output(&a, None) {
        Ok(o) => o,
        Err(e) => return (vec![], vec![], Some(e)),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let good = text.lines().filter_map(|l| {
        let mut parts = l.split('\t');
        let (flag, spec) = (parts.next()?, parts.next()?);
        matches!(flag, " " | "+" | "*" | "=" | "-").then(|| spec.rsplit_once(':').map(|(_, d)| d.to_string())).flatten()
    });
    let good: BTreeSet<String> = good.collect();
    if out.status.success() {
        return (all(), wire, None);
    }
    let whole = |i: &usize| wire.iter().filter(|w| w.of == *i).all(|w| good.contains(&w.dst));
    let sent = if atomic { vec![] } else { all().into_iter().filter(whole).collect() };
    let e = crate::git::classify(&a, &out);
    (sent, wire, Some(if repo.is_safe() { crate::safe::scrub_error(e) } else { e }))
}

// ---- a person decides ----

/// Records are shared again: what is here and the remote has otherwise is replaced with the next fetch.
pub(crate) fn give_way(repo: &Repo) -> Result<()> {
    let _lock = lock(repo)?;
    let mut known = load(repo)?;
    let here = units(&refs_under(repo, &ALL).ok_or_else(unreadable)?);
    let names: BTreeSet<String> = here.keys().chain(known.records.keys()).cloned().collect();
    for u in names {
        let h = here.get(&u).cloned();
        let (base, e) = (known.base(&u), known.entry(&u));
        if e.conflict.is_some() {
            pin(repo, &u, None);
        }
        let replace = h.filter(|h| base.as_ref() != Some(h));
        known.put(&u, Entry { base: e.base, seq: e.seq, replace, ..Entry::default() });
    }
    save(repo, &known)
}

/// `ours`: the versions here go to the remote with the next push, over what it has. Else the remote's replace them.
/// Refused when one of them is not as it was shown.
pub(crate) fn resolve(repo: &Repo, list: &[&Waiting], ours: bool) -> Result<()> {
    let _lock = lock(repo)?;
    let mut known = load(repo)?;
    let none = Side::default();
    let mut cmds = vec![];
    for w in list {
        if here_of(repo, &w.unit)? != w.here {
            let why = format!("{} changed meanwhile: run the command again", called(&w.unit));
            return Err(Error::new(LOCKED, "busy", why));
        }
        let there = w.there.as_ref().unwrap_or(&none);
        let mut e = known.entry(&w.unit);
        e = Entry { base: Some(there.clone()), seq: e.seq, deleted: e.deleted.take(), send: true, ..Entry::default() };
        if !ours {
            cmds.extend(moves(&w.unit, &w.here, there));
            (e.send, e.deleted) = (false, None);
        }
        known.put(&w.unit, e);
    }
    if !run_cmds(repo, &cmds) {
        return Err(Error::new(LOCKED, "busy", "the records could not be changed: run the command again"));
    }
    save(repo, &known)?;
    for w in list {
        pin(repo, &w.unit, None);
    }
    Ok(())
}

/// Order of kinds in what a person reads: tasks, marks, locks.
pub(crate) fn by_kind(unit: &str) -> usize {
    [BRANCHES, MARKS, LOCKS].iter().position(|k| unit.starts_with(k)).unwrap_or(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str) -> Side {
        Side { id: (!id.is_empty()).then(|| id.to_string()), target: None }
    }

    /// Versions of a history are named by the way to them: `ab` was made from `a`.
    fn verdict(base: Option<&str>, here: &str, there: &str, deleted: Option<&str>) -> Verdict {
        let includes = |a: &Side, b: &Side| match (&a.id, &b.id) {
            (Some(a), Some(b)) => a != b && b.starts_with(a.as_str()),
            _ => false,
        };
        decide(base.map(v).as_ref(), &v(here), &v(there), deleted.map(v).as_ref(), &includes)
    }

    #[test]
    fn three_versions() {
        use Verdict::*;
        // the remote is known to have had `a`
        assert_eq!(verdict(Some("a"), "a", "a", None), Same);
        assert_eq!(verdict(Some("a"), "a", "ab", None), Take);
        assert_eq!(verdict(Some("a"), "a", "", None), Take, "deleted there");
        assert_eq!(verdict(Some("ab"), "ab", "a", None), Take, "undone there");
        assert_eq!(verdict(Some("a"), "ab", "a", None), Keep);
        assert_eq!(verdict(Some("a"), "", "a", Some("a")), Keep, "deleted here");
        assert_eq!(verdict(Some("a"), "", "a", None), Take, "lost here, not deleted");
        assert_eq!(verdict(Some("a"), "ab", "ab", None), Same);
        assert_eq!(verdict(Some("a"), "ab", "ac", None), Conflict);
        assert_eq!(verdict(Some("a"), "ab", "", None), Conflict);
        assert_eq!(verdict(Some("a"), "", "ab", Some("a")), Conflict);
        // one side has the other's change
        assert_eq!(verdict(Some("a"), "ab", "abc", None), Take);
        assert_eq!(verdict(Some("a"), "abc", "ab", None), Keep);
        // going back is a change too
        assert_eq!(verdict(Some("ab"), "abc", "a", None), Conflict);
        assert_eq!(verdict(Some("ab"), "a", "abc", None), Conflict);
        // it is known to have had none
        assert_eq!(verdict(Some(""), "a", "", None), Keep);
        assert_eq!(verdict(Some(""), "a", "b", None), Conflict);
        assert_eq!(verdict(Some(""), "", "b", None), Take);
        // nothing is known
        assert_eq!(verdict(None, "a", "a", None), Same);
        assert_eq!(verdict(None, "a", "", None), Keep);
        assert_eq!(verdict(None, "", "a", None), Take);
        assert_eq!(verdict(None, "ab", "a", None), Keep);
        assert_eq!(verdict(None, "a", "ab", None), Take);
        assert_eq!(verdict(None, "ab", "ac", None), Conflict);
        assert_eq!(verdict(None, "", "a", Some("a")), Keep);
        assert_eq!(verdict(None, "", "ab", Some("a")), Conflict);
    }

    #[test]
    fn a_mark_is_one_record_with_its_commit() {
        let refs: Refs = [("refs/spruce/marks/prod", "1"), ("refs/marks/prod", "2"), ("refs/spruce/branches/t", "3")]
            .map(|(r, i)| (r.to_string(), i.to_string()))
            .into();
        let u = units(&refs);
        assert_eq!(u.len(), 2);
        assert_eq!(u["refs/spruce/marks/prod"], Side { id: Some("1".into()), target: Some("2".into()) });
    }
}

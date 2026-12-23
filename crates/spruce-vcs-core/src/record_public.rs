//! What others get of this clone's records when they can read the remote: public copies under names of their own.
//!
//! A task's record and a mark hold what people wrote and who they are, and their names say what is being done. Unless the
//! destination is known to be private ([`crate::visibility`]), a push sends in their place copies made here: the same
//! statuses, commit ids, times and relationships, nothing else, by nobody, at `refs/spruce/branches/task-<id>`,
//! `refs/spruce/marks/mark-<id>` and `refs/marks/mark-<id>` ([`crate::anonymous`]). A copy's only parent is the copy
//! before it, so no commit that says more can be reached from it. Making a copy of a copy gives the same commit: the
//! records of others that came as copies are ordinary records here, and go back the same way.
//!
//! Everything in this clone goes on working with the full records: names and ids are translated where git is told what to
//! send ([`outgoing`]) and where its answer is read ([`incoming`]). `<common dir>/spruce/public/records/<name>` has which
//! copy stands for which commit; without it copies are made again and come out the same. A copy someone else has changed on
//! the remote (moved a mark, landed a task) becomes a change of the full record here: [`import`].
//!
//! The lock table is no such record: it goes as it is, or locks would hold nobody back.

use crate::anonymous::{self, Ids, Kind, is_oid};
use crate::error::{Error, INTEGRITY, Result};
use crate::marks::Mark;
use crate::meta::{BranchMeta, ForkedFrom, Reverted, Revision};
use crate::record_sync::{self as sync, Side};
use crate::records::{BRANCHES, MARKS, Refs, TARGETS, refs_under};
use crate::repo::{RefUpdate, Repo};
use std::collections::{BTreeMap, BTreeSet};

/// Author of a record in a public copy.
const NOBODY: &str = "anonymous";
/// Commits whose copies are remembered for each record: what the remote may still have.
const REMEMBERED: usize = 32;

/// The kind of a record that is not published as it is.
fn kind_of(unit: &str) -> Option<Kind> {
    if unit.starts_with(BRANCHES) { Some(Kind::Task) } else { unit.starts_with(MARKS).then_some(Kind::Mark) }
}

/// The ref belongs to a record that is not published as it is.
pub(crate) fn is_protected(r: &str) -> bool {
    r.starts_with(TARGETS) || kind_of(r).is_some()
}

/// The name of a record in public copies, as the ref of the unit. `None`: it has none (the lock table).
fn public_unit(ids: &Ids, unit: &str) -> Option<String> {
    let kind = kind_of(unit)?;
    let prefix = if kind == Kind::Task { BRANCHES } else { MARKS };
    Some(format!("{prefix}{}", ids.id(kind, unit.strip_prefix(prefix)?)))
}

/// The unit has a name of its own here, and another one in public copies.
pub(crate) fn is_own(unit: &str) -> bool {
    let name = unit.strip_prefix(BRANCHES).or_else(|| unit.strip_prefix(MARKS)).unwrap_or_default();
    kind_of(unit).is_some_and(|k| !anonymous::is_id(k, name))
}

// ---- what a copy says ----

fn oid(s: &str) -> String {
    if is_oid(s) { s.into() } else { String::new() }
}

fn some_oid(s: &Option<String>) -> Option<String> {
    s.clone().filter(|s| is_oid(s))
}

/// Every field is named here: a new one of [`BranchMeta`] has to be decided about before this compiles.
fn public_task(m: &BranchMeta, ids: &Ids) -> BranchMeta {
    let task = |n: &Option<String>| n.as_ref().map(|n| ids.id(Kind::Task, n)).filter(|n| !n.is_empty());
    let revision = |r: &Revision| Revision {
        n: r.n,
        head: oid(&r.head),
        base: oid(&r.base),
        time: anonymous::time(&r.time),
        desc: String::new(),
    };
    let reverted = |r: &Reverted| Reverted { merged_as: oid(&r.merged_as), reverted_by: oid(&r.reverted_by) };
    BranchMeta {
        format: crate::meta::FORMAT,
        name: ids.id(Kind::Task, &m.name),
        author: NOBODY.into(),
        created: anonymous::time(&m.created),
        base: oid(&m.base),
        status: m.status,
        head: oid(&m.head),
        ready_head: some_oid(&m.ready_head),
        merged_as: some_oid(&m.merged_as),
        closed_reason: None,
        merged_by: None,
        external_id: None,
        parent: task(&m.parent),
        parent_head: some_oid(&m.parent_head),
        structural: vec![],
        split_from: task(&m.split_from),
        forked_from: m
            .forked_from
            .as_ref()
            .map(|f| ForkedFrom { session: ids.id(Kind::Session, &f.session), step: f.step })
            .filter(|f| !f.session.is_empty()),
        revisions: m.revisions.iter().map(revision).collect(),
        conflicts: vec![],
        reverted: m.reverted.iter().map(reverted).collect(),
        pr: None,
        policy_override: None,
        // (the commit with the reviews stays here: nobody could look it up)
        landed_review: None,
        description: String::new(),
    }
}

fn public_mark(m: &Mark, ids: &Ids) -> Mark {
    Mark {
        format: crate::marks::FORMAT,
        name: ids.id(Kind::Mark, &m.name),
        target: oid(&m.target),
        paths: vec![],
        paused: m.paused,
        paused_reason: None,
        created: anonymous::time(&m.created),
        author: NOBODY.into(),
    }
}

/// The event of a record as a copy's commit message: its kind, and commit ids where there are some.
fn public_event(kind: Kind, msg: &str) -> String {
    let msg = crate::util::first_line(msg.trim());
    let word = |s: &str| s.split([' ', ':']).next().unwrap_or_default().to_string();
    let two = |s: &str| {
        let range = s.split([' ', ':']).nth(1).and_then(|r| r.split_once(".."));
        range.filter(|(a, b)| is_oid(a) && is_oid(b)).map(|(a, b)| format!("{} {a}..{b}", word(s)))
    };
    let one = |s: &str, lead: &str| s.strip_prefix(lead).filter(|id| is_oid(id)).map(|id| format!("{lead}{id}"));
    let known = match kind {
        Kind::Mark => match word(msg).as_str() {
            "move" | "rollback" => two(msg),
            "create" => one(msg, "create "),
            "check" => one(msg, "check: pass ").or_else(|| one(msg, "check: fail ")),
            w @ ("pause" | "resume" | "log") => Some(w.to_string()),
            _ => None,
        },
        _ => match msg {
            "start" | "push" | "desc" | "ready" | "close" | "reopen" | "adopt" | "resolve" | "conflicts"
            | "comment" | "approve" | "request changes" | "restack" => Some(msg.to_string()),
            _ => match word(msg).as_str() {
                "merge" => one(msg, "merge "),
                "merged" => one(msg, "merged "),
                "reverted" => one(msg, "reverted by "),
                w @ ("pull" | "split") => Some(w.to_string()),
                _ => None,
            },
        },
    };
    known.unwrap_or_else(|| "update".into())
}

/// A commit of a record: what its file, message and time say.
struct Step {
    text: String,
    message: String,
    when: i64,
    parent: Option<String>,
}

fn file_of(kind: Kind) -> &'static str {
    if kind == Kind::Mark { "mark.toml" } else { "branch.toml" }
}

/// The message, committer time and first parent of a raw commit.
fn parse_commit(raw: &[u8]) -> Option<(String, i64, Option<String>)> {
    let raw = String::from_utf8_lossy(raw);
    let (head, message) = raw.split_once("\n\n")?;
    let when = head.lines().find_map(|l| l.strip_prefix("committer "))?;
    let when = when.rsplit(' ').nth(1)?.parse::<i64>().ok()?.max(0);
    let parent = head.lines().find_map(|l| l.strip_prefix("parent ")).map(String::from);
    Some((message.to_string(), when, parent))
}

fn step(raw: Option<Vec<u8>>, file: Option<Vec<u8>>) -> Option<Step> {
    let (message, when, parent) = parse_commit(&raw?)?;
    Some(Step { text: String::from_utf8(file?).ok()?, message, when, parent })
}

/// The commits of a record from `tip` back, newest first, until `stop` knows one (it is not among them) or the record
/// begins (its first commit is made on one of the code).
fn steps(repo: &Repo, kind: Kind, tip: &str, stop: &dyn Fn(&str) -> bool) -> Result<Vec<(String, Step)>> {
    let file = file_of(kind);
    let mut found: Vec<(String, Step)> = vec![];
    let mut next = Some(tip.to_string());
    // one by one while it is about the last few, then many at once
    while let Some(at) = next.take().filter(|c| !stop(c)) {
        if found.len() < 3 {
            let mut both = repo.git.read_many(&[at.clone(), format!("{at}:{file}")])?.into_iter();
            let Some(s) = step(both.next().flatten(), both.next().flatten()) else { break };
            next = s.parent.clone();
            found.push((at, s));
            continue;
        }
        let list = repo.git.run(&["rev-list", "--first-parent", "--max-count=200", &at])?;
        let ids: Vec<&str> = list.lines().collect();
        let specs: Vec<String> = ids.iter().flat_map(|c| [c.to_string(), format!("{c}:{file}")]).collect();
        let mut objects = repo.git.read_many(&specs)?.into_iter();
        for c in &ids {
            if stop(c) {
                return Ok(found);
            }
            let (raw, text) = (objects.next().flatten(), objects.next().flatten());
            let Some(s) = step(raw, text) else { return Ok(found) };
            next = s.parent.clone();
            found.push((c.to_string(), s));
        }
        if ids.is_empty() {
            break;
        }
    }
    Ok(found)
}

/// The file and the message of the copy of one commit.
fn cleaned(kind: Kind, ids: &Ids, of: &str, s: &Step) -> Result<(String, String)> {
    let text = if kind == Kind::Mark {
        let m: Mark = toml::from_str(&s.text)?;
        crate::util::check_format("mark metadata", of, m.format, crate::marks::FORMAT)?;
        toml::to_string(&public_mark(&m, ids))?
    } else {
        let m: BranchMeta = toml::from_str(&s.text)?;
        crate::util::check_format("branch metadata", of, m.format, crate::meta::FORMAT)?;
        toml::to_string(&public_task(&m, ids))?
    };
    Ok((text, format!("{}\n", public_event(kind, &s.message))))
}

fn write(repo: &Repo, kind: Kind, text: &str, parent: Option<&str>, msg: &str, when: i64) -> Result<String> {
    repo.check_record(file_of(kind), text.as_bytes(), msg)?;
    let tree = repo.write_tree(&[(file_of(kind).to_string(), repo.write_blob(text.as_bytes())?)])?;
    anonymous::commit(repo, &tree, parent, msg, when)
}

/// Whether a commit of a record is one of a public copy as this spruce makes them: its raw text without the parents, and
/// its file. (Its parents are looked at one by one.)
pub(crate) fn is_public(r: &str, commit: &str, text: &str) -> bool {
    let Some(kind) = kind_of(r) else { return false };
    let Some(s) = step(Some(commit.as_bytes().to_vec()), Some(text.as_bytes().to_vec())) else { return false };
    let Ok((clean, msg)) = cleaned(kind, &Ids::reader(), "", &s) else { return false };
    let tree = commit.lines().next().and_then(|l| l.strip_prefix("tree ")).unwrap_or_default();
    let name = r.rsplit('/').next().unwrap_or_default();
    clean == text
        && anonymous::is_id(kind, name)
        && commit == anonymous::commit_text(tree, s.parent.as_deref(), &msg, s.when)
}

// ---- which copy stands for which commit ----

/// Pairs (commit here, its copy) of one record, the newest last.
struct Pairs {
    file: std::path::PathBuf,
    list: Vec<(String, String)>,
    changed: bool,
}

impl Pairs {
    fn read(repo: &Repo, public: &str) -> Pairs {
        let kind = if public.starts_with(MARKS) { "marks" } else { "branches" };
        let name = public.rsplit('/').next().unwrap_or_default();
        let file = repo.common_dir.join("spruce/public/records").join(kind).join(name);
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let pairs = text.lines().filter_map(|l| l.split_once(' ')).filter(|(a, b)| is_oid(a) && is_oid(b));
        let list = pairs.map(|(a, b)| (a.to_string(), b.to_string())).collect();
        Pairs { file, list, changed: false }
    }

    fn copy_of(&self, commit: &str) -> Option<&String> {
        self.list.iter().rev().find(|(l, _)| l == commit).map(|(_, c)| c)
    }

    fn local_of(&self, copy: &str) -> Option<&String> {
        self.list.iter().rev().find(|(_, c)| c == copy).map(|(l, _)| l)
    }

    fn add(&mut self, local: &str, copy: &str) {
        self.list.retain(|(l, _)| l != local);
        self.list.push((local.into(), copy.into()));
        self.changed = true;
    }

    /// (one that is lost: copies are made again)
    fn save(&self) {
        if !self.changed {
            return;
        }
        let from = self.list.len().saturating_sub(REMEMBERED);
        let text: String = self.list[from..].iter().map(|(a, b)| format!("{a} {b}\n")).collect();
        let _ = crate::journal::write_atomic(&self.file, text.as_bytes());
    }
}

pub(crate) fn is_here(repo: &Repo, commit: &str) -> bool {
    match &repo.odb {
        Some(o) => o.has("commit", commit),
        None => repo.git.ok(&["cat-file", "-e", &format!("{commit}^{{commit}}")]),
    }
}

/// The public copy of `commit` of the record `unit`, made now when there is none yet.
fn copy_of(repo: &Repo, ids: &Ids, unit: &str, commit: &str) -> Result<String> {
    let (Some(kind), Some(public)) = (kind_of(unit), public_unit(ids, unit)) else { return Ok(commit.into()) };
    let mut pairs = Pairs::read(repo, &public);
    let known = |pairs: &Pairs, c: &str| pairs.copy_of(c).filter(|copy| is_here(repo, copy)).cloned();
    if let Some(copy) = known(&pairs, commit) {
        return Ok(copy);
    }
    let list = steps(repo, kind, commit, &|c| known(&pairs, c).is_some())?;
    let Some((_, oldest)) = list.last() else {
        return Err(Error::new(INTEGRITY, "bad_meta", format!("{commit} is no commit of a record")));
    };
    let mut copy = oldest.parent.as_ref().and_then(|p| known(&pairs, p));
    for (c, s) in list.iter().rev() {
        let (text, msg) = cleaned(kind, ids, c, s)?;
        copy = Some(write(repo, kind, &text, copy.as_deref(), &msg, s.when)?);
    }
    let copy = copy.expect("a step");
    pairs.add(commit, &copy);
    // (only looking: the copies are gone after that)
    if !repo.git.scratch() {
        pairs.save();
    }
    Ok(copy)
}

/// The commit here that the copy `found` on the remote stands for. One that someone else made there becomes a change of
/// the full record it was made from (`last`: the ones known here).
fn local_of(repo: &Repo, ids: &Ids, unit: &str, found: &str, last: &[String]) -> Result<String> {
    let (Some(kind), Some(public)) = (kind_of(unit), public_unit(ids, unit)) else { return Ok(found.into()) };
    let pairs = Pairs::read(repo, &public);
    if let Some(l) = pairs.local_of(found).filter(|l| is_here(repo, l)) {
        return Ok(l.clone());
    }
    for l in last {
        if l == found || copy_of(repo, ids, unit, l).is_ok_and(|c| c == found) {
            return Ok(l.clone());
        }
    }
    let mut pairs = Pairs::read(repo, &public);
    let known = |c: &str| pairs.local_of(c).filter(|l| is_here(repo, l)).cloned();
    let mut list = steps(repo, kind, found, &|c| known(c).is_some())?;
    let from = list.last().and_then(|(_, s)| s.parent.as_ref()).and_then(|p| known(p));
    let Some(mut at) = from.or_else(|| {
        // made from nothing this clone knows: its last state, on what is here
        list.truncate(1);
        last.first().cloned()
    }) else {
        return Ok(found.into());
    };
    for (c, s) in list.iter().rev() {
        at = import(repo, kind, &at, s)?;
        pairs.add(&at, c);
    }
    pairs.save();
    Ok(at)
}

/// The remote has nothing of the record `unit` that is not in `commit`, a version here: neither under its own name nor as a
/// public copy. `there`: the commit the remote has of a unit.
pub(crate) fn is_known(
    repo: &Repo,
    ids: Option<&Ids>,
    unit: &str,
    commit: &str,
    there: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let within = |c: &str| c == commit || repo.git.is_ancestor(c, commit);
    let public = ids.and_then(|i| public_unit(i, unit)).filter(|p| p != unit);
    let copy = public.and_then(|p| there(&p).map(|c| (p, c)));
    there(unit).is_none_or(|c| within(&c))
        && copy.is_none_or(|(p, c)| Pairs::read(repo, &p).local_of(&c).is_some_and(|c| within(c)))
}

/// The full record `onto` with what a public copy, changed by someone else, says now: the same commit in every fetch.
fn import(repo: &Repo, kind: Kind, onto: &str, s: &Step) -> Result<String> {
    let file = file_of(kind);
    let old = repo.git.read_many(&[format!("{onto}:{file}")])?.remove(0).unwrap_or_default();
    let old = String::from_utf8_lossy(&old);
    let text = if kind == Kind::Mark {
        let (mut m, new): (Mark, Mark) = (toml::from_str(&old)?, toml::from_str(&s.text)?);
        m.target = Some(new.target).filter(|t| is_oid(t)).unwrap_or(m.target);
        m.paused = new.paused;
        m.paused_reason = m.paused_reason.filter(|_| new.paused);
        toml::to_string(&m)?
    } else {
        let (mut m, new): (BranchMeta, BranchMeta) = (toml::from_str(&old)?, toml::from_str(&s.text)?);
        m.status = new.status;
        m.head = Some(new.head).filter(|h| is_oid(h)).unwrap_or(m.head);
        m.base = Some(new.base).filter(|b| is_oid(b)).unwrap_or(m.base);
        (m.ready_head, m.merged_as) = (some_oid(&new.ready_head), some_oid(&new.merged_as));
        if new.parent.is_none() {
            (m.parent, m.parent_head) = (None, None);
        }
        // (by whom, and why, stays with the state it was said of)
        m.merged_by = m.merged_by.filter(|_| m.merged_as.is_some());
        m.closed_reason = m.closed_reason.filter(|_| m.status == crate::meta::Status::Closed);
        let more = new.revisions.into_iter().skip(m.revisions.len());
        m.revisions.extend(more);
        let more = new.reverted.into_iter().skip(m.reverted.len());
        m.reverted.extend(more);
        toml::to_string(&m)?
    };
    let mut entries = vec![(file.to_string(), repo.write_blob(text.as_bytes())?)];
    for line in repo.git.run(&["ls-tree", onto])?.lines() {
        if let Some((info, name)) = line.split_once('\t')
            && let Some(id) = info.strip_prefix("100644 blob ")
            && name != file
        {
            entries.push((name.to_string(), id.to_string()));
        }
    }
    let tree = repo.write_tree(&entries)?;
    anonymous::commit(repo, &tree, Some(onto), &format!("{}\n", public_event(kind, &s.message)), s.when)
}

// ---- to the remote ----

/// One ref of a push as git is told of it.
pub(crate) struct Sent {
    pub src: Option<String>,
    pub dst: String,
    /// What the remote must have there; `None`: nothing.
    pub lease: Option<String>,
    /// Which of the updates it is for.
    pub of: usize,
}

impl Sent {
    /// The options and the refspec of `git push` for it.
    pub(crate) fn lease(&self) -> String {
        format!("--force-with-lease={}:{}", self.dst, self.lease.as_deref().unwrap_or_default())
    }

    pub(crate) fn spec(&self) -> String {
        format!("{}:{}", self.src.as_deref().unwrap_or_default(), self.dst)
    }
}

/// A full record can only be here: others may read the remote, which gets copies.
pub(crate) fn only_here(repo: &Repo) -> bool {
    !repo.destination().is_private()
}

/// What each side of a record has on the remote, as this clone last saw it under the name `unit`.
fn seen(refs: &Refs, repo: &Repo, unit: &str) -> Side {
    let mut side = Side::default();
    for (r, target) in sync::refs_of(unit) {
        side.set(target, refs.get(&sync::tracking(repo, &r)).cloned());
    }
    side
}

/// What a push of `updates` sends, with the version each may replace. Records go as public copies unless the destination
/// is private; a record that is published in one form is replaced there when it goes out in the other, as far as only this
/// clone can have written it. Asks about the destination only when there are such records.
pub(crate) fn outgoing(repo: &Repo, updates: &[&RefUpdate]) -> Result<Vec<Sent>> {
    let leases = sync::leases(repo, updates);
    let direct =
        |i: usize| Sent { src: updates[i].src.clone(), dst: updates[i].dst.clone(), lease: leases[i].clone(), of: i };
    let is_record = |i: &usize| is_protected(&updates[*i].dst);
    let all = || 0..updates.len();
    if !all().any(|i| is_record(&i)) {
        return Ok(all().map(direct).collect());
    }
    let private = repo.destination().is_private();
    let ids = match private {
        true => Ids::existing(repo),
        false => Some(Ids::of(repo)?),
    };
    let Some(ids) = ids else { return Ok(all().map(direct).collect()) };
    let mut sent: Vec<Sent> = all().filter(|i| !is_record(i)).map(direct).collect();
    let refs = refs_under(repo, &[&sync::tracking(repo, "refs/spruce/")]).ok_or_else(sync::unreadable)?;
    let mut by_unit: BTreeMap<String, Vec<(bool, usize)>> = BTreeMap::new();
    for i in all().filter(is_record) {
        let (unit, target) = sync::unit_of(&updates[i].dst);
        by_unit.entry(unit).or_default().push((target, i));
    }
    for (unit, ups) in by_unit {
        let public = public_unit(&ids, &unit).unwrap_or_else(|| unit.clone());
        let own = public != unit;
        let there = seen(&refs, repo, &public);
        if private && (!own || there.absent()) {
            sent.extend(ups.iter().map(|(_, i)| direct(*i)));
            continue;
        }
        // the record as it will be, whole: under another name the remote may have only a part of it, or none
        let mut new = sync::here_of(repo, &unit)?;
        ups.iter().for_each(|(t, i)| new.set(*t, updates[*i].src.clone()));
        let of = |target: bool| ups.iter().find(|(t, _)| *t == target);
        let any = ups[0].1;
        let full = if own { seen(&refs, repo, &unit) } else { Side::default() };
        // what the copy there may be replaced with: the one this change was made from
        let expected = |target: bool| -> Result<Option<String>> {
            Ok(match (there.get(target), of(target)) {
                (None, _) => None,
                (some, None) => some.clone(),
                // (the version it was made from is the one published under the record's own name)
                (some, Some((_, i))) if leases[*i].is_some() && leases[*i] == *full.get(target) => some.clone(),
                (Some(_), Some((_, i))) => match &leases[*i] {
                    Some(l) if !target => Some(copy_of(repo, &ids, &unit, l)?),
                    l => l.clone(),
                },
            })
        };
        let gone = new.absent();
        for (target, public_ref) in [false, true].into_iter().filter_map(|t| Some((t, sync::ref_of(&public, t)?))) {
            let i = of(target).map_or(any, |(_, i)| *i);
            let full_ref = sync::ref_of(&unit, target).unwrap_or_default();
            if gone || private {
                if there.get(target).is_some() {
                    sent.push(Sent { src: None, dst: public_ref, lease: expected(target)?, of: i });
                }
                let (src, lease) = (new.get(target).clone(), full.get(target).clone());
                if src != lease {
                    sent.push(Sent { src, dst: full_ref, lease, of: i });
                }
                continue;
            }
            let src = match new.get(target) {
                Some(id) if !target => Some(copy_of(repo, &ids, &unit, id)?),
                id => id.clone(),
            };
            if src != *there.get(target) || of(target).is_some() && src.is_some() {
                sent.push(Sent { src, dst: public_ref, lease: expected(target)?, of: i });
            }
        }
    }
    Ok(sent)
}

// ---- from the remote ----

/// The names of this clone's records in public copies: public unit → unit.
fn own_units(repo: &Repo, ids: &Ids) -> BTreeMap<String, String> {
    let units = sync::known_units(repo).into_iter().filter(|u| is_own(u));
    units.filter_map(|u| Some((public_unit(ids, &u)?, u))).collect()
}

/// `found` (refs of records on the remote, with ids) as this clone knows them: public copies of its own records under the
/// records' names, with the commits they stand for.
pub(crate) fn incoming(repo: &Repo, found: Refs) -> Result<Refs> {
    let Some(ids) = Ids::existing(repo) else { return Ok(found) };
    let own = own_units(repo, &ids);
    let mut all = sync::units(&found);
    let copies: Vec<(String, Side)> =
        all.iter().filter(|(u, _)| own.contains_key(*u)).map(|(u, s)| (u.clone(), s.clone())).collect();
    for (public, mut side) in copies {
        let unit = &own[&public];
        all.remove(&public);
        if let Some(c) = side.get(false).clone() {
            side.set(false, Some(local_of(repo, &ids, unit, &c, &sync::last_known(repo, unit))?));
        }
        // the form it was published in before is still there: it counts when it was made later
        let newer = all.get(unit).is_some_and(|full| sync::made_from(repo, &side, full));
        if !newer {
            all.insert(unit.clone(), side);
        }
    }
    let refs = all.iter().flat_map(|(u, s)| sync::refs_of(u).filter_map(|(r, t)| Some((r, s.get(t).clone()?))));
    Ok(refs.collect())
}

/// Bring the public copies of this clone's records among `found` here, as [`crate::records::on_remote`] listed them, and
/// forget those that are not there any more.
pub(crate) fn follow(repo: &Repo, found: &Refs) -> Result<()> {
    let Some(ids) = Ids::existing(repo) else { return Ok(()) };
    let own = own_units(repo, &ids);
    let (mut specs, mut gone) = (vec![], vec![]);
    for (r, _) in own.keys().flat_map(|u| sync::refs_of(u)) {
        let kept = sync::tracking(repo, &r);
        match (found.get(&r), repo.git.rev(&kept)) {
            (Some(id), k) if k.as_ref() != Some(id) => specs.push(format!("+{r}:{kept}")),
            (None, Some(_)) => gone.push(format!("delete {kept}")),
            _ => {}
        }
    }
    crate::journal_sync::apply_ref_cmds(repo, &gone);
    for some in specs.chunks(400) {
        let mut args = vec!["fetch", "--quiet", "--no-prune", "--no-tags", "--no-write-fetch-head", "--refmap="];
        args.push(&repo.remote);
        args.extend(some.iter().map(String::as_str));
        repo.git.run(&args)?;
    }
    Ok(())
}

/// The refs of public copies a fetch asks for too: those of this clone's units that `want` takes.
pub(crate) fn also(repo: &Repo, want: &dyn Fn(&str) -> bool) -> BTreeSet<String> {
    let Some(ids) = Ids::existing(repo) else { return BTreeSet::new() };
    own_units(repo, &ids).into_iter().filter(|(_, u)| want(u)).map(|(p, _)| p).collect()
}

/// The name under which the remote has the record ref `r` in public copies, when it was seen there.
pub(crate) fn public_name(repo: &Repo, r: &str) -> Option<String> {
    let public = public_unit(&Ids::existing(repo)?, r).filter(|p| p != r)?;
    repo.git.rev(&sync::tracking(repo, &public)).map(|_| public)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_say_their_kind_and_commits_only() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let task = |m: &str| public_event(Kind::Task, m);
        assert_eq!(task("start"), "start");
        assert_eq!(task(&format!("merged {a}")), format!("merged {a}"));
        assert_eq!(task(&format!("reverted by {a}")), format!("reverted by {a}"));
        assert_eq!(task("merge secret"), "update");
        assert_eq!(task("pull main (auto) into fix-login"), "pull");
        assert_eq!(task("split 2 file(s) into fix-login"), "split");
        assert_eq!(task("pr open https://github.com/o/n/pull/1"), "update");
        assert_eq!(task("ready\n\nsecret"), "ready");
        let mark = |m: &str| public_event(Kind::Mark, m);
        assert_eq!(mark(&format!("create {a}\n")), format!("create {a}"));
        assert_eq!(mark(&format!("rollback {a}..{b}: it broke")), format!("rollback {a}..{b}"));
        assert_eq!(mark(&format!("move {a}..secret")), "update");
        assert_eq!(mark("pause: at home"), "pause");
        assert_eq!(mark("log: at home"), "log");
        assert_eq!(mark(&format!("check: fail {a}")), format!("check: fail {a}"));
        // a copy of a copy is the same
        for m in ["pull", "split", "update", "log", "pause"] {
            let k = if matches!(m, "log" | "pause") { Kind::Mark } else { Kind::Task };
            assert_eq!(public_event(k, m), m);
        }
    }
}

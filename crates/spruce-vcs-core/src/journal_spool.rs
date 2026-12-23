//! Steps on their way into a journal, and the ones that did not get there.
//!
//! A step is accepted first and published after that. Accepted, it is one file in the private folder of its journal
//! source: a stable id, the time it was made, its (masked) contents, its attachments and the name of its snapshot,
//! whose contents are in the store by then. Published, it is an event of the session, which carries the id; the file
//! goes away. When publishing fails (no space, a lock nobody gives back) or the process is stopped, the file stays, and
//! the next step of the session, the next successful `spruce` command or [`Repo::journal_replay`] publishes it. Nothing
//! is taken from the worktree again: a replayed step is what it was.
//!
//! ```text
//! <common git dir>/spruce/journal-spool/              source `normal`
//! <common git dir>/spruce/journal-local/spool/        source `local`
//! <common git dir>/spruce/journal-remotes/<id>/spool/ a `remote` source
//!     pending/<session>-<order>-<id>   accepted steps (session and id as hashes)
//!     reserve                          room for the notes on lost steps, taken in advance
//!     destination                      which journal repository the source is for (`remote`)
//! ```
//!
//! - **Order**: the steps of a session are numbered as they are accepted, and published in that order; one that cannot
//!   be published holds back those behind it. One process at a time publishes for a source (a lock of the kernel, given
//!   back when the process ends in whatever way).
//! - **Once**: a process stopped between publishing and deleting the file leaves both. Before a file is published the
//!   session is searched for its id when it has moved on since the step was accepted.
//! - **Durable**: before the caller is told that a step waits, its file is synced to the disk.
//! - **Lost**: a step that cannot be accepted either is noted in `reserve`, a file of fixed size written over in place:
//!   when, what kind and why, never what was in it. When its slots are used up, the rest is counted.
//! - **Protection**: everything is checked and masked before the first byte is written, as for the journal itself, and
//!   checked again when a step is replayed, as it was stored and then as it is masked now, with the whole tree of its
//!   snapshot: rules that became stricter meanwhile hold. A refused step is dropped and noted, never kept for later.
//!
//! Nothing here is an event or a journal ref, so no exchange with a remote takes it along, and nothing here starts one.

use crate::error::{Error, GENERAL, INTEGRITY, Result, USAGE};
use crate::journal::{self, Event, Rec, SnapshotSource};
use crate::journal_store::{self as store, Store, private_dir};
use crate::repo::Repo;
use crate::util::{now, ts_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read as _, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Format of a stored step this build writes. A newer one is left where it is.
const FORMAT: u32 = 1;
/// How long a step waits for its turn to be published before it is left to a later command.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long a replay waits for others that publish: they, or the next command, do the work as well.
const REPLAY_PATIENCE: Duration = Duration::from_millis(500);
/// The refs that keep the snapshots of waiting steps from git's cleaning up. No push names them.
const PINS: &str = "refs/spruce/journal-pending/";

// ---- what callers see ----

/// What became of a step (see [`Repo::journal_accept`]).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum StepOutcome {
    /// It is in the journal: the event as it was published, now or by an earlier call with the same id.
    Recorded(Box<Event>),
    /// It is safe on disk, and will be published as it is by the next step of the session, the next successful
    /// `spruce` command or [`Repo::journal_replay`].
    Queued(Unrecorded),
    /// It was not kept. The loss is noted ([`Unrecorded::noted`]) and counted in [`Repo::journal_unrecorded`].
    Skipped(Unrecorded),
}

/// A step that is not in the journal, or not yet.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct Unrecorded {
    /// The id of the step: the caller's, or the one it was given. Calling again with it never records it twice.
    pub id: String,
    /// The journal source it belongs to.
    pub source: String,
    /// Why, in general words: nothing of the step, no path and no output of a program.
    pub reason: String,
    /// A skipped step: the loss is on disk. `false`: not even that could be written.
    pub noted: bool,
    /// The tree of its snapshot, when it was taken.
    #[serde(skip)]
    pub(crate) shot: Option<(String, Option<String>)>,
}

impl StepOutcome {
    /// The event, when the step is in the journal; else an error (`journal_queued`, `journal_skipped`).
    pub fn event(self) -> Result<Event> {
        let (slug, what, u) = match self {
            StepOutcome::Recorded(e) => return Ok(*e),
            StepOutcome::Queued(u) => (QUEUED, "the journal step waits to be written", u),
            StepOutcome::Skipped(u) => (SKIPPED, "the journal step was not kept", u),
        };
        Err(Error::new(GENERAL, slug, format!("{what}: {}", u.reason))
            .data(json!({ "id": u.id, "source": u.source, "reason": u.reason, "noted": u.noted }))
            .next("spruce journal"))
    }
}

impl StepOutcome {
    /// Nothing is left to do for the caller: the step is in the journal, or will be. A lost one is an error.
    pub fn kept(self) -> Result<()> {
        match self {
            StepOutcome::Skipped(_) => self.event().map(|_| ()),
            _ => Ok(()),
        }
    }
}

/// The id of a step.
#[derive(Clone, Copy, Debug)]
pub enum StepId<'a> {
    /// A new one.
    New,
    /// The caller's own. When the session has a step with it, that is the one: nothing is recorded again.
    Own(&'a str),
    /// The caller's own, for a step it knows not to be there. It only tells a loss from the next one: the same step
    /// skipped twice is one loss.
    Unseen(&'a str),
}

/// The error of [`StepOutcome::event`] for a step that is safe and comes later.
pub const QUEUED: &str = "journal_queued";
/// The error of [`StepOutcome::event`] for a step that is lost.
pub const SKIPPED: &str = "journal_skipped";

/// A step that was not kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Loss {
    pub id: String,
    pub session: String,
    /// The time of the step.
    pub time: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub reason: String,
    /// The caller gave the step again (the same id), and it is in the journal now: it is not counted as skipped.
    #[serde(default)]
    pub recovered: bool,
}

/// The steps of one journal source that are not in its journals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Counts {
    pub source: String,
    /// New sessions are recorded here (in JSON, `spruce journal sources` says it).
    #[serde(skip)]
    pub active: bool,
    /// Steps that wait to be published.
    pub pending: usize,
    /// Steps that were not kept: those in `losses` that were not recovered, and those there was no room to describe.
    pub skipped: u64,
    /// The time of the first and of the last skipped step.
    pub skipped_from: Option<String>,
    pub skipped_to: Option<String>,
    /// What is known of single ones, oldest first.
    pub losses: Vec<Loss>,
}

/// What a replay did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Replay {
    /// Steps that are in the journal now.
    pub published: usize,
    /// Steps the rules of today refuse, or that could not be read: dropped, and noted as skipped.
    pub dropped: usize,
    /// Steps that still wait.
    pub pending: usize,
}

// ---- failures ----

/// Make the points of this module fail in this thread, for tests: `<point>=<what>;...`. The points are `snapshot`,
/// `queue`, `stored`, `accepted`, `sync`, `publish`, `ref`, `published`, `reserve`, `reserve-create`, and of a prune
/// `summary`, `server-summary`, `server-push`, `prune-begin`, `prune-refs`, `prune-files`, `gc`; what: `enospc`
/// (the error of a full disk), `exit` (the process ends there), `wait:<file>` (`<file>.at` is made, and it goes on when
/// `<file>` is there). Another process takes them from `SPRUCE_TEST_JOURNAL`. Does nothing in a release build.
#[doc(hidden)]
pub fn set_faults(spec: &str) {
    FAULTS.with(|f| *f.borrow_mut() = spec.to_string());
}

std::thread_local! {
    static FAULTS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

pub(crate) fn fault(point: &str) -> Result<()> {
    if !cfg!(debug_assertions) {
        return Ok(());
    }
    let mut spec = FAULTS.with(|f| f.borrow().clone());
    let alone = spec.is_empty();
    if alone {
        spec = std::env::var("SPRUCE_TEST_JOURNAL").unwrap_or_default();
    }
    for (_, what) in spec.split(';').filter_map(|s| s.split_once('=')).filter(|(p, _)| *p == point) {
        match what.split_once(':') {
            None if what == "exit" => std::process::exit(86),
            Some(("wait", file)) => {
                std::fs::write(format!("{file}.at"), "")?;
                while !Path::new(file).exists() {
                    // (the test is over, and its folder gone: nobody would ever let this process go on)
                    if alone && Path::new(file).parent().is_some_and(|d| !d.exists()) {
                        std::process::exit(86);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            _ => return Err(std::io::Error::from_raw_os_error(28).into()),
        }
    }
    Ok(())
}

/// The disk, a lock or git kept a step from being written: nothing the caller or the configuration has to change.
fn is_storage(e: &Error) -> bool {
    matches!(e.slug.as_str(), "io" | "git" | "locked" | "busy")
}

/// Why, in words that are the same for every step: an error's own text may show paths, names and contents.
fn reason(e: &Error) -> &'static str {
    let has = |list: &[&str]| list.iter().any(|s| e.message.contains(s));
    if has(&["No space left", "no storage space", "os error 28", "Disk quota", "quota exceeded"]) {
        "no space left on the disk"
    } else if has(&["Read-only file system", "read-only filesystem"]) {
        "the disk is read-only"
    } else if has(&["Permission denied", "permission denied", "insufficient permission"]) {
        "no permission to write"
    } else if matches!(e.slug.as_str(), "locked" | "busy") || has(&["cannot lock ref", "File exists"]) {
        "the journal is locked"
    } else {
        "the journal could not be written"
    }
}

const REFUSED: &str = "refused by the protection rules";
const DAMAGED: &str = "the stored step is damaged";
const NO_SNAPSHOT: &str = "its snapshot is gone";

// ---- a step ----

/// The snapshot of a step, taken when the step was made.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Shot {
    pub tree: String,
    /// The snapshot commit; `None`: the tree is that of the step before, and so is the commit.
    pub commit: Option<String>,
    /// The project commit it was taken on.
    pub base: Option<String>,
    /// The tree `changed` compares with when the session has no snapshot before.
    pub base_tree: Option<String>,
}

/// An accepted step: all an event is made of, but for its number.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Stored {
    format: u32,
    pub id: String,
    pub source: String,
    pub session: String,
    pub agent: String,
    pub kind: String,
    pub summary: String,
    pub data: Value,
    pub branch: Option<String>,
    pub time: String,
    pub keep: bool,
    pub shot: Option<Shot>,
    /// The number of the session's last event when the step was accepted: its own can only come after it.
    pub after: u64,
    /// The session must have steps (see [`Repo::completing`]).
    pub completing: bool,
    /// The limits and masks it was written with ([`rules`]).
    rules: String,
    /// Names and sizes of the attachments, which follow in the file.
    files: Vec<(String, u64)>,
    #[serde(skip)]
    pub attach: Vec<(String, Vec<u8>)>,
}

/// The last event of a session: what names it in the store, and what it says (`None`: spruce cannot read it).
#[derive(Clone, Default)]
pub(crate) struct Tip {
    pub name: Option<String>,
    pub event: Option<Event>,
}

impl Tip {
    fn seq(&self) -> u64 {
        self.event.as_ref().map_or(0, |e| e.seq)
    }
}

/// A step before it is accepted, with what was read on the way.
pub(crate) struct Captured {
    pub shot: Option<Shot>,
    pub branch: Option<String>,
    pub tip: Tip,
    /// Keeps the snapshot from a prune until the step names it.
    pub writing: Option<store::Writing>,
}

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// A short name for some bytes: a step id for what is read again and again until it is recorded.
pub fn digest(bytes: &[u8]) -> String {
    sha(bytes)[..32].to_string()
}

pub(crate) fn hash16(s: &str) -> String {
    sha(s.as_bytes())[..16].to_string()
}

/// The limits and masks of the configuration as it is now.
fn rules(repo: &Repo) -> String {
    let j = &repo.config.journal;
    format!("{} {} {}", j.max_output_bytes, j.redact, hash16(&j.redact_patterns.join("\n")))
}

impl Stored {
    /// What `event.json` says of it, as the step `last` + 1 (`snapshot`: its commit and whether it changed anything).
    pub fn event(&self, last: Option<&Event>, snapshot: Option<String>, changed: bool) -> Event {
        Event {
            format: journal::FORMAT,
            seq: last.map_or(1, |e| e.seq + 1),
            time: self.time.clone(),
            session: self.session.clone(),
            agent: self.agent.clone(),
            branch: self.branch.clone(),
            kind: self.kind.clone(),
            summary: crate::util::one_line(&self.summary, 120),
            data: self.data.clone(),
            snapshot,
            tree: self.shot.as_ref().map(|s| s.tree.clone()),
            changed,
            keep: self.keep || last.is_some_and(|e| e.keep),
            id: Some(self.id.clone()),
        }
    }

    /// The snapshot commit its event names after `last`, and whether the step changed anything. The commit of the step
    /// before is used again when the tree is the same.
    pub fn snapshot(&self, repo: &Repo, store: &Store, last: Option<&Event>) -> Result<(Option<String>, bool)> {
        let Some(shot) = &self.shot else { return Ok((None, false)) };
        let same = last.filter(|e| e.tree.as_deref() == Some(&shot.tree)).and_then(|e| e.snapshot.clone());
        if let Some(s) = same.filter(|s| store.odb().is_none_or(|o| o.has("commit", s))) {
            return Ok((Some(s), false));
        }
        let commit = match &shot.commit {
            Some(c) => c.clone(),
            None => store.write_snapshot(repo, &shot.tree, shot.base.as_deref())?,
        };
        let before = last.and_then(|e| e.tree.as_ref()).or(shot.base_tree.as_ref());
        Ok((Some(commit), before != Some(&shot.tree)))
    }

    /// `event.json` and the message of its commit, checked (safe mode).
    pub fn check_event(repo: &Repo, ev: &Event) -> Result<String> {
        let text = serde_json::to_string_pretty(ev)?;
        repo.check_record("event.json", text.as_bytes(), &format!("{}: {}", ev.kind, ev.summary))?;
        Ok(text)
    }

    /// It goes to a session that must have steps, and this one has none any more.
    pub fn check_there(&self, tip: &Tip) -> Result<()> {
        if self.completing && tip.name.is_none() { Err(gone(&self.session)) } else { Ok(()) }
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let mut body = serde_json::to_vec(self)?;
        body.push(b'\n');
        for (_, bytes) in &self.attach {
            body.extend_from_slice(bytes);
        }
        let mut out = format!("{MAGIC}{}\n", sha(&body)).into_bytes();
        out.extend(body);
        Ok(out)
    }

    /// `Ok(None)`: a newer version wrote it. An error: it is damaged.
    fn decode(bytes: &[u8]) -> std::result::Result<Option<Stored>, ()> {
        let rest = bytes.strip_prefix(MAGIC.as_bytes()).ok_or(())?;
        let (sum, body) = (rest.get(..64).ok_or(())?, rest.get(65..).ok_or(())?);
        if sha(body).as_bytes() != sum {
            return Err(());
        }
        let end = body.iter().position(|&b| b == b'\n').ok_or(())?;
        let head: Value = serde_json::from_slice(&body[..end]).map_err(|_| ())?;
        if head["format"].as_u64().is_none_or(|f| f > FORMAT as u64) {
            return Ok(None);
        }
        let mut s: Stored = serde_json::from_value(head).map_err(|_| ())?;
        let mut at = end + 1;
        for (name, len) in s.files.clone() {
            let to = at.checked_add(len as usize).ok_or(())?;
            s.attach.push((name, body.get(at..to).ok_or(())?.to_vec()));
            at = to;
        }
        Ok(Some(s))
    }

    /// Safe mode: everything that is written of it, before it is.
    fn check(&self, repo: &Repo) -> Result<()> {
        let Some(g) = &repo.guard else { return Ok(()) };
        let mut batch = g.batch();
        batch.record("event.json", &serde_json::to_vec(self)?);
        for (name, bytes) in &self.attach {
            batch.record_name(name.as_bytes());
            batch.record(name, bytes);
        }
        batch.done("journal step")
    }
}

const MAGIC: &str = "spruce step ";

fn gone(session: &str) -> Error {
    Error::not_found("session", format!("session {session} has no journal any more"))
}

/// A step id: the caller's (checked), or a new one.
fn step_id(repo: &Repo, given: StepId) -> Result<String> {
    let (StepId::Own(id) | StepId::Unseen(id)) = given else {
        return Ok(format!("{}{}", crate::util::rand_hex(16), crate::util::rand_hex(16)));
    };
    let bad = |why: &str| Err(Error::new(USAGE, "bad_step_id", format!("a step id {why}")));
    if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b)) {
        return bad("has 1 to 128 letters, digits and - _ . : /");
    }
    // it is written as it is, everywhere: it cannot be masked
    if clean(repo, id, 200) != id { bad("must not look like a secret") } else { Ok(id.to_string()) }
}

/// The id a stored step is written with now: its own, or the hash of one that has come to look like a secret by rules
/// that are newer than it. ([`find`] knows both.)
fn known_as(repo: &Repo, id: &str) -> String {
    if clean(repo, id, 200) == id { id.to_string() } else { digest(id.as_bytes()) }
}

/// A text for a note or a message: in one line, short, and with nothing in it that looks like a secret.
fn clean(repo: &Repo, s: &str, max: usize) -> String {
    let mut t = crate::safe::scrub(s);
    let own = crate::redact::Redactor::new(&repo.config.journal.redact_patterns);
    if let Ok(r) = own {
        t = r.redact(&t);
    }
    if let Some(g) = &repo.guard {
        t = g.scrub(&t);
    }
    let mut t: String = t.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    while t.len() > max {
        t.pop();
    }
    t
}

// ---- accepting ----

/// Accept a step and publish it with what waits before it. An error: the step is refused (what the caller gave, the
/// configuration, safe mode), and nothing of it is kept.
pub(crate) fn append(
    repo: &Repo,
    id: StepId,
    session: &str,
    agent: &str,
    r: Rec,
    snap: Option<SnapshotSource>,
) -> Result<StepOutcome> {
    let mut put = Put {
        given: matches!(id, StepId::Own(_)),
        id: step_id(repo, id)?,
        place: None,
        shot: None,
        done: None,
        waits: None,
    };
    let (kind, time) = (r.kind.clone(), r.time.clone());
    // (a failure lets go of what safe mode holds back for the step)
    let failed = repo.holding(|| put.run(repo, session, agent, r, snap)).err();
    let place = put.place.take();
    let of = |reason: &str, noted: bool, source: &str| Unrecorded {
        id: put.id.clone(),
        source: source.to_string(),
        reason: reason.to_string(),
        noted,
        shot: put.shot.clone(),
    };
    match (put.done.take(), failed, place) {
        (Some(ev), _, Some((store, _))) => {
            if !matches!(id, StepId::New) {
                Spool::of(repo, &store).recovered(&put.id);
            }
            Ok(StepOutcome::Recorded(Box::new(ev)))
        }
        (_, Some(_), Some((store, _))) if put.waits.is_some() => {
            let why = put.waits.unwrap_or_default();
            repo.journal_warning(format!(
                "a journal step waits to be written ({why}; source {}): the next spruce command does it",
                store.id()
            ));
            Ok(StepOutcome::Queued(of(why, false, store.id())))
        }
        (_, Some(e), Some((store, bare))) if is_storage(&e) => {
            let why = reason(&e);
            let noted = lose(repo, &store, &put.id, &bare, &kind, time.as_deref(), why);
            Ok(StepOutcome::Skipped(of(why, noted, store.id())))
        }
        (_, Some(e), _) => Err(e),
        (_, None, _) => Err(Error::new(GENERAL, "journal", "the step has no outcome")),
    }
}

/// One step on its way.
struct Put {
    id: String,
    given: bool,
    place: Option<(Store, String)>,
    /// The tree and the commit of its snapshot.
    shot: Option<(String, Option<String>)>,
    done: Option<Event>,
    /// It is accepted and was not published: why.
    waits: Option<&'static str>,
}

impl Put {
    fn run(&mut self, repo: &Repo, session: &str, agent: &str, r: Rec, snap: Option<SnapshotSource>) -> Result<()> {
        journal::check_step(repo, session, agent, &r)?;
        // where the step goes is settled before anything of it is written
        let (store, session) = store::for_append(repo, session)?;
        self.place = Some((store.clone(), session.clone()));
        let spool = Spool::of(repo, &store);
        if self.given {
            // first what waits, then the journal: a step goes from the one into the other
            if let Some(e) = spool.entries(Some(&session))?.into_iter().find(|e| e.is(&self.id)) {
                return self.settle(repo, &store, &spool, &session, e.name, None);
            }
            if let Some(ev) = find(repo, &store, &session, &self.id)? {
                self.done = Some(ev);
                return Ok(());
            }
        }
        store.check_config(repo)?;
        repo.check_completing(&session, !repo.completes() || store::known(repo, &store, &session))?;
        // a ready tree is resolved first: a bad name leaves the journal as it is
        let ready = match &snap {
            Some(SnapshotSource::Tree(name)) => Some(journal::resolve_tree(repo, name)?),
            _ => None,
        };
        if let Some((tree, _)) = &ready {
            repo.check_tree(tree, "snapshot")?;
        }
        let r = journal::masked(repo, r)?;
        for (name, bytes) in &r.attach {
            repo.check_record(name, bytes, "")?;
        }
        if snap.is_some() {
            fault("snapshot")?;
        }
        let got = match store.is_project() {
            true => journal::capture(repo, &store, &session, &r, &snap, ready)?,
            false => crate::journal_private::capture(repo, &store, &session, &r, &snap, ready)?,
        };
        self.shot = got.shot.as_ref().map(|s| (s.tree.clone(), s.commit.clone()));
        let step = Stored {
            format: FORMAT,
            id: self.id.clone(),
            source: store.id().to_string(),
            session: session.clone(),
            agent: agent.to_string(),
            kind: r.kind,
            summary: r.summary,
            data: r.data,
            branch: got.branch,
            time: r.time.unwrap_or_else(now),
            keep: r.keep,
            shot: got.shot,
            after: got.tip.seq(),
            completing: repo.completes(),
            rules: rules(repo),
            files: r.attach.iter().map(|(n, b)| (n.clone(), b.len() as u64)).collect(),
            attach: r.attach,
        };
        // all of it is looked at before the first byte is written, also what only the event says
        step.check(repo)?;
        if repo.is_safe() {
            let commit = step.shot.as_ref().and_then(|s| s.commit.clone());
            Stored::check_event(repo, &step.event(got.tip.event.as_ref(), commit, false))?;
        }
        if step.shot.is_some() {
            // the stored step names the snapshot: it has to be in the store by then
            match store.is_project() {
                true => repo.git.release_held()?,
                false => store.release_held()?,
            }
        }
        match spool.accept(repo, &store, &step, self.given) {
            Ok(Accepted::Waits(name)) => {
                fault("accepted")?;
                drop(got.writing);
                self.settle(repo, &store, &spool, &session, name, Some((step, got.tip)))
            }
            Ok(Accepted::Published(ev)) => {
                self.done = Some(*ev);
                Ok(())
            }
            Err(e) if !is_storage(&e) => Err(e),
            // no room for the step beside the journal, but maybe in it: after all that waits
            Err(e) => {
                let _alone = spool.publishing(PATIENCE).ok().flatten();
                if drain(repo, &store, &spool, &session, None, None, &mut Drained::default()).is_err()
                    || spool.entries(Some(&session)).map_or(true, |v| !v.is_empty())
                {
                    return Err(e);
                }
                let ev = publish(repo, &store, &step, None)?;
                self.done = Some(ev);
                Ok(())
            }
        }
    }

    /// Publish the accepted step `name` and those before it.
    fn settle(
        &mut self,
        repo: &Repo,
        store: &Store,
        spool: &Spool,
        session: &str,
        name: String,
        own: Option<(Stored, Tip)>,
    ) -> Result<()> {
        let mut out = Drained::default();
        let failed = match spool.publishing(PATIENCE) {
            Ok(Some(_alone)) => match drain(repo, store, spool, session, Some(&name), own, &mut out) {
                Ok(()) => {
                    // (without its event, another process dealt with it meanwhile)
                    self.done = match out.mine {
                        Some(ev) => Some(ev),
                        None => find(repo, store, session, &self.id)?,
                    };
                    return if self.done.is_some() { Ok(()) } else { Err(gone(session)) };
                }
                Err(Stopped { error, refused: true }) => return Err(error),
                Err(Stopped { error, .. }) => error,
            },
            Ok(None) => Error::new(crate::error::LOCKED, "busy", "others are writing to the journal"),
            Err(e) => e,
        };
        // the caller hears that the step is safe: it has to be on the disk itself
        if let Err(e) = spool.sync(&name) {
            let _ = std::fs::remove_file(spool.pending().join(&name));
            return Err(e);
        }
        spool.pin(repo, store, session);
        self.waits = Some(reason(&failed));
        Err(failed)
    }
}

/// The event of the step `id`, when the session has it.
fn find(repo: &Repo, store: &Store, session: &str, id: &str) -> Result<Option<Event>> {
    let (evs, hash) = (store.events(repo, session)?, digest(id.as_bytes()));
    let is = |e: &Event| e.id.as_deref().is_some_and(|i| i == id || i == hash);
    Ok(evs.iter().rev().find(|(_, e)| is(e)).map(|(_, e)| e.clone()))
}

/// Write a step into the journal after `tip` (`None`: it is read).
fn publish(repo: &Repo, store: &Store, step: &Stored, tip: Option<Tip>) -> Result<Event> {
    fault("publish")?;
    let tip = match tip {
        Some(t) => t,
        None => read_tip(repo, store, &step.session)?,
    };
    match store.is_project() {
        true => journal::publish(repo, store, step, tip),
        false => crate::journal_private::publish(repo, store, step, tip),
    }
}

/// The journal moved while a step was being published: is it in there already? (`tip`: where it is now.)
pub(crate) fn already(repo: &Repo, store: &Store, step: &Stored, tip: &Tip) -> Result<Option<Event>> {
    if tip.seq() <= step.after { Ok(None) } else { find(repo, store, &step.session, &step.id) }
}

fn read_tip(repo: &Repo, store: &Store, session: &str) -> Result<Tip> {
    if store.is_project() {
        return journal::project_tip(repo, session);
    }
    Ok(match store.tip(repo, session)? {
        Some((name, e)) => Tip { name: Some(name), event: Some(e) },
        None => Tip::default(),
    })
}

// ---- publishing what waits ----

#[derive(Default)]
struct Drained {
    /// The event of the step that was asked for.
    mine: Option<Event>,
    published: usize,
    dropped: usize,
}

/// A step could not be published: it and all behind it wait. `refused`: it was the one asked for, it was refused and
/// waits no more.
struct Stopped {
    error: Error,
    refused: bool,
}

impl From<Error> for Stopped {
    fn from(error: Error) -> Stopped {
        Stopped { error, refused: false }
    }
}

/// Publish the waiting steps of a session in their order, up to `upto` (all without it). `own`: that step and the tip it
/// was made on, when this very call made it: it was checked a moment ago. The caller has [`Spool::publishing`].
fn drain(
    repo: &Repo,
    store: &Store,
    spool: &Spool,
    session: &str,
    upto: Option<&str>,
    mut own: Option<(Stored, Tip)>,
    out: &mut Drained,
) -> std::result::Result<(), Stopped> {
    let mut all = spool.entries(Some(session))?;
    if let Some(name) = upto {
        match all.iter().position(|e| e.name == name) {
            Some(i) => all.truncate(i + 1),
            None => return Ok(()),
        }
    }
    // when nothing else waits, the tip read before the step was accepted will do: writing compares
    let start = match (&own, all.len()) {
        (Some((_, tip)), 1) => tip.clone(),
        _ if all.is_empty() => return Ok(()),
        _ => read_tip(repo, store, session)?,
    };
    let mut tip = Some(start.clone());
    for e in all {
        let mine = upto == Some(e.name.as_str());
        let path = spool.pending().join(&e.name);
        let fresh = own.take_if(|_| mine).map(|(s, _)| s);
        let checked = fresh.is_some();
        let step = match fresh.map_or_else(|| spool.read(&path), |s| Ok(Read::Step(Box::new(s))))? {
            Read::Step(s) => *s,
            Read::Gone => continue,
            Read::Newer => {
                let why = "a journal step was stored by a newer spruce: upgrade spruce";
                return Err(Error::new(INTEGRITY, "newer_format", why).into());
            }
            Read::Damaged => {
                let time = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                let time = time.map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
                lose(repo, store, &e.name, "unknown", "unknown", time.as_deref(), DAMAGED);
                std::fs::remove_file(&path).map_err(Error::from)?;
                out.dropped += 1;
                continue;
            }
        };
        let finish = |out: &mut Drained| -> std::result::Result<(), Stopped> {
            std::fs::remove_file(&path).map_err(Error::from)?;
            spool.unpin(repo, store, &e.name);
            out.dropped += 1;
            Ok(())
        };
        // the step that was asked for waits no more, also when its file cannot be deleted: it is refused each time
        let refuse = |error: Error, out: &mut Drained| {
            let _ = finish(out);
            Err(Stopped { error, refused: true })
        };
        if store.pruned_after(repo, session, &path) {
            finish(out)?;
            continue;
        }
        let known = if start.seq() > step.after { find(repo, store, session, &step.id)? } else { None };
        let done = match known {
            Some(ev) => Ok(ev),
            None => repo.holding(|| {
                let step = if checked { step.clone() } else { recheck(repo, store, step.clone())? };
                let ev = publish(repo, store, &step, tip.take())?;
                fault("published")?;
                Ok(ev)
            }),
        };
        match done {
            Ok(ev) => {
                out.published += 1;
                // (a file that stays is found to be published by the next one who looks)
                if std::fs::remove_file(&path).is_ok() && !checked {
                    spool.unpin(repo, store, &e.name);
                }
                if mine {
                    out.mine = Some(ev);
                }
            }
            // the session was pruned: what comes late for it does not bring it back
            Err(error) if error.slug == "unknown_session" => {
                if mine {
                    return refuse(error, out);
                }
                finish(out)?;
            }
            Err(error) if crate::safe::is_refusal(&error) || error.slug == LOST => {
                let why = if error.slug == LOST { NO_SNAPSHOT } else { REFUSED };
                // (who asks for a step of this moment hears of it; it was never taken)
                if !(mine && checked) {
                    lose(repo, store, &step.id, session, &step.kind, Some(&step.time), why);
                }
                if mine {
                    return refuse(error, out);
                }
                // it goes even when the loss could not be noted
                finish(out)?;
            }
            // the configuration does not allow it: the caller's step was never taken
            Err(error) if mine && checked && matches!(error.code(), USAGE | INTEGRITY) => {
                return refuse(error, out);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// The slug of the error for a step whose snapshot is not in the store any more.
const LOST: &str = "step_lost";

/// A stored step by the rules of now: masked again when they changed, and all of it looked at again in safe mode, its
/// snapshot too.
fn recheck(repo: &Repo, store: &Store, mut step: Stored) -> Result<Stored> {
    // as it was stored: what a mask or a cut would hide is refused, as for a new step (`journal::check_step`)
    step.check(repo)?;
    if step.rules != rules(repo) {
        let mut r = Rec::new(&step.kind, &step.summary, std::mem::take(&mut step.data));
        r.attach = std::mem::take(&mut step.attach);
        let r = journal::masked(repo, r)?;
        (step.summary, step.data, step.attach) = (r.summary, r.data, r.attach);
        step.id = known_as(repo, &step.id);
        step.check(repo)?;
    }
    if let Some(shot) = &step.shot {
        let there = |git: &crate::git::Git| {
            git.ok(&["cat-file", "-e", &format!("{}^{{tree}}", shot.commit.as_deref().unwrap_or(&shot.tree))])
        };
        let lost = || Error::new(INTEGRITY, LOST, NO_SNAPSHOT);
        match store {
            Store::Local(l) => {
                let whole = l.odb.has("tree", &shot.tree) && shot.commit.iter().all(|c| l.odb.has("commit", c));
                if !whole {
                    return Err(lost());
                }
                // (also without a commit of its own: the step before may have been published by looser rules)
                if let Some(mut batch) = repo.batch() {
                    crate::safe::audit::local_tree(l, &repo.git, &shot.tree, &mut batch)?;
                    batch.done("snapshot")?;
                }
            }
            _ => {
                let git = store.refs_repo(repo).map(|r| &r.git).ok_or_else(lost)?;
                if !there(git) {
                    return Err(lost());
                }
                repo.check_tree_in(git, &shot.tree, "snapshot")?;
            }
        }
    }
    Ok(step)
}

/// Every store that is there, and the active one.
fn stores(repo: &Repo) -> Vec<(Store, bool)> {
    let active = store::active(repo).ok();
    let mut all = store::all(repo);
    if let Some(a) = &active
        && !all.iter().any(|s| s.id() == a.id())
    {
        all.push(a.clone());
    }
    let is_active = |s: &Store| active.as_ref().is_some_and(|a| a.id() == s.id());
    all.into_iter().map(|s| (is_active(&s), s)).map(|(a, s)| (s, a)).collect()
}

/// Some step waits in the repository `dir` is in: asked of a few folders only, before a repository is opened for it.
pub fn anything_waits(dir: &Path) -> bool {
    let from_env = std::env::var_os("GIT_DIR").map(|d| dir.join(d));
    let git_dir = from_env.or_else(|| dir.ancestors().find_map(journal::worktree_git_dir));
    let Some(git_dir) = git_dir else { return false };
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(t) => git_dir.join(t.trim_end()),
        Err(_) => git_dir,
    };
    let base = common.join("spruce");
    let remotes = std::fs::read_dir(base.join("journal-remotes")).into_iter().flatten().flatten();
    let mut spools = vec![base.join(PROJECT_SPOOL), base.join("journal-local").join(SPOOL)];
    spools.extend(remotes.map(|e| e.path().join(SPOOL)));
    spools.iter().any(|d| std::fs::read_dir(d.join("pending")).is_ok_and(|mut all| all.next().is_some()))
}

/// The steps of a session that wait to be published, as the events they will be (without a number and a snapshot):
/// for programs that look for what a session has already.
pub fn waiting(repo: &Repo, session: &str) -> Vec<Event> {
    let Ok((store, bare)) = store::locate(repo, session) else { return vec![] };
    let all = Spool::of(repo, &store).steps(Some(&bare));
    all.into_iter().map(|(_, s)| Event { seq: 0, ..s.event(None, None, false) }).collect()
}

/// Publish what waits, in every source, each step into the one it was accepted for. What still cannot be published
/// goes on waiting: no error.
pub(crate) fn replay(repo: &Repo) -> Replay {
    let mut out = Replay::default();
    for (store, _) in stores(repo) {
        let spool = Spool::of(repo, &store);
        let mut sessions: Vec<String> = vec![];
        for e in spool.entries(None).unwrap_or_default() {
            if sessions.last() != Some(&e.session) {
                sessions.push(e.session);
            }
        }
        if sessions.is_empty() {
            continue;
        }
        if let Ok(Some(_alone)) = spool.publishing(REPLAY_PATIENCE) {
            for hash in sessions {
                let Some(session) = spool.session_of(&hash) else { continue };
                let mut done = Drained::default();
                if drain(repo, &store, &spool, &session, None, None, &mut done).is_err() {
                    spool.pin(repo, &store, &session);
                }
                out.published += done.published;
                out.dropped += done.dropped;
            }
        }
        out.pending += spool.entries(None).map_or(0, |v| v.len());
    }
    out
}

/// The steps that are not in the journals, by source.
pub(crate) fn counts(repo: &Repo) -> Vec<Counts> {
    stores(repo).iter().map(|(s, active)| Spool::of(repo, s).counts(repo, *active)).collect()
}

/// `spruce doctor`: the steps that are not in the journals.
pub fn doctor(repo: &Repo, out: &mut crate::output::Out) {
    let all = counts(repo);
    out.human.push_str(report(&all, false).trim_end().lines().map(|l| format!("\n{l}")).collect::<String>().as_str());
    if let Value::Object(m) = &mut out.data {
        m.insert("unrecorded".into(), json!(all));
    }
}

/// [`counts`] for people: nothing when there is nothing to tell. `details`: with what is known of the losses.
pub(crate) fn report(all: &[Counts], details: bool) -> String {
    let mut text = String::new();
    for c in all.iter().filter(|c| c.pending > 0 || c.skipped > 0 || (details && !c.losses.is_empty())) {
        text.push_str(&format!("not in the journal ({}): {} pending, {} skipped", c.source, c.pending, c.skipped));
        if let (Some(a), Some(b)) = (&c.skipped_from, &c.skipped_to) {
            text.push_str(&if a == b { format!(" ({a})") } else { format!(" ({a} to {b})") });
        }
        text.push('\n');
        for l in c.losses.iter().filter(|_| details) {
            let again = if l.recovered { "; recorded later" } else { "" };
            text.push_str(&format!("  skipped  {}  {}  {}  {}{again}\n", l.time, l.session, l.kind, l.reason));
        }
    }
    text
}

// ---- the folder ----

/// The queue of one journal source.
pub(crate) struct Spool {
    dir: PathBuf,
    /// The key of the journal repository (`remote`).
    key: Option<String>,
}

/// The name of a stored step: `<session>-<order>-<id>`, the outer two as hashes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Entry {
    session: String,
    order: u64,
    pub name: String,
}

impl Entry {
    fn parse(name: String) -> Option<Entry> {
        let mut parts = name.split('-');
        let (session, order) = (parts.next()?.to_string(), parts.next()?.parse().ok()?);
        (session.len() == 16 && parts.next()?.len() == 16 && parts.next().is_none()).then_some(Entry {
            session,
            order,
            name,
        })
    }

    fn is(&self, id: &str) -> bool {
        self.name.ends_with(&hash16(id))
    }
}

enum Read {
    Step(Box<Stored>),
    Gone,
    Newer,
    Damaged,
}

enum Accepted {
    Waits(String),
    Published(Box<Event>),
}

/// The folder of the queue inside a journal store's own.
pub(crate) const SPOOL: &str = "spool";
/// The folder of the project's queue.
pub(crate) const PROJECT_SPOOL: &str = "journal-spool";

impl Spool {
    pub fn of(repo: &Repo, store: &Store) -> Spool {
        let dir = match store {
            Store::Project => repo.common_dir.join("spruce").join(PROJECT_SPOOL),
            Store::Local(l) => l.dir.join(SPOOL),
            Store::Remote(r) => r.dir.join(SPOOL),
        };
        Spool { dir, key: store.key().map(String::from) }
    }

    /// The queue beside the refs of `j` (the project, or the git database of a journal store).
    pub fn beside_refs(j: &Repo) -> Spool {
        let dir = match j.git.target() {
            crate::safe::hold::Target::Journal { .. } => j.common_dir.join(SPOOL),
            _ => j.common_dir.join("spruce").join(PROJECT_SPOOL),
        };
        Spool { dir, key: None }
    }

    pub fn pending(&self) -> PathBuf {
        self.dir.join("pending")
    }

    /// The folders, and the reserve. It is made with the first step, long before it is needed; without it steps are
    /// accepted all the same.
    fn prepare(&self) -> Result<()> {
        if self.dir.join(RESERVE).is_file() && self.pending().is_dir() {
            return Ok(());
        }
        if self.key.is_some() || self.dir.ends_with(SPOOL) {
            private_dir(self.dir.parent().unwrap_or(&self.dir))?;
        }
        private_dir(&self.dir)?;
        private_dir(&self.pending())?;
        private_dir(&self.dir.join("tmp"))?;
        if let Some(key) = &self.key
            && !self.dir.join("destination").is_file()
        {
            crate::git::write_new(&self.dir.join("destination"), format!("{key}\n").as_bytes())?;
        }
        let _ = Reserve::create(&self.dir);
        Ok(())
    }

    /// The steps that wait (of one session), in their order.
    pub fn entries(&self, session: Option<&str>) -> Result<Vec<Entry>> {
        let all = match std::fs::read_dir(self.pending()) {
            Ok(rd) => rd.collect::<std::io::Result<Vec<_>>>()?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let want = session.map(hash16);
        let mut found: Vec<Entry> =
            all.into_iter().filter_map(|e| Entry::parse(e.file_name().into_string().ok()?)).collect();
        found.retain(|e| want.as_ref().is_none_or(|w| *w == e.session));
        found.sort();
        Ok(found)
    }

    pub fn has(&self, session: &str) -> bool {
        self.entries(Some(session)).is_ok_and(|v| !v.is_empty())
    }

    /// The session whose steps are named with `hash`; one that cannot be read has a name nobody uses.
    fn session_of(&self, hash: &str) -> Option<String> {
        let mut all = self.entries(None).ok()?;
        all.retain(|e| e.session == hash);
        let read = |e: &Entry| match self.read(&self.pending().join(&e.name)) {
            Ok(Read::Step(s)) if hash16(&s.session) == hash => Some(s.session),
            _ => None,
        };
        let found = all.iter().find_map(read);
        if found.is_none() {
            self.clear_damaged(&all);
        }
        found
    }

    /// Steps nobody can read, of a session nobody can tell: noted and deleted.
    fn clear_damaged(&self, all: &[Entry]) {
        for e in all {
            let path = self.pending().join(&e.name);
            if matches!(self.read(&path), Ok(Read::Damaged)) {
                let loss = Loss {
                    id: e.name.clone(),
                    session: "unknown".into(),
                    time: now(),
                    kind: "unknown".into(),
                    reason: DAMAGED.into(),
                    recovered: false,
                };
                if Reserve::add(&self.dir, &loss).is_ok() {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    fn read(&self, path: &Path) -> Result<Read> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Read::Gone),
            Err(e) => return Err(e.into()),
        };
        Ok(match Stored::decode(&bytes) {
            Ok(Some(s)) => Read::Step(Box::new(s)),
            Ok(None) => Read::Newer,
            Err(()) => Read::Damaged,
        })
    }

    /// How many steps wait, by the hash of their session ([`hash16`]): also those that cannot be read. An error: what
    /// waits cannot be told.
    pub fn waiting(&self) -> Result<HashMap<String, usize>> {
        let mut all = HashMap::new();
        for e in self.entries(None)? {
            *all.entry(e.session).or_default() += 1;
        }
        Ok(all)
    }

    /// The stored steps that can be read, for a prune and a check.
    pub fn steps(&self, session: Option<&str>) -> Vec<(Entry, Stored)> {
        let all = self.entries(session).unwrap_or_default().into_iter();
        all.filter_map(|e| match self.read(&self.pending().join(&e.name)) {
            Ok(Read::Step(s)) => Some((e, *s)),
            _ => None,
        })
        .collect()
    }

    /// Store a step after those of its session, unless its id (`given` by the caller) is there already.
    fn accept(&self, repo: &Repo, store: &Store, step: &Stored, given: bool) -> Result<Accepted> {
        self.prepare()?;
        let Some(_turn) = lock(&self.dir.join("accept.lock"), PATIENCE)? else {
            return Err(Error::new(crate::error::LOCKED, "busy", "others are writing to the journal"));
        };
        let all = self.entries(Some(&step.session))?;
        if given {
            if let Some(e) = all.iter().find(|e| e.is(&step.id)) {
                return Ok(Accepted::Waits(e.name.clone()));
            }
            if let Some(ev) = find(repo, store, &step.session, &step.id)? {
                return Ok(Accepted::Published(Box::new(ev)));
            }
        }
        let order = all.last().map_or(1, |e| e.order + 1);
        let name = format!("{}-{order:010}-{}", hash16(&step.session), hash16(&step.id));
        fault("queue")?;
        let tmp = store::TmpDir::new(&self.dir.join("tmp"), "step")?;
        let file = tmp.0.join("step");
        crate::git::write_new(&file, &step.encode()?)?;
        fault("stored")?;
        std::fs::rename(&file, self.pending().join(&name))?;
        Ok(Accepted::Waits(name))
    }

    /// The stored step is on the disk, not only in the system's memory.
    fn sync(&self, name: &str) -> Result<()> {
        fault("sync")?;
        File::open(self.pending().join(name))?.sync_all()?;
        #[cfg(unix)]
        for d in [self.pending(), self.dir.clone()] {
            File::open(d)?.sync_all()?;
        }
        Ok(())
    }

    /// Only the one who has this publishes, or takes away, what waits in this source. `None`: others took too long.
    pub fn publishing(&self, patience: Duration) -> Result<Option<File>> {
        lock(&self.dir.join("publish.lock"), patience)
    }

    /// Keep the snapshots of what waits in `session` from git's cleaning up (ordinary files: a prune asks
    /// [`Spool::snapshots`]). As well as it goes: git deletes what no ref names after two weeks.
    fn pin(&self, repo: &Repo, store: &Store, session: &str) {
        let Some(j) = store.refs_repo(repo) else { return };
        for (e, s) in self.steps(Some(session)) {
            let _ = pin(j, &e, &s);
        }
    }

    /// [`Spool::pin`] for all that waits, before everything no ref names is deleted.
    pub fn pin_all(&self, j: &Repo) -> Result<()> {
        self.every_step()?.iter().try_for_each(|(e, s)| pin(j, e, s))
    }

    /// All that waits. An error when a step cannot be read: what it needs is not known then, and has to stay. (A
    /// damaged one needs nothing: it is never published.)
    fn every_step(&self) -> Result<Vec<(Entry, Stored)>> {
        let mut all = vec![];
        for e in self.entries(None)? {
            match self.read(&self.pending().join(&e.name))? {
                Read::Step(s) => all.push((e, *s)),
                Read::Gone | Read::Damaged => {}
                Read::Newer => {
                    let why = "a journal step was stored by a newer spruce: upgrade spruce";
                    return Err(Error::new(INTEGRITY, "newer_format", why));
                }
            }
        }
        Ok(all)
    }

    fn unpin(&self, repo: &Repo, store: &Store, name: &str) {
        let Some(j) = store.refs_repo(repo) else { return };
        let _ = j.git.vetted().run(&["update-ref", "-d", &format!("{PINS}{name}")]);
    }

    /// The snapshot commits of what waits. (A step without one of its own has that of the step before.)
    pub fn snapshots(&self) -> Result<Vec<String>> {
        Ok(self.every_step()?.into_iter().filter_map(|(_, s)| s.shot?.commit).collect())
    }

    /// For a prune: nobody publishes a step of this source while the value lives. `None`: others took too long. It also
    /// clears away what a process that was stopped while it stored a step left (never a stored step).
    pub fn quiet(&self, patience: Duration) -> Result<Option<File>> {
        private_dir(&self.dir)?;
        self.publishing(patience)
    }

    /// For a prune, after [`Spool::quiet`]: nobody accepts a step either. To be held for a moment only: whoever has a
    /// step waits for it.
    pub fn closed(&self, patience: Duration) -> Result<Option<File>> {
        let turn = lock(&self.dir.join("accept.lock"), patience)?;
        if turn.is_some() {
            let tmp = std::fs::read_dir(self.dir.join("tmp")).into_iter().flatten().flatten();
            let left = tmp.filter(|e| e.file_name().to_string_lossy().starts_with("step-")).map(|e| e.path());
            store::erase(left.collect());
        }
        Ok(turn)
    }

    fn recovered(&self, id: &str) {
        let _ = Reserve::recovered(&self.dir, id);
    }

    fn counts(&self, repo: &Repo, active: bool) -> Counts {
        let (losses, more) = Reserve::read(&self.dir);
        let safe = |s: &str| clean(repo, s, 200);
        let losses: Vec<Loss> = losses
            .into_iter()
            .map(|l| Loss {
                id: safe(&l.id),
                session: safe(&l.session),
                time: safe(&l.time),
                kind: safe(&l.kind),
                reason: safe(&l.reason),
                recovered: l.recovered,
            })
            .collect();
        let single = losses.iter().filter(|l| !l.recovered);
        let mut times: Vec<String> = single.clone().map(|l| l.time.clone()).collect();
        times.extend([more.first, more.last].into_iter().filter(|t| !t.is_empty()));
        times.sort_by_key(|t| ts_ms(t));
        let source = match (&self.key, self.dir.ends_with(PROJECT_SPOOL)) {
            (Some(key), _) => store::source_id(key),
            (None, true) => store::NORMAL.into(),
            (None, false) => store::LOCAL.into(),
        };
        Counts {
            source,
            active,
            pending: self.entries(None).map_or(0, |v| v.len()),
            skipped: single.count() as u64 + more.count,
            skipped_from: times.first().cloned(),
            skipped_to: times.last().cloned(),
            losses,
        }
    }
}

fn pin(j: &Repo, e: &Entry, s: &Stored) -> Result<()> {
    let Some(shot) = &s.shot else { return Ok(()) };
    let refname = format!("{PINS}{}", e.name);
    let id = shot.commit.as_ref().unwrap_or(&shot.tree);
    if j.git.rev(&refname).as_deref() == Some(id) {
        return Ok(());
    }
    // (what it names was checked when the snapshot was taken)
    j.git.vetted().run(&["update-ref", &refname, id]).map(|_| ())
}

/// The kernel's lock on the file `path`, given back when it is closed, so also when the process is killed. `None`: it
/// was not to be had in time. Where files cannot be locked at all it is as if it was had: writing compares.
pub(crate) fn lock(path: &Path, patience: Duration) -> Result<Option<File>> {
    let mut o = File::options();
    o.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(path)?;
    let (start, mut pause) = (Instant::now(), Duration::from_micros(200));
    while let Ok(false) = crate::safe::hold::lock_now(&f) {
        if start.elapsed() > patience {
            return Ok(None);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(10));
    }
    Ok(Some(f))
}

// ---- losses ----

/// Note a step that was not kept, and warn. `false`: the note could not be written either.
fn lose(repo: &Repo, store: &Store, id: &str, session: &str, kind: &str, time: Option<&str>, why: &str) -> bool {
    let spool = Spool::of(repo, store);
    // (a caller's time may be anything)
    let time = time.filter(|t| chrono::DateTime::parse_from_rfc3339(t).is_ok()).map_or_else(now, String::from);
    let loss = Loss {
        id: known_as(repo, id),
        session: clean(repo, session, 120),
        time,
        kind: clean(repo, kind, 120),
        reason: why.to_string(),
        recovered: false,
    };
    let noted = spool.prepare().and_then(|()| Reserve::add(&spool.dir, &loss)).is_ok();
    let source = store.id();
    repo.journal_warning(match noted {
        true => format!("a journal step was skipped ({why}; source {source}): `spruce journal` lists it"),
        false => format!("a journal step was skipped ({why}; source {source}), and there was no room to note it"),
    });
    noted
}

/// The file with the notes on lost steps: its size never changes. Slots of [`SLOT`] bytes, each a line of JSON filled up
/// with spaces: two copies of the count of what has no slot (the one with the higher `n` holds), then single losses.
struct Reserve(File);

const RESERVE: &str = "reserve";
const SLOT: usize = 1024;
const SLOTS: usize = 64;

/// The losses there was no slot for.
#[derive(Serialize, Deserialize, Default, Clone)]
struct More {
    /// Goes up with every change.
    n: u64,
    count: u64,
    first: String,
    last: String,
}

impl Reserve {
    fn create(dir: &Path) -> Result<()> {
        let path = dir.join(RESERVE);
        if path.is_file() {
            return Ok(());
        }
        fault("reserve-create")?;
        let tmp = store::TmpDir::new(&dir.join("tmp"), RESERVE)?;
        let file = tmp.0.join(RESERVE);
        let mut empty = vec![b' '; SLOT];
        empty[SLOT - 1] = b'\n';
        crate::git::write_new(&file, &empty.repeat(SLOTS + 2))?;
        File::open(&file)?.sync_all()?;
        // the first one stays: it may have notes already
        match std::fs::hard_link(&file, &path) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn open(dir: &Path) -> Result<Reserve> {
        let f = File::options().read(true).write(true).open(dir.join(RESERVE))?;
        let start = Instant::now();
        while let Ok(false) = crate::safe::hold::lock_now(&f) {
            if start.elapsed() > PATIENCE {
                return Err(Error::new(crate::error::LOCKED, "busy", "others are writing to the journal"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(Reserve(f))
    }

    fn slots(&mut self) -> Result<Vec<Vec<u8>>> {
        let mut all = vec![];
        self.0.seek(SeekFrom::Start(0))?;
        self.0.read_to_end(&mut all)?;
        Ok(all.chunks(SLOT).map(|c| c.trim_ascii().to_vec()).collect())
    }

    fn write(&mut self, slot: usize, text: String) -> Result<()> {
        if text.len() >= SLOT {
            return Err(Error::new(GENERAL, "io", "the note is too long"));
        }
        let line = format!("{text:<w$}\n", w = SLOT - 1 - (text.len() - text.chars().count()));
        self.0.seek(SeekFrom::Start((slot * SLOT) as u64))?;
        self.0.write_all(line.as_bytes())?;
        Ok(self.0.sync_data()?)
    }

    /// What the slots say: the single losses with their slots, and the count of the others.
    fn parse(slots: &[Vec<u8>]) -> (Vec<(usize, Loss)>, More) {
        let more = slots.iter().take(2).filter_map(|s| serde_json::from_slice::<More>(s).ok()).max_by_key(|m| m.n);
        let single = slots.iter().enumerate().skip(2).filter(|(_, s)| !s.is_empty()).map(|(i, s)| {
            // a note that was cut off is still a loss
            let unknown = || Loss {
                id: "unknown".into(),
                session: "unknown".into(),
                time: String::new(),
                kind: "unknown".into(),
                reason: "the note is damaged".into(),
                recovered: false,
            };
            (i, serde_json::from_slice(s).unwrap_or_else(|_| unknown()))
        });
        (single.collect(), more.unwrap_or_default())
    }

    fn add(dir: &Path, loss: &Loss) -> Result<()> {
        fault("reserve")?;
        Reserve::create(dir)?;
        let mut r = Reserve::open(dir)?;
        let slots = r.slots()?;
        let (single, more) = Reserve::parse(&slots);
        if single.iter().any(|(_, l)| l.id == loss.id && !l.recovered) {
            return Ok(()); // the caller tried it again
        }
        if let Some(free) = (2..slots.len()).find(|&i| slots[i].is_empty()) {
            return r.write(free, serde_json::to_string(loss)?);
        }
        let mut times = [more.first, more.last, loss.time.clone(), loss.time.clone()];
        times.sort_by_key(|t| if t.is_empty() { ts_ms(&loss.time) } else { ts_ms(t) });
        let known = |t: &String| if t.is_empty() { loss.time.clone() } else { t.clone() };
        let next = More { n: more.n + 1, count: more.count + 1, first: known(&times[0]), last: known(&times[3]) };
        // over the older copy: a write that is cut off leaves the other
        r.write((next.n % 2) as usize, serde_json::to_string(&next)?)
    }

    /// The step `id` is in the journal after all.
    fn recovered(dir: &Path, id: &str) -> Result<()> {
        if !dir.join(RESERVE).is_file() {
            return Ok(());
        }
        let mut r = Reserve::open(dir)?;
        let (single, _) = Reserve::parse(&r.slots()?);
        let hash = digest(id.as_bytes());
        for (i, l) in single.into_iter().filter(|(_, l)| (l.id == id || l.id == hash) && !l.recovered) {
            r.write(i, serde_json::to_string(&Loss { recovered: true, ..l })?)?;
        }
        Ok(())
    }

    fn read(dir: &Path) -> (Vec<Loss>, More) {
        let all = std::fs::read(dir.join(RESERVE)).unwrap_or_default();
        let slots: Vec<Vec<u8>> = all.chunks(SLOT).map(|c| c.trim_ascii().to_vec()).collect();
        let (single, more) = Reserve::parse(&slots);
        (single.into_iter().map(|(_, l)| l).collect(), more)
    }
}

// ---- for `spruce safe check` ----

/// Look at what the queue in the folder `dir` holds, as at the records of a journal. Returns the snapshots it names.
pub(crate) fn audit(dir: &Path, batch: &mut crate::safe::Batch<'_>) -> Vec<Shot> {
    let spool = Spool { dir: dir.to_path_buf(), key: None };
    let mut shots = vec![];
    let entries = match spool.entries(None) {
        Ok(all) => all,
        Err(_) => {
            batch.failed(b"journal-spool", "the folder cannot be read");
            vec![]
        }
    };
    let mut look = |at: &str, path: &Path, whole: bool, batch: &mut crate::safe::Batch<'_>| {
        batch.at(Some(at));
        match spool.read(path) {
            Ok(Read::Step(s)) => {
                match serde_json::to_vec(&*s) {
                    Ok(b) => batch.record("event.json", &b),
                    Err(_) => batch.failed(b"event.json", "the step cannot be read"),
                }
                for (name, bytes) in &s.attach {
                    batch.record_name(name.as_bytes());
                    batch.record(name, bytes);
                }
                // (one that was never accepted is not published: its snapshot may be gone)
                shots.extend(s.shot.filter(|_| whole));
            }
            Ok(Read::Gone) => {}
            // cut off where its process was stopped: what there is of it
            Ok(Read::Damaged) if !whole => match std::fs::read(path) {
                Ok(b) => batch.record("event.json", &b),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => batch.failed(b"event.json", "the step cannot be read"),
            },
            _ => batch.failed(b"event.json", "the step cannot be read"),
        }
    };
    for e in entries {
        look(&format!("pending/{}", e.name), &spool.pending().join(&e.name), true, batch);
    }
    // steps whose process was stopped while it stored them
    match std::fs::read_dir(dir.join("tmp")).and_then(|d| d.collect::<std::io::Result<Vec<_>>>()) {
        Ok(all) => {
            let mut names: Vec<_> = all.into_iter().map(|e| e.file_name()).collect();
            names.sort();
            for n in names.iter().filter(|n| n.to_string_lossy().starts_with("step-")) {
                look("tmp", &dir.join("tmp").join(n).join("step"), false, batch);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => batch.failed(b"journal-spool", "the folder cannot be read"),
    }
    batch.at(Some(RESERVE));
    match std::fs::read(dir.join(RESERVE)) {
        Ok(bytes) => {
            batch.text("reserve", &String::from_utf8_lossy(&bytes));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => batch.failed(b"reserve", "the notes on lost steps cannot be read"),
    }
    batch.at(None);
    shots
}

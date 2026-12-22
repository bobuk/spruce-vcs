//! Journal sessions as one stream, to bring them from one computer to another when no git remote does it
//! (`spruce journal export`, `import` and `have`). Every source can be sent: `normal`, `local`, `remote`.
//!
//! - [`have`] writes what the receiver has: the last step of each session and the ids of the contents. [`Have::read`]
//!   reads it on the other side. Without it everything is sent.
//! - [`export`] writes the sessions, what the receiver lacks only.
//! - [`import`] stores them. A session goes to the source it comes from, or to the one the caller names. Nothing is
//!   pushed.
//!
//! Neither side holds a journal in memory: at most one content, the folders of one step's snapshot, and ids.
//!
//! **The stream** is a line `{"spruce_journal_stream":1,"ids":"sha1"}` and then records. A record is one line of JSON
//! with the field `is`, followed by the bytes it announces and a line feed:
//!
//! - `session`: the steps up to the next `session` are of it. `after` is the last step that is not sent (0: none is
//!   left out) and `digest` the digest of the session up to there.
//! - `blob`, `tree`, `snapshot`: a content, a folder, a snapshot commit, each by its git id (`size` bytes follow). They
//!   come before the first step that needs them, once in a stream.
//! - `file`: an attachment of the next step.
//! - `step`: `event.json` (`size` bytes), then the journal commit when the source has one (`commit` bytes).
//! - `end`: a stream without it was cut.
//!
//! **Import** takes nothing on trust. Every id is computed again, names are names and not paths, sizes and depths have
//! limits, a snapshot is only stored with everything it holds, and the step comes last: what a cut or broken stream
//! leaves are whole steps and, at most, contents no step names, which a prune removes. In safe mode what a step brings
//! is looked at, as when it is recorded, before any of it is stored. What is here is looked for in this clone only: a
//! partial clone does not ask its server.
//!
//! **What the sender cannot read** does not hold up the rest: a snapshot is left out of its step
//! ([`Sent::without_snapshot`]), a session ends before the step ([`Sent::unreadable`]), the other sessions go on.
//!
//! **The same session on both sides** is told by a digest over its events that does not depend on how a store names
//! its snapshots. A session whose steps differ is left as it is and reported ([`State::Diverged`]).
//!
//! In the git stores a step gets the very commit it has on the other side, so journals that are also pushed or fetched
//! stay one history. Snapshots of `normal` have a commit of the project as their parent; in `local` and `remote`,
//! which hold no history of the project, they are stored as these write them, with the commit's id in the message.

use crate::error::{Error, INTEGRITY, Result, USAGE};
use crate::git::{Cat, Files, Odb};
use crate::journal::{self, Event, PREFIX};
use crate::journal_store::{self as store, BASE, GITLINK, Store, TmpDir, Writing, parse_tree};
use crate::journal_sync::META_PREFIX;
use crate::repo::Repo;
use crate::safe::history::Placed;
use crate::util::check_format;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};

/// The version of the stream and of the list of [`have`] this build writes. Newer ones are refused.
pub const VERSION: u32 = 1;

/// The longest line of JSON.
const LINE: u64 = 1024 * 1024;
/// The largest `event.json`, folder of a snapshot, and commit.
const EVENT: u64 = 64 * 1024 * 1024;
const TREE: u64 = 64 * 1024 * 1024;
const COMMIT: u64 = 1024 * 1024;
/// The new folders of one snapshot together.
const TREES: u64 = 512 * 1024 * 1024;
/// How deep a snapshot's folders go, and how many paths it has.
const DEPTH: u32 = 1024;
const PATHS: u64 = 10_000_000;
/// Attachments of one step.
const FILES: usize = 1000;

/// What a receiver takes.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Limits {
    /// Bytes of one content or attachment. [`export`] leaves out a snapshot that holds a larger one than the default.
    pub content: u64,
    /// Bytes of the whole stream. What was stored before the limit stays, so the next transfer goes on from there.
    pub total: u64,
    /// New contents (`blob` records) of one step. [`export`] leaves out a snapshot that brings more than the default.
    pub blobs: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { content: 1024 * 1024 * 1024, total: 256 * 1024 * 1024 * 1024, blobs: 1_000_000 }
    }
}

/// Which sessions: those named, and those whose id begins with `prefix` (none is no error).
///
/// ```
/// let mut what = spruce_vcs_core::journal_stream::Select::default();
/// what.prefix = Some("ticket-12-".into());
/// ```
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Select {
    /// `[<source>:]<session>`, a whole id or a beginning that only one has.
    pub sessions: Vec<String>,
    /// `[<source>:]<text>`.
    pub prefix: Option<String>,
    /// Only sessions of this source.
    pub source: Option<String>,
}

/// What became of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum State {
    /// Steps were added.
    Imported,
    /// Everything that came was here.
    UpToDate,
    /// The session here has other steps than the one sent: they stay as they are, and nothing more is added. Steps
    /// may have been added before that was seen ([`Received::added`]): someone else wrote to the session meanwhile.
    Diverged,
    /// The stream goes on from a step that is not here (the list of [`have`] was of another clone or is old): export
    /// again with a new one.
    Gap,
    /// A snapshot was taken on a commit of the project that is not here: the steps before it are stored. Fetch the
    /// project and import again, or name another source.
    MissingBase,
}

/// One session of an [`import`].
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct Received {
    pub session: String,
    /// The source it comes from.
    pub from: String,
    /// The source it is in here.
    pub source: String,
    pub state: State,
    /// Steps added now.
    pub added: u64,
    /// Its last step here (0: there is none).
    pub step: u64,
    /// Snapshots the sender did not have whole: their steps are here without them.
    pub without_snapshot: u64,
}

/// What an [`import`] did.
#[derive(Clone, Debug, Default, Serialize)]
#[non_exhaustive]
pub struct Imported {
    pub sessions: Vec<Received>,
    /// Bytes read.
    pub bytes: u64,
}

/// One session of an [`export`].
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct Sent {
    pub session: String,
    pub source: String,
    /// The receiver has the steps up to this one.
    pub after: u64,
    /// The last step here (0: not known, see `unreadable`).
    pub step: u64,
    /// Steps sent.
    pub sent: u64,
    /// The receiver's session is not a beginning of this one (it diverged, or is further along): no step was sent.
    pub differs: bool,
    /// Steps sent without their snapshot: it cannot be read whole here, or holds what a receiver would not take.
    pub without_snapshot: u64,
    /// Why not all of its steps were sent: one cannot be read, or is what a receiver would not take. The steps before
    /// it are sent. `None`: nothing was in the way.
    pub unreadable: Option<String>,
}

/// What an [`export`] wrote.
#[derive(Clone, Debug, Default, Serialize)]
#[non_exhaustive]
pub struct Exported {
    pub sessions: Vec<Sent>,
    /// Contents and folders sent.
    pub contents: u64,
    /// Bytes written.
    pub bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Head {
    spruce_journal_stream: u32,
    ids: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case", deny_unknown_fields)]
enum Record {
    Session {
        session: String,
        source: String,
        /// The journal repository of a `remote` source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        destination: Option<String>,
        /// A stripped copy (`journal.push = "metadata"`).
        #[serde(default)]
        metadata: bool,
        after: u64,
        digest: String,
    },
    Blob {
        id: String,
        size: u64,
    },
    Tree {
        id: String,
        size: u64,
    },
    Snapshot {
        id: String,
        size: u64,
    },
    File {
        name: String,
        id: String,
        size: u64,
    },
    Step {
        id: String,
        size: u64,
        #[serde(default)]
        commit: u64,
        /// The names and ids of its attachments, digested (see [`digest_files`]; empty: it has none).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        files: String,
        /// Its snapshot is in the stream.
        #[serde(default)]
        snapshot: bool,
    },
    End {},
}

fn ids_of(repo: &Repo) -> &'static str {
    if repo.sha256 { "sha256" } else { "sha1" }
}

fn is_id(repo: &Repo, s: &str) -> bool {
    s.len() == if repo.sha256 { 64 } else { 40 } && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The digest of a session with the step `e` after what `before` is the digest of. The snapshot's id is left out: it
/// is another one in another store.
fn digest(before: &str, e: &Event) -> Result<String> {
    use sha2::Digest;
    let mut e = e.clone();
    let snapshot = e.snapshot.take().is_some();
    let mut h = sha2::Sha256::new();
    h.update(format!("{before}\n{snapshot}\n"));
    h.update(serde_json::to_vec(&e)?);
    Ok(crate::safe::hex(&h.finalize()))
}

/// The digest of the attachments (name, id) of a step in the order they are sent: their contents have ids, their names
/// have not.
fn digest_files<'f>(files: impl Iterator<Item = (&'f str, &'f str)>) -> String {
    use sha2::Digest;
    let text: String = files.map(|(name, id)| format!("{id} {name}\n")).collect();
    if text.is_empty() { text } else { crate::safe::hex(&sha2::Sha256::digest(text.as_bytes())) }
}

/// A session id that is only a name.
fn session_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && journal::sanitize_session(s) == s
}

/// An attachment's name that is only a name, on every file system, and not the event's.
fn file_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !matches!(s, "." | "..")
        && !s.eq_ignore_ascii_case("event.json")
        && !s.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

/// A name in a folder of a snapshot, as git would take it into an index.
fn entry_name_ok(name: &[u8]) -> bool {
    !name.is_empty() && !matches!(name, b"." | b"..") && !name.contains(&b'/') && !name.eq_ignore_ascii_case(b".git")
}

/// A snapshot's commit.
struct Snapshot {
    tree: String,
    parent: Option<String>,
    author: String,
    committer: String,
}

/// `None`: not one spruce makes (or not whole).
fn parse_snapshot(repo: &Repo, raw: &[u8]) -> Option<Snapshot> {
    let mut lines = std::str::from_utf8(raw).ok()?.split_once("\n\n")?.0.lines().peekable();
    let id = |s: &str| is_id(repo, s).then(|| s.to_string());
    let tree = id(lines.next()?.strip_prefix("tree ")?)?;
    let parent = match lines.next_if(|l| l.starts_with("parent ")) {
        Some(l) => Some(id(l.strip_prefix("parent ")?)?),
        None => None,
    };
    let author = lines.next()?.strip_prefix("author ")?.to_string();
    let committer = lines.next()?.strip_prefix("committer ")?.to_string();
    Some(Snapshot { tree, parent, author, committer })
}

// ---- a store, read step by step ----

/// Where a step is.
enum At {
    /// A folder of the `local` store.
    Local(u64),
    Commit(String),
}

/// A step with what belongs to it.
struct Parts {
    event: Vec<u8>,
    /// (name, contents' id in git, `None` in ordinary files).
    files: Vec<(String, Option<String>)>,
    commit: Vec<u8>,
}

/// One store, read an object at a time.
struct Side<'r> {
    repo: &'r Repo,
    store: Store,
    /// A partial clone may ask its server for a snapshot's objects.
    fetch: bool,
    ids: Odb,
    contents: Option<Cat>,
    /// What is here.
    here: Option<Cat>,
    /// What is here or on the server of a partial clone.
    heads: Option<Cat>,
    /// Contents that could not be read: each is tried once.
    lost: HashSet<String>,
}

/// What a `git cat-file` answers. One that ends over an object it cannot read (a damaged one, one of a server that is
/// away) knows nothing of it, and the next question gets a new one.
fn ask<T>(cat: &mut Option<Cat>, question: impl FnOnce(&mut Cat) -> Result<Option<T>>) -> Option<T> {
    let answer = question(cat.as_mut()?);
    if answer.is_err() {
        *cat = None;
    }
    answer.ok().flatten()
}

impl<'r> Side<'r> {
    fn new(repo: &'r Repo, store: Store, fetch: bool) -> Side<'r> {
        let ids = Odb::of_store(Default::default(), true, repo.sha256);
        Side { repo, store, fetch, ids, contents: None, here: None, heads: None, lost: HashSet::new() }
    }

    /// The repository whose refs and objects hold the store (for ordinary files: the project's).
    fn of(&self) -> &Repo {
        match &self.store {
            Store::Remote(r) => &r.repo,
            _ => self.repo,
        }
    }

    fn plain(&self) -> Option<&Odb> {
        self.store.odb().filter(|o| o.is_plain())
    }

    fn read_git(&mut self, name: &str, kind: &str) -> Result<Option<Vec<u8>>> {
        if self.contents.is_none() {
            self.contents = Some(self.of().git.cat(true)?);
        }
        Ok(ask(&mut self.contents, |c| c.read(name, kind)))
    }

    /// An object of this store.
    fn read(&mut self, kind: &str, id: &str) -> Result<Option<Vec<u8>>> {
        if let Some(odb) = self.plain() {
            return Ok(odb.read_checked(kind, id));
        }
        if !self.fetch && !self.has(kind, id)? {
            return Ok(None);
        }
        Ok(self.read_git(id, kind)?.filter(|d| self.ids.id(kind, d) == id))
    }

    /// The object is here: a partial clone does not ask its server, which would be a fetch for each.
    fn has(&mut self, kind: &str, id: &str) -> Result<bool> {
        if let Some(odb) = self.plain() {
            return Ok(odb.has(kind, id));
        }
        if self.here.is_none() {
            self.here = Some(self.of().git.with_env("GIT_NO_LAZY_FETCH", "1").cat(false)?);
        }
        Ok(ask(&mut self.here, |c| c.info(id)).is_some_and(|(k, _)| k == kind))
    }

    /// The size of a snapshot's content. The `local` store of a partial clone leaves out what the project's objects
    /// (or its server) have.
    fn blob_size(&mut self, id: &str) -> Result<Option<u64>> {
        let here = self.plain().and_then(|o| std::fs::metadata(o.plain_path("blob", id)).ok()).map(|m| m.len());
        if here.is_some() {
            return Ok(here);
        }
        if self.heads.is_none() {
            self.heads = Some(self.of().git.cat(false)?);
        }
        Ok(ask(&mut self.heads, |c| c.info(id)).filter(|(k, _)| k == "blob").map(|(_, n)| n))
    }

    fn blob(&mut self, id: &str) -> Result<Option<Vec<u8>>> {
        match self.plain().and_then(|o| o.read_checked("blob", id)) {
            Some(b) => Ok(Some(b)),
            None => Ok(self.read_git(id, "blob")?.filter(|d| self.ids.id("blob", d) == id)),
        }
    }

    /// A snapshot's content can be sent: it is all there, and no larger than a receiver takes.
    fn blob_ok(&mut self, id: &str) -> Result<bool> {
        let ok = !self.lost.contains(id)
            && self.blob_size(id)?.is_some_and(|n| n <= Limits::default().content)
            && self.blob(id)?.is_some();
        if !ok {
            self.lost.insert(id.into());
        }
        Ok(ok)
    }

    /// The steps of a session, oldest first, and whether they are a metadata copy. `metadata`: which of the two to
    /// read; `None`: the full journal, unless the copy is further along (as [`journal::events`]).
    fn steps(&mut self, session: &str, metadata: Option<bool>) -> Result<(Vec<At>, bool)> {
        if let Store::Local(l) = &self.store {
            return Ok((l.steps(session).into_iter().map(At::Local).collect(), false));
        }
        if matches!(&self.store, Store::Remote(r) if !r.exists()) {
            return Ok((vec![], metadata.unwrap_or(false)));
        }
        let mut best: Option<(String, u64, bool)> = None;
        for meta in [false, true].into_iter().filter(|m| metadata.is_none_or(|want| want == *m)) {
            let name = format!("{}{session}", if meta { META_PREFIX } else { PREFIX });
            let Some(tip) = self.of().git.rev(&name) else { continue };
            let event = self.read_git(&format!("{tip}:event.json"), "blob")?.ok_or_else(|| unreadable(session))?;
            let seq = parse_event(&event)?.seq;
            if best.as_ref().is_none_or(|(_, s, _)| seq > *s) {
                best = Some((tip, seq, meta));
            }
        }
        let Some((tip, seq, meta)) = best else { return Ok((vec![], metadata.unwrap_or(false))) };
        // the chain of events is no longer than `seq`: what comes before the first one is the project's history
        let count = format!("--max-count={seq}");
        let list = self.of().git.run(&["rev-list", "--first-parent", "--reverse", &count, &tip])?;
        Ok((list.lines().filter(|l| !l.is_empty()).map(|c| At::Commit(c.into())).collect(), meta))
    }

    fn event(&mut self, session: &str, at: &At) -> Result<Vec<u8>> {
        let found = match (at, &self.store) {
            (At::Local(n), Store::Local(l)) => std::fs::read(l.step_dir(session, *n).join("event.json")).ok(),
            (At::Commit(c), _) => self.read_git(&format!("{c}:event.json"), "blob")?,
            _ => None,
        };
        found.ok_or_else(|| unreadable(session))
    }

    fn step(&mut self, session: &str, at: &At) -> Result<Parts> {
        let event = self.event(session, at)?;
        let (mut files, mut commit) = (vec![], vec![]);
        match (at, &self.store) {
            (At::Local(n), Store::Local(l)) => {
                for e in std::fs::read_dir(l.step_dir(session, *n))? {
                    let name = e?.file_name().to_string_lossy().into_owned();
                    files.push((name, None));
                }
            }
            (At::Commit(c), _) => {
                commit = self.read_git(c, "commit")?.ok_or_else(|| unreadable(session))?;
                let tree = self.read_git(&format!("{c}^{{tree}}"), "tree")?;
                let width = if self.repo.sha256 { 32 } else { 20 };
                let entries = tree.and_then(|t| parse_tree(&t, width)).ok_or_else(|| unreadable(session))?;
                files.extend(entries.into_iter().map(|e| (String::from_utf8_lossy(&e.name).into_owned(), Some(e.id))));
            }
            _ => {}
        }
        files.retain(|(n, _)| n != "event.json");
        files.sort();
        Ok(Parts { event, files, commit })
    }

    fn file(&mut self, session: &str, at: &At, name: &str, id: &Option<String>) -> Result<Vec<u8>> {
        let found = match (at, &self.store, id) {
            (At::Local(n), Store::Local(l), _) => std::fs::read(l.step_dir(session, *n).join(name)).ok(),
            (_, _, Some(id)) => self.read_git(id, "blob")?,
            _ => None,
        };
        found.ok_or_else(|| unreadable(session))
    }

    /// The number of a step.
    fn seq(&mut self, session: &str, at: &At) -> Option<u64> {
        match at {
            At::Local(n) => Some(*n),
            At::Commit(_) => Some(parse_event(&self.event(session, at).ok()?).ok()?.seq),
        }
    }

    /// The step after `last` with the ids of its attachments, when all of it can be read and a receiver takes it. Its
    /// snapshot is not looked at.
    fn sendable(&mut self, session: &str, at: &At, last: u64, metadata: bool) -> Result<(Event, Parts, Vec<String>)> {
        let bad = |why: &str| Error::new(INTEGRITY, "journal_step", why);
        let step = self.step(session, at)?;
        let e = parse_event(&step.event)?;
        if let Some(why) = misplaced(self.repo, &e, session, last, metadata) {
            return Err(bad(why));
        }
        if step.event.len() as u64 > EVENT || step.commit.len() as u64 > COMMIT || step.files.len() > FILES {
            return Err(bad("the step is larger than a receiver takes"));
        }
        let (mut ids, mut names) = (vec![], HashSet::new());
        for (name, id) in &step.files {
            if !file_name_ok(name) {
                return Err(bad(&format!("the name of the attachment {name:?} is a path")));
            }
            if !names.insert(name.to_lowercase()) {
                return Err(bad(&format!("two attachments have the name {name:?}")));
            }
            let data = self
                .file(session, at, name, id)
                .map_err(|_| bad(&format!("the attachment {name:?} cannot be read")))?;
            if data.len() as u64 > Limits::default().content {
                return Err(bad(&format!("the attachment {name:?} is larger than a receiver takes")));
            }
            ids.push(self.ids.id("blob", &data));
        }
        Ok((e, step, ids))
    }

    /// (step, digest of the session up to it) of each step.
    fn chain(&mut self, session: &str, steps: &[At]) -> Result<Vec<(u64, String)>> {
        let mut chain: Vec<(u64, String)> = Vec::with_capacity(steps.len());
        for at in steps {
            let e = parse_event(&self.event(session, at)?)?;
            let d = digest(chain.last().map_or("", |(_, d)| d), &e)?;
            chain.push((e.seq, d));
        }
        Ok(chain)
    }
}

fn unreadable(session: &str) -> Error {
    Error::new(INTEGRITY, "journal_step", format!("a step of the session {session} cannot be read"))
}

fn parse_event(bytes: &[u8]) -> Result<Event> {
    let e: Event = serde_json::from_slice(bytes)
        .map_err(|e| Error::new(INTEGRITY, "journal_step", format!("an event cannot be read: {e}")))?;
    check_format("journal event", &format!("step {}", e.seq), e.format, journal::FORMAT)?;
    Ok(e)
}

/// Why the event cannot be the step of `session` after `last`.
fn misplaced(repo: &Repo, e: &Event, session: &str, last: u64, metadata: bool) -> Option<&'static str> {
    if e.session != session {
        return Some("a step of another session");
    }
    // (a metadata copy leaves some steps out)
    if !(e.seq == last.saturating_add(1) || metadata && e.seq > last) {
        return Some("the steps are not in their order");
    }
    let ids = [&e.snapshot, &e.tree].into_iter().flatten().all(|i| is_id(repo, i));
    (!ids).then_some("a snapshot without a proper id")
}

/// The names of a store's sessions, also of those whose last step cannot be read.
fn names(repo: &Repo, store: &Store) -> Result<Vec<String>> {
    let git = match store {
        Store::Local(l) => return Ok(l.names()),
        Store::Remote(r) if !r.exists() => return Ok(vec![]),
        Store::Remote(r) => &r.repo.git,
        Store::Project => &repo.git,
    };
    let refs = git.run(&["for-each-ref", "--format=%(refname)", PREFIX, META_PREFIX])?;
    Ok(refs
        .lines()
        .filter_map(|r| r.strip_prefix(PREFIX).or_else(|| r.strip_prefix(META_PREFIX)))
        .map(String::from)
        .collect())
}

/// The sessions `what` names, each once.
fn selected(repo: &Repo, what: &Select) -> Result<Vec<(Store, String)>> {
    let mut found: Vec<(Store, String)> = vec![];
    let mut add = |store: Store, session: String| {
        if !found.iter().any(|(s, n)| s.id() == store.id() && *n == session) {
            found.push((store, session));
        }
    };
    for s in &what.sessions {
        let id = store::qualify(what.source.as_deref(), Some(s)).unwrap_or_default();
        let (at, bare) = store::locate(repo, &id)?;
        if !bare.is_empty() && at.has(repo, &bare) {
            add(at, bare);
            continue;
        }
        if bare.is_empty() {
            return Err(Error::new(USAGE, "no_session", "which session?").next("spruce journal sessions"));
        }
        let (at, bare) = store::locate(repo, &journal::resolve_session(repo, Some(id))?)?;
        add(at, bare);
    }
    if let Some(prefix) = &what.prefix {
        let (own, bare) = store::split(prefix);
        let stores = match what.source.as_deref().or(own) {
            Some(id) => vec![store::by_id(repo, id)?],
            None => store::all(repo),
        };
        for st in stores {
            let mut names = names(repo, &st)?;
            names.retain(|s| s.starts_with(bare));
            names.sort();
            names.into_iter().for_each(|s| add(st.clone(), s));
        }
    }
    Ok(found)
}

// ---- what a clone has ----

#[derive(Serialize, Deserialize)]
struct HaveHead {
    spruce_journal_have: u32,
    ids: String,
    /// Everything goes to this source.
    #[serde(default)]
    into: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum HaveLine {
    Session {
        source: String,
        session: String,
        step: u64,
        digest: String,
        /// `None`: the store does not say.
        metadata: Option<bool>,
    },
    Contents {
        source: String,
        contents: Vec<String>,
    },
}

/// What a receiver has, for [`export`].
#[derive(Clone, Debug, Default)]
pub struct Have {
    ids: String,
    into: Option<String>,
    /// (source, session, metadata copy) → (last step, digest).
    sessions: HashMap<(String, String, Option<bool>), (u64, String)>,
    /// source → ids.
    contents: HashMap<String, HashSet<String>>,
}

/// Write what this clone has of the sessions `what` names, and the contents of its journals, for `spruce journal
/// export --have` in another clone. A name or a prefix no session has is no error. The contents are those of the whole
/// store, not of these sessions only: the list has the ids of what other sessions hold too (never the contents, nor
/// the names of those sessions). `into`: the source [`import`] will be told to store in (as [`ImportOpts::source`]).
pub fn have(repo: &Repo, what: &Select, into: Option<&str>, to: &mut dyn Write) -> Result<()> {
    let mut to = BufWriter::new(to);
    let mut line = |v: serde_json::Value| -> Result<()> { Ok(writeln!(to, "{v}")?) };
    let into = into.map(|id| store::receiving(repo, id, None)).transpose()?;
    let name = into.as_ref().map(|s| s.id().to_string());
    line(serde_json::to_value(HaveHead { spruce_journal_have: VERSION, ids: ids_of(repo).into(), into: name })?)?;
    let stores = match into {
        Some(s) => vec![s],
        None => store::all(repo),
    };
    let named = |st: &Store, s: &str| {
        let is = |id: &str, whole: bool| {
            let (source, bare) = store::split(id);
            let here = source.or(what.source.as_deref()).is_none_or(|x| stores.len() == 1 || x == st.id());
            here && if whole { bare == s } else { s.starts_with(bare) }
        };
        what.sessions.iter().any(|x| is(x, true)) || what.prefix.as_deref().is_some_and(|p| is(p, false))
    };
    for st in &stores {
        let mut side = Side::new(repo, st.clone(), true);
        let mut trees: Vec<String> = vec![];
        for (session, tip) in st.sessions(repo)?.into_iter().filter(|(s, _)| named(st, s)) {
            for meta in if st.odb().is_some_and(Odb::is_plain) { vec![None] } else { vec![Some(false), Some(true)] } {
                let (steps, _) = side.steps(&session, meta)?;
                if let Some((step, digest)) = side.chain(&session, &steps)?.pop() {
                    line(json!({ "source": st.id(), "session": session, "step": step, "digest": digest,
                                 "metadata": meta }))?;
                }
            }
            trees.extend(tip.tree);
        }
        let mut part: Vec<String> = vec![];
        let mut content = |id: String| -> Result<()> {
            part.push(id);
            if part.len() >= 500 {
                line(json!({ "source": st.id(), "contents": std::mem::take(&mut part) }))?;
            }
            Ok(())
        };
        // a folder that is listed is there with all it holds: a partial clone cannot say that of its own
        let partial = store::is_partial(repo);
        match st {
            Store::Local(l) => l.each_content(!partial, &mut content)?,
            Store::Remote(r) if r.exists() => {
                let args = ["cat-file", "--batch-all-objects", "--batch-check=%(objecttype) %(objectname)"];
                for l in r.repo.git.run(&args)?.lines() {
                    if let Some(("blob" | "tree", id)) = l.split_once(' ') {
                        content(id.into())?;
                    }
                }
            }
            // the project's objects are too many to name: what is likely to come again is
            Store::Project if !partial => {
                trees.extend(["HEAD".to_string(), repo.main_ref()]);
                let mut seen = HashSet::new();
                for t in trees {
                    let tree = repo.git.run(&["rev-parse", "--verify", "-q", &format!("{t}^{{tree}}")]).ok();
                    let Some(tree) = tree.filter(|t| seen.insert(t.clone())) else {
                        continue;
                    };
                    let list = repo.git.run_bytes(&["ls-tree", "-r", "-t", "-z", "--full-tree", &tree], None)?;
                    content(tree)?;
                    for l in list.split(|&b| b == 0) {
                        let head = String::from_utf8_lossy(l.split(|&b| b == b'\t').next().unwrap_or_default());
                        if let [_, "blob" | "tree", id] = head.split(' ').collect::<Vec<_>>()[..]
                            && seen.insert(id.to_string())
                        {
                            content(id.into())?;
                        }
                    }
                }
            }
            _ => {}
        }
        if !part.is_empty() {
            line(json!({ "source": st.id(), "contents": part }))?;
        }
    }
    to.flush()?;
    Ok(())
}

impl Have {
    /// Read what [`have`] wrote.
    pub fn read(from: &mut dyn Read) -> Result<Have> {
        let bad =
            |why: &str| Error::new(INTEGRITY, "journal_have", format!("not a list of `spruce journal have`: {why}"));
        let mut from = BufReader::new(from);
        let mut found = Have::default();
        let mut first = true;
        loop {
            let mut line = vec![];
            (&mut from).take(LINE).read_until(b'\n', &mut line)?;
            if line.is_empty() {
                return if first { Err(bad("it is empty")) } else { Ok(found) };
            }
            if line.pop() != Some(b'\n') {
                return Err(bad("it was cut, or a line is too long"));
            }
            if first {
                let head: HaveHead = serde_json::from_slice(&line).map_err(|_| bad("its first line"))?;
                check_format("the list", "`spruce journal have`", head.spruce_journal_have, VERSION)?;
                (found.ids, found.into, first) = (head.ids, head.into, false);
                continue;
            }
            match serde_json::from_slice(&line).map_err(|_| bad("a line"))? {
                HaveLine::Session { source, session, step, digest, metadata } => {
                    found.sessions.insert((source, session, metadata), (step, digest));
                }
                HaveLine::Contents { source, contents } => {
                    found.contents.entry(source).or_default().extend(contents);
                }
            }
        }
    }

    fn session(&self, source: &str, session: &str, metadata: bool) -> Option<&(u64, String)> {
        let source = self.into.as_deref().unwrap_or(source).to_string();
        let mut key = (source, session.to_string(), Some(metadata));
        self.sessions.get(&key).or_else(|| {
            key.2 = None;
            self.sessions.get(&key)
        })
    }
}

// ---- export ----

struct Output<'w> {
    to: BufWriter<&'w mut dyn Write>,
    bytes: u64,
}

impl Output<'_> {
    fn line(&mut self, v: &impl Serialize) -> Result<()> {
        let text = serde_json::to_string(v)?;
        writeln!(self.to, "{text}")?;
        self.bytes += text.len() as u64 + 1;
        Ok(())
    }

    fn record(&mut self, r: &Record, data: &[&[u8]]) -> Result<()> {
        self.line(r)?;
        for d in data {
            self.to.write_all(d)?;
            self.bytes += d.len() as u64;
        }
        self.to.write_all(b"\n")?;
        self.bytes += 1;
        Ok(())
    }
}

/// What the receiver has for one source, or got in this stream.
struct Known<'h> {
    listed: Option<&'h HashSet<String>>,
    sent: HashSet<String>,
    /// Snapshots sent (`true`), or not whole here.
    snapshots: HashMap<String, bool>,
}

impl Known<'_> {
    fn has(&self, id: &str) -> bool {
        self.listed.is_some_and(|l| l.contains(id)) || self.sent.contains(id)
    }
}

/// Write the sessions `what` names to `to`. `have`: what the receiver has. What cannot be read is left out and
/// reported, see [`Sent`].
pub fn export(repo: &Repo, what: &Select, have: Option<&Have>, to: &mut dyn Write) -> Result<Exported> {
    if let Some(h) = have.filter(|h| h.ids != ids_of(repo)) {
        return Err(other_ids(repo, &h.ids));
    }
    let sessions = selected(repo, what)?;
    let mut out = Output { to: BufWriter::new(to), bytes: 0 };
    out.line(&Head { spruce_journal_stream: VERSION, ids: ids_of(repo).into() })?;
    let mut done = Exported::default();
    // by the store the receiver puts them in
    let mut known: HashMap<String, Known> = HashMap::new();
    let mut sides: HashMap<String, (Side, Option<Writing>)> = HashMap::new();
    for (store, session) in sessions {
        let id = store.id().to_string();
        let into = have.and_then(|h| h.into.clone()).unwrap_or_else(|| id.clone());
        let known = known.entry(into.clone()).or_insert_with(|| Known {
            listed: have.and_then(|h| h.contents.get(&into)),
            sent: HashSet::new(),
            snapshots: HashMap::new(),
        });
        if !sides.contains_key(&id) {
            // no prune while it is read
            let reading = store.begin(repo)?;
            sides.insert(id.clone(), (Side::new(repo, store, true), reading));
        }
        let (side, _) = sides.get_mut(&id).expect("made above");
        done.sessions.push(export_session(side, &session, have, known, &mut out)?);
    }
    done.contents = known.values().map(|k| k.sent.len() as u64).sum();
    out.record(&Record::End {}, &[])?;
    out.to.flush()?;
    done.bytes = out.bytes;
    Ok(done)
}

fn other_ids(repo: &Repo, ids: &str) -> Error {
    let theirs = if ids == "sha256" { "sha256" } else { "sha1" };
    Error::new(
        USAGE,
        "object_format",
        format!("the journal there has {theirs} ids, this repository {}: not the same project", ids_of(repo)),
    )
}

/// What goes out of a session.
struct Begun {
    steps: Vec<At>,
    metadata: bool,
    /// The receiver has the first `from` of them, up to the step `after`, with this digest.
    from: usize,
    after: u64,
    digest: String,
    differs: bool,
}

fn begin_session(side: &mut Side, session: &str, have: Option<&Have>) -> Result<Begun> {
    if !session_ok(session) {
        return Err(Error::new(USAGE, "bad_session", format!("the id of the session {session:?} is not a name")));
    }
    let (steps, metadata) = side.steps(session, None)?;
    if steps.is_empty() {
        return Err(unreadable(session));
    }
    // how far the receiver is, as long as its steps are these
    let theirs = have.and_then(|h| h.session(side.store.id(), session, metadata));
    let (mut after, mut sum, mut from) = (0, String::new(), 0);
    if let Some((step, _)) = theirs {
        for at in &steps {
            let e = parse_event(&side.event(session, at)?)?;
            if e.seq > *step {
                break;
            }
            (after, sum, from) = (e.seq, digest(&sum, &e)?, from + 1);
        }
    }
    let differs = theirs.is_some_and(|(step, d)| (after, &sum) != (*step, d));
    Ok(Begun { steps, metadata, from, after, digest: sum, differs })
}

fn export_session(
    side: &mut Side,
    session: &str,
    have: Option<&Have>,
    known: &mut Known,
    out: &mut Output,
) -> Result<Sent> {
    let source = side.store.id().to_string();
    let mut sent = Sent {
        session: session.into(),
        source: source.clone(),
        after: 0,
        step: 0,
        sent: 0,
        differs: false,
        without_snapshot: 0,
        unreadable: None,
    };
    // (only what is read may fail for this session alone: what cannot be written ends the export)
    let Begun { steps, metadata, from, after, digest, differs } = match begin_session(side, session, have) {
        Ok(b) => b,
        Err(e) => {
            sent.unreadable = Some(e.message.clone());
            return Ok(sent);
        }
    };
    let destination = side.store.key().map(String::from);
    out.record(&Record::Session { session: session.into(), source, destination, metadata, after, digest }, &[])?;
    (sent.after, sent.differs) = (after, differs);
    sent.step = steps.last().and_then(|at| side.seq(session, at)).unwrap_or(after);
    if differs {
        return Ok(sent);
    }
    let mut last = after;
    for at in &steps[from..] {
        // all of it is read before the first part goes out: a part that no step names would break the stream
        let (e, step, ids) = match side.sendable(session, at, last, metadata) {
            Ok(s) => s,
            Err(e) => {
                sent.unreadable = Some(format!("after step {last}: {}", e.message));
                break;
            }
        };
        let snapshot = match &e.snapshot {
            Some(s) => {
                let whole = match known.snapshots.get(s) {
                    Some(w) => *w,
                    None => export_snapshot(side, s, e.tree.as_deref(), known, out)?,
                };
                known.snapshots.insert(s.clone(), whole);
                sent.without_snapshot += u64::from(!whole);
                whole
            }
            None => false,
        };
        for ((name, file), id) in step.files.iter().zip(&ids) {
            let data = side.file(session, at, name, file)?;
            if side.ids.id("blob", &data) != *id {
                return Err(changed(id));
            }
            out.record(&Record::File { name: name.clone(), id: id.clone(), size: data.len() as u64 }, &[&data])?;
        }
        let head = Record::Step {
            id: side.ids.id("blob", &step.event),
            size: step.event.len() as u64,
            commit: step.commit.len() as u64,
            files: digest_files(step.files.iter().zip(&ids).map(|((n, _), i)| (n.as_str(), i.as_str()))),
            snapshot,
        };
        out.record(&head, &[&step.event, &step.commit])?;
        last = e.seq;
        (sent.step, sent.sent) = (sent.step.max(last), sent.sent + 1);
    }
    Ok(sent)
}

/// A content that was read is not there any more, in the middle of what it belongs to.
fn changed(id: &str) -> Error {
    Error::new(INTEGRITY, "missing_object", format!("the content {id} went away while it was sent; export again"))
}

/// Send a snapshot with what the receiver lacks of it. `tree`: what its step says it holds. `false`: it cannot be read
/// whole here, or a receiver would not take it, and none of it was sent.
fn export_snapshot(side: &mut Side, id: &str, tree: Option<&str>, known: &mut Known, out: &mut Output) -> Result<bool> {
    if !is_id(side.repo, id) {
        return Ok(false);
    }
    let Some(raw) = side.read("commit", id)?.filter(|r| r.len() as u64 <= COMMIT) else { return Ok(false) };
    let Some(snap) = parse_snapshot(side.repo, &raw) else { return Ok(false) };
    if tree.is_some_and(|t| t != snap.tree) {
        return Ok(false);
    }
    // all of it is read before the first part goes out (the contents one at a time, so once more to send them)
    let (mut trees, mut blobs, mut seen) = (vec![], vec![], HashSet::new());
    let mut size = 0;
    let mut todo = vec![snap.tree];
    while let Some(t) = todo.pop() {
        if known.has(&t) || !seen.insert(t.clone()) {
            continue;
        }
        let data = side.read("tree", &t)?;
        let Some((data, entries)) = data.and_then(|d| parse_tree(&d, t.len() / 2).map(|e| (d, e))) else {
            return Ok(false);
        };
        size += data.len() as u64;
        if data.len() as u64 > TREE || size > TREES || check_entries(&entries).is_err() {
            return Ok(false);
        }
        for e in entries {
            match e.mode.as_str() {
                "40000" => todo.push(e.id),
                GITLINK => {}
                _ if known.has(&e.id) || !seen.insert(e.id.clone()) => {}
                _ if blobs.len() as u64 >= Limits::default().blobs || !side.blob_ok(&e.id)? => return Ok(false),
                _ => blobs.push(e.id),
            }
        }
        trees.push((t, data));
    }
    for id in blobs {
        let data = side.blob(&id)?.ok_or_else(|| changed(&id))?;
        out.record(&Record::Blob { id: id.clone(), size: data.len() as u64 }, &[&data])?;
        known.sent.insert(id);
    }
    for (id, data) in trees {
        out.record(&Record::Tree { id: id.clone(), size: data.len() as u64 }, &[&data])?;
        known.sent.insert(id);
    }
    out.record(&Record::Snapshot { id: id.into(), size: raw.len() as u64 }, &[&raw])?;
    Ok(true)
}

// ---- import ----

/// How [`import`] stores what comes. Made with `ImportOpts::default()`; its fields can be set then.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ImportOpts {
    /// The source that gets every session (`normal`, `local`, `remote-<hash>`); `None`: the one each comes from.
    pub source: Option<String>,
    pub limits: Limits,
}

fn broken(why: impl std::fmt::Display) -> Error {
    Error::new(INTEGRITY, "journal_stream", format!("the journal stream is broken: {why}"))
}

fn too_much(what: &str) -> Error {
    Error::new(INTEGRITY, "journal_stream_limit", format!("the journal stream is over a limit: {what}"))
}

struct Input<'i> {
    from: BufReader<&'i mut dyn Read>,
    limits: Limits,
    bytes: u64,
}

impl Input<'_> {
    fn cut() -> Error {
        let why = "the journal stream was cut: the steps before that are stored, export and import again for the rest";
        Error::new(INTEGRITY, "journal_stream_cut", why)
    }

    fn count(&mut self, n: u64) -> Result<()> {
        self.bytes = self.bytes.saturating_add(n);
        if self.bytes > self.limits.total { Err(too_much("the size of the whole stream")) } else { Ok(()) }
    }

    fn line(&mut self) -> Result<Vec<u8>> {
        let mut line = vec![];
        (&mut self.from).take(LINE).read_until(b'\n', &mut line)?;
        self.count(line.len() as u64)?;
        match line.pop() {
            Some(b'\n') => Ok(line),
            Some(_) if line.len() as u64 + 1 >= LINE => Err(too_much("the length of a line")),
            _ => Err(Self::cut()),
        }
    }

    /// `size` bytes. Memory is taken as they come, not as they are announced.
    fn data(&mut self, what: &str, size: u64, max: u64) -> Result<Vec<u8>> {
        if size > max {
            return Err(too_much(&format!("the size of {what}")));
        }
        self.count(size)?;
        let mut data = vec![];
        (&mut self.from).take(size).read_to_end(&mut data)?;
        if (data.len() as u64) < size { Err(Self::cut()) } else { Ok(data) }
    }

    /// The line feed after a record's bytes.
    fn close(&mut self) -> Result<()> {
        let mut b = [0];
        match self.from.read(&mut b)? {
            0 => Err(Self::cut()),
            _ if b == *b"\n" => self.count(1),
            _ => Err(broken("a record is longer than it says")),
        }
    }
}

/// A store that gets steps.
struct Target<'r> {
    side: Side<'r>,
    /// No prune takes what a step to come needs.
    _writing: Option<Writing>,
    /// What of safe mode is said of this store.
    odb: Odb,
    /// Folders of snapshots that are in the store, with how many paths and levels they have.
    measured: HashMap<String, (u64, u32)>,
    /// Safe mode: folders found clean at their place.
    looked: HashSet<(Vec<u8>, String)>,
    /// Snapshots of this stream: id → the one stored here (`None`: its commit of the project is not here).
    snapshots: HashMap<String, Option<String>>,
}

impl Target<'_> {
    fn write(&self, kind: &str, data: &[u8]) -> Result<String> {
        let repo = self.side.repo;
        match (self.side.store.odb(), &repo.odb) {
            (Some(o), _) | (None, Some(o)) => o.write(kind, data),
            (None, None) => repo.git.write_raw(kind, data),
        }
    }
}

/// The session the stream is at.
struct Current {
    target: String,
    session: String,
    metadata: bool,
    /// The steps here: (step, digest up to it).
    chain: Vec<(u64, String)>,
    /// The last journal commit here.
    tip: Option<String>,
    /// The last step of the stream, and the digest up to it.
    at: u64,
    digest: String,
    /// Nothing more of it is added.
    stopped: bool,
    row: usize,
}

/// What came since the last step.
#[derive(Default)]
struct Pending {
    blobs: Vec<String>,
    trees: HashMap<String, Vec<u8>>,
    size: u64,
    snapshot: Option<(String, Vec<u8>)>,
    /// (name, file in `spool`, id)
    files: Vec<(String, String, String)>,
    spool: Option<TmpDir>,
}

struct Import<'r> {
    repo: &'r Repo,
    opts: &'r ImportOpts,
    ids: Odb,
    targets: HashMap<String, Target<'r>>,
    /// Safe mode: contents wait here until the step they are for was looked at.
    stage: Option<(TmpDir, Odb)>,
    now: Option<Current>,
    pending: Pending,
    done: Imported,
}

/// Store the sessions of a stream. An error has what was stored before it in its data (`sessions`, `bytes`).
pub fn import(repo: &Repo, from: &mut dyn Read, opts: &ImportOpts) -> Result<Imported> {
    let mut input = Input { from: BufReader::new(from), limits: opts.limits, bytes: 0 };
    let mut import = Import {
        repo,
        opts,
        ids: Odb::of_store(Default::default(), true, repo.sha256),
        targets: HashMap::new(),
        stage: None,
        now: None,
        pending: Pending::default(),
        done: Imported::default(),
    };
    let ended = import.run(&mut input);
    import.finish_row();
    import.done.bytes = input.bytes;
    match ended {
        Ok(()) => Ok(import.done),
        Err(mut e) => {
            let done = serde_json::to_value(&import.done)?;
            match (&mut e.0.data, done) {
                (serde_json::Value::Object(o), serde_json::Value::Object(d)) => o.extend(d),
                (data, d) => *data = d,
            }
            Err(e)
        }
    }
}

impl Import<'_> {
    fn run(&mut self, input: &mut Input) -> Result<()> {
        let head: Head = serde_json::from_slice(&input.line()?)
            .map_err(|_| broken("it does not begin as one (is it the output of `spruce journal export`?)"))?;
        check_format("the journal stream", "its first line", head.spruce_journal_stream, VERSION)?;
        if head.ids != ids_of(self.repo) {
            return Err(other_ids(self.repo, &head.ids));
        }
        loop {
            let line = input.line()?;
            let record: Record = serde_json::from_slice(&line).map_err(|_| broken("a record that is not known"))?;
            let content = input.limits.content;
            match record {
                Record::Session { session, source, destination, metadata, after, digest } => {
                    self.nothing_left()?;
                    self.session(session, &source, destination.as_deref(), metadata, after, digest)?;
                }
                Record::Blob { id, size } => {
                    let data = input.data("a content", size, content)?;
                    self.is("blob", &id, &data)?;
                    self.blob(id, &data)?;
                }
                Record::Tree { id, size } => {
                    let data = input.data("a folder", size, TREE)?;
                    self.is("tree", &id, &data)?;
                    self.pending.size += size;
                    if self.pending.size > TREES {
                        return Err(too_much("the folders of a snapshot"));
                    }
                    self.pending.trees.insert(id, data);
                }
                Record::Snapshot { id, size } => {
                    let data = input.data("a snapshot", size, COMMIT)?;
                    self.is("commit", &id, &data)?;
                    if self.pending.snapshot.replace((id, data)).is_some() {
                        return Err(broken("two snapshots for one step"));
                    }
                }
                Record::File { name, id, size } => {
                    let data = input.data("an attachment", size, content)?;
                    self.is("blob", &id, &data)?;
                    self.file(name, id, &data)?;
                }
                Record::Step { id, size, commit, files, snapshot } => {
                    let event = input.data("an event", size, EVENT)?;
                    let commit = input.data("a journal commit", commit, COMMIT)?;
                    self.is("blob", &id, &event)?;
                    let came = self.pending.files.iter().map(|(name, _, id)| (name.as_str(), id.as_str()));
                    if digest_files(came) != files {
                        return Err(broken("the attachments of a step are not the ones it had"));
                    }
                    // (whole before any of it is stored)
                    input.close()?;
                    self.step(event, commit, snapshot)?;
                    continue;
                }
                Record::End {} => {
                    self.nothing_left()?;
                    return input.close();
                }
            }
            input.close()?;
        }
    }

    /// `data` is what its id says.
    fn is(&self, kind: &str, id: &str, data: &[u8]) -> Result<()> {
        if self.now.is_none() {
            return Err(broken("it does not say which session this is"));
        }
        if self.ids.id(kind, data) == id { Ok(()) } else { Err(broken("a content is not what its id says")) }
    }

    /// Everything that came was for a step.
    fn nothing_left(&self) -> Result<()> {
        let p = &self.pending;
        let none = p.blobs.is_empty() && p.trees.is_empty() && p.snapshot.is_none() && p.files.is_empty();
        if none { Ok(()) } else { Err(broken("contents that no step names")) }
    }

    fn finish_row(&mut self) {
        if let Some(c) = &self.now {
            self.done.sessions[c.row].step = c.chain.last().map_or(0, |(n, _)| *n);
        }
    }

    fn session(
        &mut self,
        session: String,
        source: &str,
        destination: Option<&str>,
        metadata: bool,
        after: u64,
        digest: String,
    ) -> Result<()> {
        self.finish_row();
        if !session_ok(&session) {
            return Err(broken("a session id that is not a name"));
        }
        if source.len() > 100 || !matches!(store::split(&format!("{source}:")), (Some(_), "")) {
            return Err(broken("a source that is not known"));
        }
        let store = match &self.opts.source {
            Some(s) => store::receiving(self.repo, s, None)?,
            None => store::receiving(self.repo, source, destination)?,
        };
        let target = store.id().to_string();
        if self.opts.source.is_none() && target != source {
            return Err(broken("a source that is not known"));
        }
        if !self.targets.contains_key(&target) {
            let writing = store.begin(self.repo)?;
            let odb = match store.odb() {
                Some(o) => o.clone(),
                None => Odb::of_project(self.repo.common_dir.join("objects"), self.repo.sha256),
            };
            self.targets.insert(
                target.clone(),
                Target {
                    side: Side::new(self.repo, store, false),
                    _writing: writing,
                    odb,
                    measured: HashMap::new(),
                    looked: HashSet::new(),
                    snapshots: HashMap::new(),
                },
            );
        }
        self.done.sessions.push(Received {
            session: session.clone(),
            from: source.into(),
            source: target.clone(),
            state: State::UpToDate,
            added: 0,
            step: 0,
            without_snapshot: 0,
        });
        self.now = Some(Current {
            target,
            session,
            metadata,
            chain: vec![],
            tip: None,
            at: after,
            digest,
            stopped: false,
            row: self.done.sessions.len() - 1,
        });
        self.look_again()?;
        let c = self.now.as_ref().expect("set above");
        if after > 0 && !c.chain.iter().any(|(n, d)| *n == after && *d == c.digest) {
            let behind = c.chain.last().is_none_or(|(n, _)| *n < after);
            self.stop(if behind { State::Gap } else { State::Diverged });
        } else if after == 0 && !c.digest.is_empty() {
            return Err(broken("a session that begins in the middle"));
        }
        Ok(())
    }

    /// Read what the store has of the session now.
    fn look_again(&mut self) -> Result<()> {
        let c = self.now.as_mut().expect("in a session");
        let side = &mut self.targets.get_mut(&c.target).expect("its target").side;
        let (steps, _) = side.steps(&c.session, Some(c.metadata))?;
        c.chain = side.chain(&c.session, &steps)?;
        c.tip = steps.last().and_then(|at| match at {
            At::Commit(id) => Some(id.clone()),
            At::Local(_) => None,
        });
        Ok(())
    }

    fn stop(&mut self, state: State) {
        if let Some(c) = &mut self.now {
            c.stopped = true;
            self.done.sessions[c.row].state = state;
        }
    }

    fn blob(&mut self, id: String, data: &[u8]) -> Result<()> {
        let target = self.now.as_ref().map(|c| c.target.clone()).unwrap_or_default();
        let target = self.targets.get_mut(&target).expect("its target");
        if self.pending.blobs.len() as u64 >= self.opts.limits.blobs {
            return Err(too_much("the contents of a step"));
        }
        if !target.side.has("blob", &id)? {
            if self.repo.is_safe() {
                if self.stage.is_none() {
                    let dir = TmpDir::new(&self.repo.common_dir.join("spruce/tmp"), "import")?;
                    let odb = Odb::of_store(dir.0.clone(), true, self.repo.sha256);
                    self.stage = Some((dir, odb));
                }
                self.stage.as_ref().expect("made above").1.write("blob", data)?;
            } else {
                target.write("blob", data)?;
            }
        }
        self.pending.blobs.push(id);
        Ok(())
    }

    fn file(&mut self, name: String, id: String, data: &[u8]) -> Result<()> {
        let p = &mut self.pending;
        if !file_name_ok(&name) {
            return Err(broken("an attachment whose name is a path"));
        }
        if p.files.iter().any(|(n, ..)| n.to_lowercase() == name.to_lowercase()) {
            return Err(broken("two attachments of one name"));
        }
        if p.files.len() >= FILES {
            return Err(too_much("the attachments of a step"));
        }
        if p.spool.is_none() {
            let spool = self.spool()?;
            self.pending.spool = Some(spool);
        }
        let p = &mut self.pending;
        let file = format!("new-{}", p.files.len());
        crate::git::write_new(&p.spool.as_ref().expect("made above").0.join(&file), data)?;
        p.files.push((name, file, id));
        Ok(())
    }

    /// A folder for what comes with a step, or for the step itself: it can be renamed into the store.
    fn spool(&self) -> Result<TmpDir> {
        let store = self.now.as_ref().and_then(|c| self.targets.get(&c.target)).map(|t| &t.side.store);
        match store {
            Some(Store::Local(l)) => TmpDir::new(&l.dir.join("tmp"), "step"),
            _ => TmpDir::new(&self.repo.common_dir.join("spruce/tmp"), "step"),
        }
    }

    fn step(&mut self, raw: Vec<u8>, commit: Vec<u8>, has_snapshot: bool) -> Result<()> {
        let pending = std::mem::take(&mut self.pending);
        let c = self.now.as_ref().ok_or_else(|| broken("a step of no session"))?;
        let (metadata, last, stopped) = (c.metadata, c.at, c.stopped);
        let e: Event = serde_json::from_slice(&raw).map_err(|_| broken("an event that cannot be read"))?;
        check_format("journal event", &format!("step {}", e.seq), e.format, journal::FORMAT)?;
        if let Some(why) = misplaced(self.repo, &e, &c.session, last, metadata) {
            return Err(broken(why));
        }
        if has_snapshot && e.snapshot.is_none() {
            return Err(broken("a snapshot without a proper id"));
        }
        let sum = digest(&c.digest, &e)?;
        let snap = match &pending.snapshot {
            Some((id, data)) => {
                if !has_snapshot || e.snapshot.as_ref() != Some(id) {
                    return Err(broken("a snapshot that its step does not name"));
                }
                Some(parse_snapshot(self.repo, data).ok_or_else(|| broken("a snapshot that is not one"))?)
            }
            None if pending.blobs.is_empty() && pending.trees.is_empty() => None,
            None => return Err(broken("contents that no step names")),
        };
        let (order, lacks) = match &snap {
            Some(s) => {
                if e.tree.as_ref().is_some_and(|t| *t != s.tree) {
                    return Err(broken("a snapshot of another tree than its step says"));
                }
                self.whole(&s.tree, &pending)?
            }
            None => Default::default(),
        };
        if self.repo.is_safe() {
            self.look(&e, &raw, &commit, snap.as_ref(), &pending, &lacks)?;
        }
        // contents first; also those of a session that gets no more steps, since another one of the stream may need them
        let key = self.now.as_ref().map(|c| c.target.clone()).unwrap_or_default();
        let target = self.targets.get_mut(&key).expect("its target");
        if let Some((_, stage)) = &self.stage {
            for id in &pending.blobs {
                if let Some(data) = stage.read_plain("blob", id) {
                    target.write("blob", &data)?;
                    std::fs::remove_file(stage.plain_path("blob", id))?;
                }
            }
        }
        for id in &order {
            target.write("tree", &pending.trees[id])?;
        }
        if let (Some(s), Some((id, data)), true) = (&snap, &pending.snapshot, lacks.is_empty()) {
            let stored = store_snapshot(target, s, id, data)?;
            target.snapshots.insert(id.clone(), stored);
        }
        // the snapshot as it is named here; `Some(None)`: it cannot be here
        let snapshot = match (&e.snapshot, has_snapshot) {
            (Some(id), true) => match target.snapshots.get(id) {
                Some(s) => Some(s.clone()),
                None if stopped => None,
                None => return Err(broken("a snapshot that did not come, or not whole")),
            },
            _ => None,
        };
        let row = self.now.as_ref().map_or(0, |c| c.row);
        self.done.sessions[row].without_snapshot += u64::from(e.snapshot.is_some() && !has_snapshot);
        let c = self.now.as_mut().expect("in a session");
        let before = std::mem::replace(&mut c.digest, sum);
        c.at = e.seq;
        if stopped {
            return Ok(());
        }
        self.place(e, raw, commit, snapshot, &before, pending)
    }

    /// Put a step into its session, unless it is there.
    fn place(
        &mut self,
        e: Event,
        raw: Vec<u8>,
        commit: Vec<u8>,
        snapshot: Option<Option<String>>,
        before: &str,
        pending: Pending,
    ) -> Result<()> {
        // names of the project's store for snapshots of its own are kept; others are written into the event
        let (event, named) = match (&e.snapshot, &snapshot) {
            (Some(old), Some(Some(new))) if old != new => {
                let e = Event { snapshot: Some(new.clone()), ..e.clone() };
                (renamed(raw, old, new, &e)?, Some(new.clone()))
            }
            (_, Some(Some(s))) => (raw, Some(s.clone())),
            _ => (raw, None),
        };
        // the step as a folder, for ordinary files
        let mut made: Option<TmpDir> = None;
        for _ in 0..20 {
            let c = self.now.as_ref().expect("in a session");
            let last = c.chain.last();
            if last.is_some_and(|(n, _)| *n >= e.seq) {
                if !c.chain.iter().any(|(n, d)| *n == e.seq && *d == c.digest) {
                    self.stop(State::Diverged);
                }
                return Ok(());
            }
            if last.map_or("", |(_, d)| d) != before {
                self.stop(State::Diverged);
                return Ok(());
            }
            if snapshot == Some(None) {
                self.stop(State::MissingBase);
                return Ok(());
            }
            let target = &self.targets[&c.target];
            let added = match &target.side.store {
                Store::Local(l) => {
                    let step = match &made {
                        Some(m) => m,
                        None => {
                            // a folder of its own, and the event first: no name of an attachment is in the way
                            let step = self.spool()?;
                            crate::git::write_new(&step.0.join("event.json"), &event)?;
                            for (name, file, _) in &pending.files {
                                let spool = &pending.spool.as_ref().expect("has the files").0;
                                std::fs::rename(spool.join(file), step.0.join(name))?;
                            }
                            made.insert(step)
                        }
                    };
                    let added = l.add_made(&c.session, e.seq, last.map(|(n, _)| *n), step)?;
                    added.then_some(None)
                }
                _ => {
                    let mut entries = vec![("event.json".to_string(), target.write("blob", &event)?)];
                    for (name, file, id) in &pending.files {
                        let data = std::fs::read(pending.spool.as_ref().expect("has the files").0.join(file))?;
                        target.write("blob", &data)?;
                        entries.push((name.clone(), id.clone()));
                    }
                    let made = store_commit(target, &e, &entries, c.tip.as_deref(), named.as_deref(), &commit)?;
                    let refname = format!("{}{}", if c.metadata { META_PREFIX } else { PREFIX }, c.session);
                    let of = target.side.of();
                    let files = of.odb.as_ref().filter(|_| !of.sha256);
                    let files = files.and_then(|_| Files::new(&of.git_dir, &of.common_dir, of.git.envs()));
                    match journal::update_ref(of, files.as_ref(), &refname, &made, c.tip.as_deref()) {
                        Ok(()) => Some(Some(made)),
                        Err(err) if of.git.rev(&refname) == c.tip => return Err(err),
                        Err(_) => None,
                    }
                }
            };
            if let Some(tip) = added {
                let c = self.now.as_mut().expect("in a session");
                c.chain.push((e.seq, c.digest.clone()));
                c.tip = tip;
                let row = &mut self.done.sessions[c.row];
                (row.state, row.added) = (State::Imported, row.added + 1);
                return Ok(());
            }
            // someone else wrote to the session meanwhile
            self.look_again()?;
        }
        Err(Error::new(crate::error::LOCKED, "busy", format!("journal {} keeps moving; try again", e.session)))
    }

    /// The snapshot `root` is here with everything it holds, once what came is stored. Returns the new folders, each
    /// after those in it. In a session that gets no more steps (an old list of [`have`] can be why) it need not be whole:
    /// the folders are those that are, and the second value has the contents and folders that are not here whole.
    fn whole(&mut self, root: &str, pending: &Pending) -> Result<(Vec<String>, HashSet<String>)> {
        let (key, stopped) = self.now.as_ref().map(|c| (c.target.clone(), c.stopped)).unwrap_or_default();
        let target = self.targets.get_mut(&key).expect("its target");
        let blobs: HashSet<&str> = pending.blobs.iter().map(String::as_str).collect();
        let (mut used, mut order, mut there) = (HashSet::new(), vec![], HashSet::new());
        let mut lacks: HashSet<String> = HashSet::new();
        // (folder, its entries once it was opened)
        let mut todo: Vec<(String, Option<Vec<store::TreeEntry>>)> = vec![(root.into(), None)];
        while let Some((id, opened)) = todo.pop() {
            if let Some(entries) = opened {
                if entries.iter().any(|e| e.mode != GITLINK && lacks.contains(&e.id)) {
                    lacks.insert(id);
                    continue;
                }
                let (mut paths, mut depth) = (0u64, 0);
                for e in &entries {
                    let (p, d) = if e.mode == "40000" { target.measured[&e.id] } else { (1, 0) };
                    (paths, depth) = (paths.saturating_add(p), depth.max(d));
                }
                if paths > PATHS || depth + 1 > DEPTH {
                    return Err(too_much("the paths of a snapshot"));
                }
                target.measured.insert(id.clone(), (paths.max(1), depth + 1));
                if pending.trees.contains_key(&id) {
                    order.push(id);
                }
                continue;
            }
            let new = pending.trees.get(&id);
            if lacks.contains(&id) || target.measured.contains_key(&id) && (new.is_none() || used.contains(&id)) {
                continue;
            }
            if todo.len() as u64 > PATHS {
                return Err(too_much("the paths of a snapshot"));
            }
            let entries = match new {
                Some(data) => {
                    used.insert(id.clone());
                    let entries = parse_tree(data, id.len() / 2).ok_or_else(|| broken("a folder that is not one"))?;
                    check_entries(&entries)?;
                    for e in entries.iter().filter(|e| e.mode != "40000" && e.mode != GITLINK) {
                        if blobs.contains(e.id.as_str()) {
                            used.insert(e.id.clone());
                        } else if there.insert(e.id.clone()) && !target.side.has("blob", &e.id)? {
                            lacks.insert(e.id.clone());
                        }
                    }
                    entries
                }
                // in the store: with all it holds, as everything there
                None => {
                    let data = target.side.read("tree", &id)?;
                    let Some(entries) = data.and_then(|d| parse_tree(&d, id.len() / 2)) else {
                        lacks.insert(id);
                        continue;
                    };
                    entries
                }
            };
            let folders: Vec<String> = entries.iter().filter(|e| e.mode == "40000").map(|e| e.id.clone()).collect();
            todo.push((id, Some(entries)));
            todo.extend(folders.into_iter().map(|f| (f, None)));
        }
        if !stopped && !lacks.is_empty() {
            return Err(broken("a snapshot without all that it holds (the list of `journal have` may be old)"));
        }
        let all = pending.blobs.iter().chain(pending.trees.keys());
        if all.into_iter().any(|id| !used.contains(id)) {
            return Err(broken("contents that no step names"));
        }
        // (a folder two others hold may be opened twice)
        let mut seen = HashSet::new();
        order.retain(|id| seen.insert(id.clone()));
        Ok((order, lacks))
    }

    /// Safe mode: all that a step brings, before any of it is stored. `lacks`: what [`Import::whole`] did not find.
    fn look(
        &mut self,
        e: &Event,
        raw: &[u8],
        commit: &[u8],
        snap: Option<&Snapshot>,
        pending: &Pending,
        lacks: &HashSet<String>,
    ) -> Result<()> {
        let Some(guard) = &self.repo.guard else { return Ok(()) };
        let c = self.now.as_ref().expect("in a session");
        let target = self.targets.get_mut(&c.target).expect("its target");
        let mut batch = guard.batch();
        batch.within((!target.side.store.is_project()).then_some(c.target.as_str()));
        batch.text("ref-name", &journal::jref(&c.session));
        batch.record("event.json", raw);
        if commit.is_empty() {
            batch.text("commit-message", &format!("{}: {}", e.kind, e.summary));
        } else {
            batch.commit(commit);
        }
        for (name, file, _) in &pending.files {
            batch.record_name(name.as_bytes());
            if let Some(spool) = &pending.spool {
                batch.record(name, &std::fs::read(spool.0.join(file))?);
            }
        }
        if let Some((_, data)) = &pending.snapshot {
            batch.commit(data);
        }
        let mut looked = vec![];
        if let Some(s) = snap {
            let mut files = vec![];
            let mut todo = vec![(vec![], s.tree.clone())];
            while let Some((dir, id)) = todo.pop() {
                let place = (dir, id);
                if target.looked.contains(&place) {
                    continue;
                }
                let (dir, id) = &place;
                let data = match pending.trees.get(id) {
                    Some(d) => Some(d.clone()),
                    None => target.side.read("tree", id)?,
                };
                for e in data.and_then(|d| parse_tree(&d, id.len() / 2)).unwrap_or_default() {
                    let path = if dir.is_empty() { e.name } else { [&dir[..], &e.name].join(&b'/') };
                    match e.mode.as_str() {
                        "40000" => todo.push((path, e.id)),
                        GITLINK => batch.file_name(&path, None),
                        _ if lacks.contains(&e.id) => batch.file_name(&path, None),
                        _ => files.push(Placed { path, id: e.id, rev: None }),
                    }
                }
                if !lacks.contains(&place.1) {
                    looked.push(place);
                }
            }
            if let Some((_, stage)) = &self.stage {
                batch.also_in(stage);
            }
            crate::safe::history::placed_files(&self.repo.git, &target.odb, files, &mut batch)?;
        }
        batch.done("journal import")?;
        target.looked.extend(looked);
        Ok(())
    }
}

/// The entries of a folder that came: modes git has, names that are names, in git's order (so none twice).
fn check_entries(entries: &[store::TreeEntry]) -> Result<()> {
    let key = |e: &store::TreeEntry| {
        let mut k = e.name.clone();
        if e.mode == "40000" {
            k.push(b'/');
        }
        k
    };
    let modes = ["40000", "100644", "100664", "100755", "120000", GITLINK];
    if !entries.iter().all(|e| modes.contains(&e.mode.as_str()) && entry_name_ok(&e.name)) {
        return Err(broken("a folder with an entry whose name is a path"));
    }
    let names: HashSet<&[u8]> = entries.iter().map(|e| e.name.as_slice()).collect();
    if names.len() != entries.len() || !entries.windows(2).all(|w| key(&w[0]) < key(&w[1])) {
        return Err(broken("a folder that is not in order"));
    }
    Ok(())
}

/// Store a snapshot's commit; its tree is there. `None`: the project's commit it was taken on is not here.
fn store_snapshot(target: &mut Target, s: &Snapshot, id: &str, raw: &[u8]) -> Result<Option<String>> {
    match (&s.parent, target.side.store.is_project()) {
        (Some(p), true) if !target.side.has("commit", p)? => Ok(None),
        // no history of the project in a journal kept elsewhere
        (Some(p), false) => {
            let text = format!(
                "tree {}\nauthor {}\ncommitter {}\n\nspruce snapshot\n\n{BASE}{p}\n",
                s.tree, s.author, s.committer
            );
            target.write("commit", text.as_bytes()).map(Some)
        }
        _ if target.side.has("commit", id)? => Ok(Some(id.into())),
        _ => target.write("commit", raw).map(Some),
    }
}

/// `event.json` with another snapshot id, every other byte as it was.
fn renamed(raw: Vec<u8>, old: &str, new: &str, e: &Event) -> Result<Vec<u8>> {
    let text = String::from_utf8(raw).map_err(|_| broken("an event that cannot be read"))?;
    // at the top level, as spruce writes it: a line inside a string cannot look so
    let (from, to) = (format!("\n  \"snapshot\": \"{old}\""), format!("\n  \"snapshot\": \"{new}\""));
    if text.matches(&from).count() == 1 {
        return Ok(text.replace(&from, &to).into_bytes());
    }
    Ok(serde_json::to_vec_pretty(e)?)
}

/// The journal commit of a step: the one it had, when it says the same, so that both clones have one history.
fn store_commit(
    target: &Target,
    e: &Event,
    entries: &[(String, String)],
    tip: Option<&str>,
    snapshot: Option<&str>,
    raw: &[u8],
) -> Result<String> {
    let mut sorted: Vec<&(String, String)> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut data = vec![];
    for (name, id) in sorted {
        data.extend_from_slice(format!("100644 {name}\0").as_bytes());
        data.extend((0..id.len() / 2).filter_map(|i| u8::from_str_radix(&id[2 * i..2 * i + 2], 16).ok()));
    }
    let tree = target.write("tree", &data)?;
    let mut head = format!("tree {tree}\n");
    for p in tip.into_iter().chain(snapshot) {
        head.push_str(&format!("parent {p}\n"));
    }
    let same = raw.starts_with(format!("{head}author ").as_bytes())
        && std::str::from_utf8(raw).is_ok_and(|t| t[head.len()..].contains("\ncommitter ") && t.contains("\n\n"));
    if same {
        return target.write("commit", raw);
    }
    // the same on every clone, as the metadata copies
    let who = format!("spruce <spruce@journal> {} +0000", crate::util::ts_ms(&e.time).div_euclid(1000).max(0));
    let text = format!("{head}author {who}\ncommitter {who}\n\n{}: {}\n", e.kind, e.summary);
    target.write("commit", text.as_bytes())
}

// ---- for people ----

impl Exported {
    /// One line for each session that was not simply sent, and the sum.
    pub fn human(&self) -> String {
        let mut out = String::new();
        for s in &self.sessions {
            if s.differs {
                out.push_str(&format!(
                    "{}: not sent, the receiver has other steps after step {}\n",
                    s.session, s.after
                ));
            }
            if s.without_snapshot > 0 {
                out.push_str(&format!("{}: {} step(s) without their snapshot\n", s.session, s.without_snapshot));
            }
            if let Some(why) = &s.unreadable {
                out.push_str(&format!("{}: NOT ALL SENT: {why}\n", s.session));
            }
        }
        let steps: u64 = self.sessions.iter().map(|s| s.sent).sum();
        out.push_str(&format!("{} session(s), {steps} new step(s), {} bytes", self.sessions.len(), self.bytes));
        out
    }
}

/// `spruce journal import`.
pub fn import_cmd(repo: &Repo, from: &mut dyn Read, opts: &ImportOpts) -> Result<crate::Out> {
    let done = import(repo, from, opts)?;
    let mut human = String::new();
    for s in &done.sessions {
        let what = match s.state {
            State::Imported => format!("{} new step(s)", s.added),
            State::UpToDate => "nothing new".into(),
            State::Diverged => "DIVERGED: the session here has other steps; it stays as it is".into(),
            State::Gap => {
                "not stored: the steps before the ones sent are not here (export again with a new `have`)".into()
            }
            State::MissingBase => format!(
                "{} new step(s), then stopped: a commit of the project is not here (fetch it, or pass --journal-source)",
                s.added
            ),
        };
        human.push_str(&format!("{}:{}  {what}\n", s.source, s.session));
        if s.without_snapshot > 0 {
            human.push_str(&format!("    {} step(s) came without their snapshot\n", s.without_snapshot));
        }
    }
    if done.sessions.is_empty() {
        human = "no sessions in the stream".into();
    }
    Ok(crate::Out::new(human, serde_json::to_value(&done)?).next("spruce journal sessions"))
}

impl Repo {
    /// Write journal sessions as one stream; see [`crate::journal_stream`].
    pub fn journal_export(&self, what: &Select, have: Option<&Have>, to: &mut dyn Write) -> Result<Exported> {
        export(self, what, have, to)
    }

    /// Store the sessions of a stream; see [`crate::journal_stream`].
    pub fn journal_import(&self, from: &mut dyn Read, opts: &ImportOpts) -> Result<Imported> {
        import(self, from, opts)
    }

    /// Write what this clone has, for [`Repo::journal_export`] in another; see [`crate::journal_stream`].
    pub fn journal_have(&self, what: &Select, into: Option<&str>, to: &mut dyn Write) -> Result<()> {
        have(self, what, into, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The count of contents that wait for a step has a limit, whatever their size, in every session.
    #[test]
    fn one_step_brings_a_limited_number_of_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let made = std::process::Command::new(crate::git::program())
            .args(["-c", "init.defaultBranch=main", "init", "-q"])
            .arg(tmp.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap();
        assert!(made.success());
        let repo = Repo::open(tmp.path(), crate::Options::default()).unwrap();
        let ids = Odb::of_store(Default::default(), true, false);
        let stream = |after: u64, count: u64| {
            let digest = if after > 0 { "x" } else { "" };
            let mut s = format!("{}\n", json!({ "spruce_journal_stream": 1, "ids": "sha1" }));
            let head = json!({ "is": "session", "session": "s", "source": "local", "after": after, "digest": digest });
            s.push_str(&format!("{head}\n\n"));
            for n in 0..count {
                let text = format!("{n:03}");
                let id = ids.id("blob", text.as_bytes());
                s.push_str(&format!("{}\n{text}\n", json!({ "is": "blob", "id": id, "size": 3 })));
            }
            s
        };
        let mut opts = ImportOpts::default();
        assert_eq!(opts.limits.blobs, 1_000_000);
        opts.limits.blobs = 5;
        let slug = |s: String| import(&repo, &mut s.as_bytes(), &opts).unwrap_err().slug.clone();
        for after in [0, 7] {
            assert_eq!(slug(stream(after, 5)), "journal_stream_cut");
            assert_eq!(slug(stream(after, 6)), "journal_stream_limit");
        }
    }
}

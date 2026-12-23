//! Where journals are kept (`journal.mode`): the project's git objects, ordinary files, or a git database that is
//! exchanged with a private repository.
//!
//! - `normal`: `refs/spruce/journal/<session>` in the project's repository (journal.rs, journal_sync.rs).
//! - `local`: ordinary files in `<common git dir>/spruce/journal-local/`:
//!   `sessions/<session>/<step>/event.json` next to the step's attachments, `files/` (contents of snapshots),
//!   `trees/` and `snapshots/`, each named by the id git would give it. Nothing of it is a git object.
//! - `remote`: a bare git repository in `<common git dir>/spruce/journal-remotes/<source>/` with the refs and the
//!   format of `normal`, but objects and refs of its own. Its snapshots are complete by themselves: their history
//!   holds no commit of the project.
//!
//! Every store is a *source* with a stable id: `normal`, `local`, `remote-<hash of the destination>`. New sessions go to
//! the active one (what the configuration says now); sessions of the others stay readable where they are. A session
//! id may be written `<source>:<session>` wherever one is read; it has to be when several sources have the session.
//! A session belongs to the source it began in: continuing it when another one is active is refused.

use crate::error::{Error, GENERAL, INTEGRITY, LOCKED, Result, USAGE};
use crate::git::{Files, Git, Odb};
use crate::journal::{self, Event, Events, PREFIX};
use crate::journal_dest::{self as dest, Dest};
use crate::journal_spool::{SPOOL, Spool};
use crate::journal_sync::META_PREFIX;
use crate::repo::Repo;
use crate::safe::hold::Target;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const NORMAL: &str = "normal";
pub const LOCAL: &str = "local";
const REMOTE: &str = "remote-";

/// `journal.mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Local,
    Remote,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Normal => NORMAL,
            Mode::Local => LOCAL,
            Mode::Remote => "remote",
        }
    }
}

/// The configured mode; an unknown one is an error, never read as `normal`.
pub fn mode(repo: &Repo) -> Result<Mode> {
    match repo.config.journal.mode.as_str() {
        "normal" => Ok(Mode::Normal),
        "local" => Ok(Mode::Local),
        "remote" => Ok(Mode::Remote),
        other => Err(Error::new(
            USAGE,
            "journal_mode",
            format!("journal.mode = \"{}\": use \"normal\", \"local\" or \"remote\"", dest::scrub(other)),
        )
        .next("spruce journal sources")),
    }
}

/// Journals go through the project's repository (`false` also when the mode is unknown).
pub fn in_project(repo: &Repo) -> bool {
    matches!(mode(repo), Ok(Mode::Normal))
}

/// A place journals are read from (`spruce journal sources`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
    /// `normal`, `local` or `remote-<hash>`: the same as long as the store exists.
    pub id: String,
    pub mode: String,
    /// New sessions are recorded here.
    pub active: bool,
    /// The journal repository of a `remote` source, without the scheme's differences (`github.com/me/journal`).
    pub destination: Option<String>,
    pub sessions: usize,
    /// Sessions of the active `remote` source with steps its repository does not have yet, as far as this clone knows
    /// (`None`: nothing is sent from this source).
    pub pending: Option<usize>,
    /// Why the last exchange with the journal repository failed (`None`: it did not).
    pub sync_error: Option<String>,
    /// Steps accepted for this source that are not in its journals yet (see [`crate::journal_spool`]).
    pub pending_steps: usize,
    /// Steps that could not be kept.
    pub skipped_steps: u64,
}

/// One store of journals.
#[derive(Clone)]
pub(crate) enum Store {
    Project,
    Local(LocalStore),
    Remote(Arc<RemoteStore>),
}

/// The files of `journal.mode = "local"`.
#[derive(Clone, Debug)]
pub(crate) struct LocalStore {
    pub dir: PathBuf,
    pub odb: Odb,
}

/// The git database of one journal destination.
pub(crate) struct RemoteStore {
    id: String,
    pub dir: PathBuf,
    /// The destination's address, for the active store only: nothing else is ever exchanged.
    pub dest: Option<Dest>,
    key: String,
    /// The store opened like a repository whose journals are `normal` (`repo.remote` names its tracking refs).
    pub repo: Repo,
    pub odb: Odb,
}

fn base(repo: &Repo) -> PathBuf {
    repo.common_dir.join("spruce")
}

/// The id of a source and the bare session of `id`: `local:abc` → (`local`, `abc`).
pub fn split(id: &str) -> (Option<&str>, &str) {
    match id.split_once(':') {
        Some((s, rest)) if s == NORMAL || s == LOCAL || s.starts_with(REMOTE) => (Some(s), rest),
        _ => (None, id),
    }
}

/// `<source>:<session>` (the session as it is without a source). An empty session means the newest one there.
pub fn qualify(source: Option<&str>, session: Option<&str>) -> Option<String> {
    match (source, session) {
        (Some(src), s) => Some(format!("{src}:{}", split(s.unwrap_or_default()).1)),
        (None, s) => s.map(String::from),
    }
}

/// The beginning of a session id for people, after its source when it is named.
pub fn short_id(id: &str) -> &str {
    let from = split(id).0.map_or(0, |s| s.len() + 1);
    id.get(..from + 8).unwrap_or(id)
}

pub(crate) fn source_id(key: &str) -> String {
    use sha2::Digest;
    let h = sha2::Sha256::digest(key.as_bytes());
    format!("{REMOTE}{}", h.iter().take(6).map(|b| format!("{b:02x}")).collect::<String>())
}

/// The store new sessions go to, as the configuration says: an error when it does not say it clearly. Nothing is
/// written yet.
pub(crate) fn active(repo: &Repo) -> Result<Store> {
    Ok(match mode(repo)? {
        Mode::Normal => Store::Project,
        Mode::Local => Store::Local(LocalStore::of(repo)),
        Mode::Remote => {
            let d = dest::of_repo(repo)?;
            let id = source_id(&d.key);
            let dir = base(repo).join("journal-remotes").join(&id);
            Store::Remote(Arc::new(RemoteStore::new(repo, id, dir, d.key.clone(), Some(d))))
        }
    })
}

/// The active store's id; `None` when the configuration is not valid.
pub fn active_id(repo: &Repo) -> Option<String> {
    active(repo).ok().map(|s| s.id().to_string())
}

/// Where new sessions go, for `spruce doctor`: nothing is made, sent or written.
#[derive(Clone, Debug)]
pub struct Active {
    /// The id of the source.
    pub id: String,
    pub mode: Mode,
    /// The folder on this machine that holds the steps; it may not be there yet.
    pub dir: PathBuf,
    /// The journal repository as git gets it (`journal.mode = "remote"`): checked, also behind ssh host aliases.
    pub url: Option<String>,
}

/// The active source. An error says why nothing can be recorded or exchanged with this configuration.
pub fn active_place(repo: &Repo) -> Result<Active> {
    let store = active(repo)?;
    let (dir, url) = match &store {
        Store::Project => (repo.common_dir.join("objects"), None),
        Store::Local(l) => (l.dir.clone(), None),
        Store::Remote(r) => (r.dir.clone(), Some(crate::journal_sync::address(repo, r)?)),
    };
    Ok(Active { id: store.id().to_string(), mode: store.mode(), dir, url })
}

/// The git databases of journals under a common git directory: (folder, source id, destination).
pub(crate) fn remote_dirs(common_dir: &Path) -> Vec<(PathBuf, String, String)> {
    let mut found = vec![];
    let Ok(rd) = std::fs::read_dir(common_dir.join("spruce/journal-remotes")) else { return found };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("HEAD").is_file()).collect();
    dirs.sort();
    for dir in dirs {
        let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(key) = std::fs::read_to_string(dir.join("destination")) else { continue };
        let key = key.trim_end().to_string();
        if source_id(&key) == id {
            found.push((dir, id, key));
        }
    }
    found
}

/// The sources of `journal.mode = "remote"` that have no git database yet, only steps that wait for one or a note on
/// steps that were lost: (folder, source id, destination).
pub(crate) fn queued_dirs(common_dir: &Path) -> Vec<(PathBuf, String, String)> {
    let all = std::fs::read_dir(common_dir.join("spruce/journal-remotes")).into_iter().flatten().flatten();
    let mut found: Vec<(PathBuf, String, String)> = all
        .map(|e| e.path())
        .filter(|p| !p.join("HEAD").is_file())
        .filter_map(|dir| {
            let id = dir.file_name()?.to_str()?.to_string();
            let key = std::fs::read_to_string(dir.join(SPOOL).join("destination")).ok()?.trim_end().to_string();
            (source_id(&key) == id).then_some((dir, id, key))
        })
        .collect();
    found.sort();
    found
}

/// The session has steps in `store`, or some that wait to be written there.
pub(crate) fn known(repo: &Repo, store: &Store, session: &str) -> bool {
    store.has(repo, session) || Spool::of(repo, store).has(session)
}

/// The stores beside the project's that exist on disk.
fn others(repo: &Repo) -> Vec<Store> {
    let mut found = vec![];
    let local = LocalStore::of(repo);
    if local.dir.is_dir() {
        found.push(Store::Local(local));
    }
    let remotes = remote_dirs(&repo.common_dir).into_iter().chain(queued_dirs(&repo.common_dir));
    found.extend(remotes.map(|(dir, id, key)| Store::Remote(Arc::new(RemoteStore::new(repo, id, dir, key, None)))));
    found
}

/// No journal is kept outside the project's git objects.
pub(crate) fn only_project(repo: &Repo) -> bool {
    others(repo).is_empty()
}

/// The sessions that worked on `branch` and may be named in the project's history: none unless journals are the
/// project's (`journal.mode = "normal"`), and then only those kept there.
pub(crate) fn project_sessions(repo: &Repo, branch: &str) -> Vec<String> {
    if !in_project(repo) {
        return vec![];
    }
    let all = journal::git_events_where(repo, &|_, _| true).unwrap_or_default();
    all.into_iter()
        .filter(|(_, evs)| evs.iter().any(|(_, e)| e.branch.as_deref() == Some(branch)))
        .map(|(s, _)| s)
        .collect()
}

/// A session of one store.
pub(crate) struct Listed {
    /// How it is written where every store is read: the id, with `<source>:` in front when several have it.
    pub name: String,
    pub session: String,
    pub store: Store,
    /// Its last event.
    pub tip: Event,
}

/// The sessions of every store, newest first.
pub(crate) fn listed(repo: &Repo) -> Result<Vec<Listed>> {
    let mut out = vec![];
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for store in all(repo) {
        for (session, tip) in store.sessions(repo)? {
            *count.entry(session.clone()).or_default() += 1;
            out.push(Listed { name: session.clone(), session, store: store.clone(), tip });
        }
    }
    for l in out.iter_mut().filter(|l| count[&l.session] > 1) {
        l.name = format!("{}:{}", l.store.id(), l.session);
    }
    // stable: within one store the order stays as it was
    out.sort_by(|a, b| b.tip.time.cmp(&a.tip.time));
    Ok(out)
}

/// Every store there is, the project's first.
pub(crate) fn all(repo: &Repo) -> Vec<Store> {
    let mut v = vec![Store::Project];
    v.extend(others(repo));
    v
}

/// The store with this id (a unique beginning of a `remote-` id is enough).
pub(crate) fn by_id(repo: &Repo, id: &str) -> Result<Store> {
    let all = all(repo);
    let ids: Vec<String> = all.iter().map(|s| s.id().to_string()).collect();
    if let Some(i) = ids.iter().position(|x| x == id) {
        return Ok(all[i].clone());
    }
    if let Ok(a) = active(repo)
        && a.id() == id
    {
        return Ok(a);
    }
    let hits: Vec<usize> = (0..ids.len())
        .filter(|&i| id.len() > REMOTE.len() && id.starts_with(REMOTE) && ids[i].starts_with(id))
        .collect();
    match hits.as_slice() {
        [i] => Ok(all[*i].clone()),
        _ => Err(Error::new(
            USAGE,
            "unknown_source",
            format!("no journal source '{}' (there are: {})", dest::scrub(id), ids.join(", ")),
        )
        .next("spruce journal sources")),
    }
}

/// The store of the source `id` for sessions that come from another clone, also when nothing of it is here yet.
/// `destination`: the key of its journal repository, as the other clone has it.
pub(crate) fn receiving(repo: &Repo, id: &str, destination: Option<&str>) -> Result<Store> {
    match id {
        NORMAL => return Ok(Store::Project),
        LOCAL => return Ok(Store::Local(LocalStore::of(repo))),
        _ => {}
    }
    let unknown = match by_id(repo, id) {
        Ok(s) => return Ok(s),
        Err(e) => e,
    };
    match destination {
        Some(key) if source_id(key) == id && !key.chars().any(char::is_control) && dest::scrub(key) == key => {
            let dir = base(repo).join("journal-remotes").join(id);
            Ok(Store::Remote(Arc::new(RemoteStore::new(repo, id.into(), dir, key.into(), None))))
        }
        _ => Err(unknown),
    }
}

/// The store that holds the session `id` (`[<source>:]<session>`) and its bare name. A session nowhere to be found
/// is looked for in the project (which then has none).
pub(crate) fn locate(repo: &Repo, id: &str) -> Result<(Store, String)> {
    let (src, bare) = split(id);
    if let Some(src) = src {
        return Ok((by_id(repo, src)?, bare.to_string()));
    }
    let others = others(repo);
    if others.is_empty() {
        return Ok((Store::Project, bare.to_string()));
    }
    let mut hits: Vec<Store> = std::iter::once(Store::Project).chain(others).filter(|s| s.has(repo, bare)).collect();
    match hits.len() {
        0 => Ok((Store::Project, bare.to_string())),
        1 => Ok((hits.remove(0), bare.to_string())),
        _ => Err(ambiguous(bare, &hits.iter().map(|s| format!("{}:{bare}", s.id())).collect::<Vec<_>>())),
    }
}

pub(crate) fn ambiguous(id: &str, found: &[String]) -> Error {
    let mut e = Error::new(
        USAGE,
        "ambiguous_session",
        format!("'{id}' is in several journal sources: {} (name one, or pass --journal-source)", found.join(", ")),
    )
    .data(serde_json::json!({ "sessions": found }));
    e = e.next("spruce journal sources");
    e
}

/// The active store, when `session` may be recorded there: a session that began in another source is not continued.
/// Returns the bare session name too. [`SESSION`](crate::ops::throwaway::SESSION), which stands for "no session",
/// may exist in every source.
pub(crate) fn for_append(repo: &Repo, session: &str) -> Result<(Store, String)> {
    let store = active(repo)?;
    let (src, bare) = split(session);
    if bare.is_empty() {
        return Err(Error::new(USAGE, "no_session", "a step needs a session id"));
    }
    if let Some(src) = src
        && src != store.id()
    {
        return Err(not_continued(bare, src, store.id()));
    }
    if !matches!(store, Store::Project) && journal::sanitize_session(bare) != bare {
        return Err(Error::new(USAGE, "bad_session", "a session id has only letters, digits, - and _"));
    }
    if bare == crate::ops::throwaway::SESSION {
        return Ok((store, bare.to_string()));
    }
    // the source it was bound to when its first step was asked for, also when nothing of it was recorded
    if let Some(from) = journal::load_state(repo, bare).source.filter(|s| s != store.id()) {
        return Err(not_continued(bare, &from, store.id()));
    }
    let elsewhere: Vec<Store> = all(repo).into_iter().filter(|s| s.id() != store.id()).collect();
    if !elsewhere.is_empty()
        && !known(repo, &store, bare)
        && let Some(other) = elsewhere.iter().find(|s| known(repo, s, bare))
    {
        return Err(not_continued(bare, other.id(), store.id()));
    }
    Ok((store, bare.to_string()))
}

/// The session may get more steps with the configuration as it is now; an error says why not.
pub fn appendable(repo: &Repo, session: &str) -> Result<()> {
    for_append(repo, session).map(|_| ())
}

/// What there is of a session in this worktree (see [`presence`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// It has steps.
    Recorded,
    /// An agent's hook met it, and nothing of it was recorded yet (safe mode refused its steps).
    Expected,
    /// Nothing: it was pruned, or never seen here.
    Gone,
}

/// Whether what comes late for a session (the rest of its transcript) still has a session to go to. Of a
/// [`Presence::Recorded`] one a prune may be next: see [`Repo::completing`].
pub fn presence(repo: &Repo, session: &str) -> Result<Presence> {
    let (store, bare) = for_append(repo, session)?;
    if known(repo, &store, &bare) {
        return Ok(Presence::Recorded);
    }
    // a prune makes its note first, then deletes the steps, the state file and the note: looked at in this order,
    // a session it takes is never taken for one that has no steps yet
    let taken = store.unfinished(repo).is_some_and(|all| all.contains(&bare));
    Ok(if !taken && journal::has_state(repo, &bare) { Presence::Expected } else { Presence::Gone })
}

pub(crate) fn not_continued(session: &str, from: &str, now: &str) -> Error {
    Error::new(
        USAGE,
        "session_source",
        format!(
            "session {session} was recorded in the journal source '{from}', and journals go to '{now}' now: start a new \
             session (nothing was recorded)"
        ),
    )
    .next("spruce journal sources")
}

/// Every source, for people and programs. The active one is listed even when it is still empty.
pub fn sources(repo: &Repo) -> Vec<Source> {
    let active = active(repo).ok();
    let mut stores = all(repo);
    if let Some(a) = &active
        && !stores.iter().any(|s| s.id() == a.id())
    {
        stores.push(a.clone());
    }
    let counts = crate::journal_spool::counts(repo);
    let of = |id: &str| counts.iter().find(|c| c.source == id);
    stores
        .iter()
        .map(|s| Source {
            pending_steps: of(s.id()).map_or(0, |c| c.pending),
            skipped_steps: of(s.id()).map_or(0, |c| c.skipped),
            id: s.id().to_string(),
            mode: s.mode().as_str().to_string(),
            active: active.as_ref().is_some_and(|a| a.id() == s.id()),
            destination: s.destination(),
            sessions: s.sessions(repo).map(|v| v.len()).unwrap_or(0),
            pending: match s {
                Store::Remote(r) if active.as_ref().is_some_and(|a| a.id() == s.id()) => {
                    Some(crate::journal_sync::pending(repo, r))
                }
                _ => None,
            },
            sync_error: match s {
                Store::Remote(r) => r.sync_error(),
                _ => None,
            },
        })
        .collect()
}

/// `spruce journal sources`.
pub fn sources_cmd(repo: &Repo) -> Result<crate::output::Out> {
    let list = sources(repo);
    let problem = active(repo).err();
    let mut human = String::new();
    for s in &list {
        human.push_str(&format!(
            "{} {:<20} {:>4} sessions  {}\n",
            if s.active { "*" } else { " " },
            s.id,
            s.sessions,
            match (&s.destination, s.mode.as_str()) {
                (Some(d), _) => d.as_str(),
                (None, LOCAL) => "files in .git/spruce, never sent",
                _ => "this repository's git objects",
            }
        ));
        if let Some(n) = s.pending.filter(|n| *n > 0) {
            human.push_str(&format!("    {n} session(s) with steps not sent yet\n"));
        }
        if s.pending_steps > 0 || s.skipped_steps > 0 {
            human.push_str(&format!("    {} step(s) pending, {} skipped\n", s.pending_steps, s.skipped_steps));
        }
        if let Some(e) = &s.sync_error {
            human.push_str(&format!("    last exchange failed: {e}\n"));
        }
    }
    if let Some(e) = &problem {
        human.push_str(&format!("nothing is recorded: {}\n", e.message));
    }
    Ok(crate::output::Out::new(
        human,
        serde_json::json!({ "sources": list, "mode": dest::scrub(&repo.config.journal.mode),
                            "error": problem.map(|e| e.message.clone()) }),
    )
    .next("spruce journal sessions"))
}

/// The source of a session as [`journal::sessions`] names it.
pub fn source_of(repo: &Repo, id: &str) -> String {
    match split(id) {
        (Some(s), _) => s.to_string(),
        _ => locate(repo, id).map(|(s, _)| s.id().to_string()).unwrap_or_else(|_| NORMAL.into()),
    }
}

impl Store {
    pub fn id(&self) -> &str {
        match self {
            Store::Project => NORMAL,
            Store::Local(_) => LOCAL,
            Store::Remote(r) => &r.id,
        }
    }

    pub fn mode(&self) -> Mode {
        match self {
            Store::Project => Mode::Normal,
            Store::Local(_) => Mode::Local,
            Store::Remote(_) => Mode::Remote,
        }
    }

    /// The key of its journal repository, as it is (what [`receiving`] makes the store from).
    pub fn key(&self) -> Option<&str> {
        match self {
            Store::Remote(r) => Some(&r.key),
            _ => None,
        }
    }

    fn destination(&self) -> Option<String> {
        match self {
            Store::Remote(r) => Some(dest::scrub(&r.key)),
            _ => None,
        }
    }

    pub fn is_project(&self) -> bool {
        matches!(self, Store::Project)
    }

    /// Where the store keeps contents (`None`: the project's objects).
    pub fn odb(&self) -> Option<&Odb> {
        match self {
            Store::Project => None,
            Store::Local(l) => Some(&l.odb),
            Store::Remote(r) => Some(&r.odb),
        }
    }

    pub fn has(&self, repo: &Repo, session: &str) -> bool {
        let refs = |r: &Repo| [PREFIX, META_PREFIX].iter().any(|p| r.git.rev(&format!("{p}{session}")).is_some());
        match self {
            Store::Project => refs(repo),
            Store::Local(l) => l.last(session).is_some(),
            Store::Remote(r) => r.exists() && refs(&r.repo),
        }
    }

    /// The repository with the refs of its journals (`None`: it has no refs, or is not made yet).
    pub fn refs_repo<'a>(&'a self, repo: &'a Repo) -> Option<&'a Repo> {
        match self {
            Store::Project => Some(repo),
            Store::Remote(r) => r.exists().then_some(&r.repo),
            Store::Local(_) => None,
        }
    }

    /// (session, its last event), newest first.
    pub fn sessions(&self, repo: &Repo) -> Result<Vec<(String, Event)>> {
        match self {
            Store::Project => journal::git_sessions(repo),
            Store::Remote(r) if r.exists() => journal::git_sessions(&r.repo),
            Store::Remote(_) => Ok(vec![]),
            Store::Local(l) => l.sessions(),
        }
    }

    pub fn events(&self, repo: &Repo, session: &str) -> Result<Events> {
        match self {
            Store::Project => journal::git_events(repo, session),
            Store::Remote(r) if r.exists() => journal::git_events(&r.repo, session),
            Store::Remote(_) => Ok(Arc::new(vec![])),
            Store::Local(l) => l.events(session),
        }
    }

    /// The last step of a session: what names it in the store, and its event.
    pub fn tip(&self, repo: &Repo, session: &str) -> Result<Option<(String, Event)>> {
        let found = match self {
            Store::Project => return Err(Error::new(GENERAL, "journal", "the project's journal is read with git")),
            Store::Local(l) => l.last(session).and_then(|n| l.read(session, n)),
            Store::Remote(r) => r.tip(session)?,
        };
        if let Some((id, e)) = &found {
            crate::util::check_format("journal event", id, e.format, journal::FORMAT)?; // never onto a newer format
        }
        let _ = repo;
        Ok(found)
    }

    /// Add step `ev` after `tip`; `false`: another writer was first.
    pub fn add(
        &self,
        repo: &Repo,
        ev: &Event,
        attached: &[(String, Vec<u8>)],
        tip: Option<&(String, Event)>,
    ) -> Result<bool> {
        match self {
            Store::Project => Err(Error::new(GENERAL, "journal", "the project's journal is written with git")),
            Store::Local(l) => l.add(ev, attached),
            Store::Remote(r) => r.add(repo, ev, attached, tip.map(|(id, _)| id.as_str())),
        }
    }

    /// The start of the names of this store's private snapshot indexes.
    pub fn index_prefix(&self) -> String {
        let (id, dir) = match self {
            Store::Project => return "snapshot-".into(),
            Store::Local(l) => (LOCAL, &l.dir),
            Store::Remote(r) => (r.id.as_str(), &r.dir),
        };
        // a store deleted by hand and made again has none of what an older index says it has
        format!("snapshot-{id}-{}-", Made::read(dir).map(|m| m.token).unwrap_or_default())
    }

    /// Where git writes what a snapshot adds, before it is copied into this store (`None`: the project's objects).
    pub fn staging(&self, repo: &Repo) -> Result<Option<Staging>> {
        if self.is_project() {
            return Ok(None);
        }
        let also = match self {
            Store::Remote(r) => Some(r.dir.join("objects")),
            _ => None,
        };
        Staging::new(repo, also).map(Some)
    }

    /// Copy a tree git can read into this store.
    pub fn import(&self, repo: &Repo, from: &Git, tree: &str) -> Result<()> {
        let Some(odb) = self.odb() else { return Ok(()) };
        // contents only the project's server has (a partial clone): ordinary files do without them, a journal
        // that goes to another repository has to be whole
        let skip = odb.is_plain() && is_partial(repo);
        import_tree(from, tree, odb, skip)
    }

    /// A git that can read these snapshots and what they hold. An error when one is not here.
    pub fn view(&self, repo: &Repo, snapshots: &[&str]) -> Result<View> {
        let missing = |s: &str| {
            Error::new(
                INTEGRITY,
                "missing_snapshot",
                format!(
                    "snapshot {} is not in the journal source '{}' here (a journal without snapshots, or a pruned one)",
                    crate::util::short(s),
                    self.id()
                ),
            )
        };
        match self {
            Store::Project => Ok(View { objects: None, _tmp: None }),
            Store::Remote(r) => {
                if let Some(s) = snapshots.iter().find(|s| r.repo.git.rev(s).is_none()) {
                    return Err(missing(s));
                }
                Ok(View { objects: Some(r.dir.join("objects")), _tmp: None })
            }
            Store::Local(l) => {
                let (view, lost) = l.materialize(&repo.common_dir, repo.sha256, is_partial(repo), snapshots)?;
                match lost.first() {
                    Some(s) => Err(missing(s)),
                    None => Ok(view),
                }
            }
        }
    }

    /// `path` in each of these snapshots (`None`: not there, or the snapshot is not here).
    pub fn read_path(&self, repo: &Repo, snapshots: &[&str], path: &str) -> Result<Vec<Option<Vec<u8>>>> {
        let git = match self {
            Store::Project => &repo.git,
            Store::Remote(r) => &r.repo.git,
            Store::Local(l) => return Ok(snapshots.iter().map(|s| l.file_at(s, path)).collect()),
        };
        git.read_many(&snapshots.iter().map(|s| format!("{s}:{path}")).collect::<Vec<_>>())
    }

    /// The project commit a snapshot was taken on, when the store notes it.
    pub fn base_commit(&self, repo: &Repo, snapshot: &str) -> Option<String> {
        let text = match self {
            Store::Project => return repo.git.rev(&format!("{snapshot}^")),
            Store::Local(l) => l.odb.read_plain("commit", snapshot)?,
            Store::Remote(r) => r.repo.git.run_bytes(&["cat-file", "commit", snapshot], None).ok()?,
        };
        base_line(&text).and_then(|c| repo.git.rev(&c))
    }

    /// Ready to be written to, and kept from being pruned while the guard lives. With safe mode on, what this thread
    /// holds back for the store waits no longer than that: a prune may then take what it builds on.
    pub fn begin(&self, repo: &Repo) -> Result<Option<Writing>> {
        let (dir, odb) = match self {
            Store::Project => return Ok(None),
            Store::Local(l) => {
                private_dir(&l.dir)?;
                Made::write(&l.dir, repo.sha256)?;
                (&l.dir, &l.odb)
            }
            Store::Remote(r) => {
                r.create(repo)?;
                (&r.dir, &r.odb)
            }
        };
        let mut writing = Writing::begin(dir)?;
        writing.held = repo.is_safe().then(|| odb.clone());
        Ok(Some(writing))
    }

    /// The configuration allows the store to be written to. (Asked before anything of a step is kept.)
    pub fn check_config(&self, repo: &Repo) -> Result<()> {
        match self {
            Store::Remote(r) => r.check(repo).map(|_| ()),
            _ => Ok(()),
        }
    }

    /// Write the commit of a snapshot taken on the project commit `base`.
    pub fn write_snapshot(&self, repo: &Repo, tree: &str, base: Option<&str>) -> Result<String> {
        const MSG: &str = "spruce snapshot";
        match self.odb() {
            None => repo.write_commit(tree, &base.map(String::from).into_iter().collect::<Vec<_>>(), MSG),
            // no parent: the project's history is not part of a journal kept elsewhere
            Some(odb) => {
                let base = base.map(|b| format!("\n\n{BASE}{b}")).unwrap_or_default();
                odb.commit(tree, &[], &repo.identity_string(), &format!("{MSG}{base}"))
            }
        }
    }

    /// Which store this is for what is held back (see `safe::hold`).
    pub fn target(&self) -> Target {
        self.odb().map_or(Target::Project, Odb::target)
    }

    /// Safe mode: what this thread holds back for a journal store goes there now. What is for the project's objects
    /// waits for the operation it is part of.
    pub fn release_held(&self) -> Result<()> {
        self.odb().map_or(Ok(()), Odb::release_held)
    }
}

/// In a snapshot's message: the project commit it was taken on (its name only).
pub(crate) const BASE: &str = "Spruce-Base: ";

/// The [`BASE`] of a snapshot commit's text.
pub(crate) fn base_line(commit: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(commit);
    text.lines()
        .find_map(|l| l.strip_prefix(BASE))
        .map(|c| c.trim().to_string())
        .filter(|c| matches!(c.len(), 40 | 64) && c.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Snapshots of one store, readable with git through [`reading`].
pub(crate) struct View {
    /// The objects folder that has them; `None`: the project's own.
    pub objects: Option<PathBuf>,
    _tmp: Option<TmpDir>,
}

impl View {
    /// The objects folder of a journal's git database.
    pub fn of(objects: PathBuf) -> View {
        View { objects: Some(objects), _tmp: None }
    }
}

/// `git` of the project, able to read the objects of `views` too. It must not be used to write objects.
pub(crate) fn reading(git: &Git, views: &[&View]) -> Git {
    let mut dirs: Vec<String> = vec![];
    for o in views.iter().filter_map(|v| v.objects.as_ref()) {
        // `:` separates the entries; one with special characters goes in quotes, as in C
        let p = o.to_string_lossy();
        let special = p.contains([':', '"', '\\', '\n']);
        let p = if special {
            format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
        } else {
            p.into_owned()
        };
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    if dirs.is_empty() {
        return git.clone();
    }
    dirs.extend(git.env_value(ALTERNATES).filter(|v| !v.is_empty()));
    git.with_env(ALTERNATES, &dirs.join(":"))
}

const ALTERNATES: &str = "GIT_ALTERNATE_OBJECT_DIRECTORIES";

/// The clone gets contents from its server when they are first needed (`git clone --filter`).
pub(crate) fn is_partial(repo: &Repo) -> bool {
    let list = repo.git.config_cached().unwrap_or_default();
    list.iter().any(|(k, v)| {
        let k = k.to_ascii_lowercase();
        k == "extensions.partialclone" || (k.starts_with("remote.") && k.ends_with(".promisor") && v != "false")
    })
}

/// An objects folder of a moment: git run through it reads the project's objects and writes none there.
pub(crate) struct Staging {
    tmp: TmpDir,
    also: Vec<PathBuf>,
}

impl Staging {
    pub fn new(repo: &Repo, also: Option<PathBuf>) -> Result<Staging> {
        let tmp = TmpDir::new(&base(repo).join("tmp"), "objects")?;
        let project = repo.git.env_value("GIT_OBJECT_DIRECTORY").filter(|v| !v.is_empty()).map(PathBuf::from);
        let project = project.map(|p| repo.root.join(p)).unwrap_or_else(|| repo.common_dir.join("objects"));
        Ok(Staging { tmp, also: std::iter::once(project).chain(also).collect() })
    }

    pub fn git(&self, git: &Git) -> Git {
        let views: Vec<View> = self.also.iter().map(|o| View { objects: Some(o.clone()), _tmp: None }).collect();
        reading(git, &views.iter().collect::<Vec<_>>()).with_env("GIT_OBJECT_DIRECTORY", &self.tmp.0.to_string_lossy())
    }
}

/// `<store>/made`: a token of the time the store was made, and the format of its ids.
struct Made {
    token: String,
    sha256: bool,
}

impl Made {
    fn read(dir: &Path) -> Option<Made> {
        let text = std::fs::read_to_string(dir.join("made")).ok()?;
        let (token, format) = text.trim_end().split_once(' ')?;
        Some(Made { token: token.to_string(), sha256: format == "sha256" })
    }

    /// The first writer's stays.
    fn write(dir: &Path, sha256: bool) -> Result<()> {
        if dir.join("made").is_file() {
            return Ok(());
        }
        let tmp = TmpDir::new(&dir.join("tmp"), "made")?;
        let f = tmp.0.join("made");
        let format = if sha256 { "sha256" } else { "sha1" };
        std::fs::write(&f, format!("{} {format}\n", crate::util::rand_hex(8)))?;
        match std::fs::hard_link(&f, dir.join("made")) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e.into()),
            _ => Ok(()),
        }
    }
}

// ---- ordinary files ----

/// One step of a session is a folder `<step>` with `event.json` and the attachments, made aside and renamed into
/// place: a writer that lost the race for a number finds the folder taken.
impl LocalStore {
    fn of(repo: &Repo) -> LocalStore {
        let l = LocalStore::at(base(repo).join("journal-local"), repo.sha256);
        LocalStore { odb: repo.guarded(l.odb), ..l }
    }

    pub fn at(dir: PathBuf, sha256: bool) -> LocalStore {
        LocalStore { odb: Odb::of_store(dir.clone(), true, sha256), dir }
    }

    /// The local store of the clone with this common git directory, when it has one.
    pub fn of_common(common_dir: &Path) -> Option<LocalStore> {
        let dir = common_dir.join("spruce/journal-local");
        let made = Made::read(&dir)?;
        Some(LocalStore::at(dir, made.sha256))
    }

    /// The project commit a snapshot was taken on.
    pub fn base_of(&self, snapshot: &str) -> Option<String> {
        base_line(&self.odb.read_plain("commit", snapshot)?)
    }

    fn session_dir(&self, session: &str) -> Option<PathBuf> {
        (!session.is_empty() && journal::sanitize_session(session) == session)
            .then(|| self.dir.join("sessions").join(session))
    }

    pub fn steps(&self, session: &str) -> Vec<u64> {
        let Some(rd) = self.session_dir(session).and_then(|d| std::fs::read_dir(d).ok()) else { return vec![] };
        let mut v: Vec<u64> = rd.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
        v.sort_unstable();
        v
    }

    pub fn last(&self, session: &str) -> Option<u64> {
        self.steps(session).last().copied()
    }

    pub fn step_dir(&self, session: &str, seq: u64) -> PathBuf {
        self.dir.join("sessions").join(session).join(format!("{seq:08}"))
    }

    /// (a name for the step: the id git would give its event, the event).
    fn read(&self, session: &str, seq: u64) -> Option<(String, Event)> {
        let b = std::fs::read(self.step_dir(session, seq).join("event.json")).ok()?;
        Some((self.odb.id("blob", &b), serde_json::from_slice(&b).ok()?))
    }

    pub fn tip(&self, session: &str) -> Option<Event> {
        self.read(session, self.last(session)?).map(|(_, e)| e)
    }

    /// Names of the sessions with a step.
    pub fn names(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(self.dir.join("sessions")) else { return vec![] };
        rd.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|s| self.last(s).is_some()).collect()
    }

    pub fn sessions(&self) -> Result<Vec<(String, Event)>> {
        let names = self.names().into_iter();
        let mut all: Vec<(String, Event)> = names.filter_map(|s| self.tip(&s).map(|t| (s, t))).collect();
        all.sort_by(|a, b| b.1.time.cmp(&a.1.time).then_with(|| a.0.cmp(&b.0)));
        Ok(all)
    }

    /// Every step of a session. A step never changes: a long-lived reader reads only the new ones.
    pub fn events(&self, session: &str) -> Result<Events> {
        type Cache = BTreeMap<(PathBuf, String), Events>;
        static CACHE: std::sync::OnceLock<std::sync::Mutex<Cache>> = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        let steps = self.steps(session);
        let key = (self.dir.clone(), session.to_string());
        let known = cache.lock().ok().and_then(|c| c.get(&key).cloned()).filter(|k| {
            // the same journal as before: its last step is still what it was
            k.len() <= steps.len()
                && k.iter().zip(&steps).all(|((_, e), s)| e.seq == *s)
                && k.last().is_some_and(|(id, e)| self.read(session, e.seq).is_some_and(|(now, _)| now == *id))
        });
        let mut evs = known.map(|k| k.as_ref().clone()).unwrap_or_default();
        for s in &steps[evs.len()..] {
            if let Some((id, e)) = self.read(session, *s) {
                crate::util::check_format("journal event", &id, e.format, journal::FORMAT)?;
                evs.push((id, e));
            }
        }
        let evs = Arc::new(evs);
        if evs.len() == steps.len()
            && let Ok(mut c) = cache.lock()
        {
            if c.len() >= 512 {
                c.clear();
            }
            c.insert(key, evs.clone());
        }
        Ok(evs)
    }

    /// Add step `ev.seq`; `false`: another writer has that number already (or the session was pruned meanwhile).
    pub fn add(&self, ev: &Event, attached: &[(String, Vec<u8>)]) -> Result<bool> {
        let text = serde_json::to_string_pretty(ev)?;
        for bytes in std::iter::once(text.as_bytes()).chain(attached.iter().map(|(_, b)| b.as_slice())) {
            self.odb.check("blob", bytes)?;
        }
        let dir = self.dir.join("sessions").join(&ev.session);
        if ev.seq == 1 {
            std::fs::create_dir_all(&dir)?;
        }
        let tmp = TmpDir::new(&self.dir.join("tmp"), "step")?;
        crate::git::write_new(&tmp.0.join("event.json"), text.as_bytes())?;
        for (name, bytes) in attached {
            crate::git::write_new(&tmp.0.join(name), bytes)?;
        }
        // the step names them
        self.odb.release_held()?;
        crate::journal_spool::fault("ref")?;
        match std::fs::rename(&tmp.0, self.step_dir(&ev.session, ev.seq)) {
            Ok(()) => Ok(true),
            Err(_) if self.last(&ev.session) != Some(ev.seq - 1) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Add a step that is ready in the folder `made` (inside this store), after step `last`; `false`: the session is
    /// not where it was, or has that step already.
    pub fn add_made(&self, session: &str, seq: u64, last: Option<u64>, made: &TmpDir) -> Result<bool> {
        if self.last(session) != last {
            return Ok(false);
        }
        if last.is_none() {
            std::fs::create_dir_all(self.dir.join("sessions").join(session))?;
        }
        match std::fs::rename(&made.0, self.step_dir(session, seq)) {
            Ok(()) => Ok(true),
            Err(_) if self.last(session) != last => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// The names of the contents and folders of its snapshots, in parts.
    pub fn each_content(&self, folders: bool, f: &mut dyn FnMut(String) -> Result<()>) -> Result<()> {
        for kind in if folders { &["files", "trees"][..] } else { &["files"] } {
            for sub in std::fs::read_dir(self.dir.join(kind)).into_iter().flatten().flatten() {
                let head = sub.file_name().to_string_lossy().into_owned();
                for file in std::fs::read_dir(sub.path()).into_iter().flatten().flatten() {
                    let id = format!("{head}{}", file.file_name().to_string_lossy());
                    if matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                        f(id)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The tree and the parents of a snapshot.
    pub fn snapshot(&self, id: &str) -> Option<(String, Vec<String>)> {
        let text = String::from_utf8(self.odb.read_plain("commit", id)?).ok()?;
        let head = text.split("\n\n").next()?;
        let of = |k: &str| head.lines().filter_map(|l| l.strip_prefix(k)).map(String::from).collect::<Vec<_>>();
        Some((of("tree ").into_iter().next()?, of("parent ")))
    }

    fn entries(&self, tree: &str) -> Option<Vec<TreeEntry>> {
        parse_tree(&self.odb.read_plain("tree", tree)?, tree.len() / 2)
    }

    pub(crate) fn file_at(&self, snapshot: &str, path: &str) -> Option<Vec<u8>> {
        let mut at = self.snapshot(snapshot)?.0;
        let mut parts = path.split('/').peekable();
        while let Some(name) = parts.next() {
            let e = self.entries(&at)?.into_iter().find(|e| e.name == name.as_bytes())?;
            match (parts.peek(), e.mode.as_str()) {
                (Some(_), "40000") => at = e.id,
                (None, m) if m != "40000" && m != GITLINK => return self.odb.read_plain("blob", &e.id),
                _ => return None,
            }
        }
        None
    }

    /// An objects folder of a moment with the folders of these snapshots and no file contents: enough to say which
    /// paths differ.
    pub fn materialize_trees(&self, snapshots: &[&str]) -> Result<View> {
        let tmp = TmpDir::new(&self.dir.join("tmp"), "view")?;
        let to = Odb::of_store(tmp.0.clone(), false, Made::read(&self.dir).is_some_and(|m| m.sha256));
        let mut done: HashSet<String> = HashSet::new();
        for s in snapshots {
            let Some((tree, _)) = self.snapshot(s) else { continue };
            to.write("commit", &self.odb.read_plain("commit", s).unwrap_or_default())?;
            let mut todo = vec![tree];
            while let Some(t) = todo.pop() {
                if let Some(data) = self.odb.read_plain("tree", &t).filter(|_| done.insert(t.clone())) {
                    to.write("tree", &data)?;
                    let of = parse_tree(&data, t.len() / 2).unwrap_or_default();
                    todo.extend(of.into_iter().filter(|e| e.mode == "40000").map(|e| e.id));
                }
            }
        }
        Ok(View { objects: Some(tmp.0.clone()), _tmp: Some(tmp) })
    }

    /// An objects folder of a moment outside the project's, with these snapshots; and the ones that are not complete.
    /// Files the project has as git objects too are read from there.
    pub fn materialize(
        &self,
        common_dir: &Path,
        sha256: bool,
        partial: bool,
        snapshots: &[&str],
    ) -> Result<(View, Vec<String>)> {
        let tmp = TmpDir::new(&self.dir.join("tmp"), "view")?;
        let to = Odb::of_store(tmp.0.clone(), false, sha256);
        let have = Odb::of_store(common_dir.join("objects"), false, sha256);
        let mut done: HashSet<String> = HashSet::new();
        let mut lost = vec![];
        for s in snapshots {
            let whole = match self.snapshot(s) {
                Some((tree, _)) => {
                    to.write("commit", &self.odb.read_plain("commit", s).unwrap_or_default())?;
                    self.copy_tree(&tree, &to, &have, &mut done)?
                }
                None => false,
            };
            // in a partial clone, git asks the project's server for what neither has when it is needed
            if !whole && !(partial && self.snapshot(s).is_some()) {
                lost.push(s.to_string());
            }
        }
        Ok((View { objects: Some(tmp.0.clone()), _tmp: Some(tmp) }, lost))
    }

    fn copy_tree(&self, id: &str, to: &Odb, have: &Odb, done: &mut HashSet<String>) -> Result<bool> {
        let mut whole = true;
        // (not by recursion: how deep the folders go is not ours to say)
        let mut todo = vec![id.to_string()];
        while let Some(id) = todo.pop() {
            if !done.insert(id.clone()) {
                continue;
            }
            let data = self.odb.read_plain("tree", &id);
            let Some((data, entries)) = data.and_then(|d| parse_tree(&d, id.len() / 2).map(|e| (d, e))) else {
                whole = false;
                continue;
            };
            to.write("tree", &data)?;
            for e in entries {
                match e.mode.as_str() {
                    "40000" => todo.push(e.id),
                    GITLINK => {}
                    _ if !done.insert(e.id.clone()) || have.has("blob", &e.id) => {}
                    _ => match self.odb.read_plain("blob", &e.id) {
                        Some(b) => to.write("blob", &b).map(|_| ())?,
                        None => whole = false,
                    },
                }
            }
        }
        Ok(whole)
    }

    /// Alone in the store: nobody writes to it while the value lives.
    pub fn alone(&self) -> Result<Pruning> {
        Pruning::begin(&self.dir)
    }

    /// Take the sessions whose last step is still the one judged out of sight, at once and each as a whole. Their files
    /// go with [`LocalStore::clear`].
    pub fn take(&self, _alone: &Pruning, sessions: &[(String, u64)]) -> Result<Taken> {
        let mut out = Taken { gone: vec![false; sessions.len()], left: vec![] };
        let mut go = vec![];
        for (i, (s, seq)) in sessions.iter().enumerate() {
            if let Some(d) = self.session_dir(s).filter(|_| self.last(s) == Some(*seq)) {
                go.push((i, d));
            }
        }
        if !go.is_empty() {
            let trash = new_tmp(&self.dir.join("tmp"), PRUNED)?;
            out.left = patiently(go.clone(), |(i, d), left| match std::fs::rename(d, trash.join(i.to_string())) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => left.push(Left::new(d, e)),
                _ => {}
            });
            for (i, d) in go {
                out.gone[i] = !out.left.iter().any(|l| l.path == d);
            }
        }
        Ok(out)
    }

    /// Delete what [`LocalStore::take`] took, what an earlier prune left, and every file no session left needs; returns
    /// what could not be deleted.
    pub fn clear(&self, repo: &Repo, _alone: &Pruning) -> Vec<Left> {
        let mut left = erase(abandoned(&self.dir.join("tmp"), true));
        left.extend(erase(abandoned(&base(repo).join("tmp"), false)));
        let indexes = forget_indexes(repo, LOCAL);
        if !indexes.is_empty() {
            // the next snapshot trusts an index that stays: what it names has to stay too
            left.extend(indexes);
            left.push(Left::new(&self.dir, "contents not looked through while a snapshot index names them"));
            return left;
        }
        let waiting = Spool::of(repo, &Store::Local(self.clone())).snapshots();
        match waiting.and_then(|w| self.sweep(w)) {
            Ok(more) => left.extend(more),
            Err(e) => left.push(Left::new(&self.dir, e)),
        }
        left
    }

    /// The contents these snapshots need, by id, with their kind.
    pub fn reached(&self, mut todo: Vec<String>) -> HashMap<String, &'static str> {
        let mut used: HashMap<String, &'static str> = HashMap::new();
        while let Some(c) = todo.pop() {
            if used.insert(c.clone(), "commit").is_none()
                && let Some((tree, parents)) = self.snapshot(&c)
            {
                todo.extend(parents);
                let mut trees = vec![tree];
                while let Some(t) = trees.pop() {
                    if used.insert(t.clone(), "tree").is_some() {
                        continue;
                    }
                    for e in self.entries(&t).unwrap_or_default() {
                        if e.mode == "40000" {
                            trees.push(e.id);
                        } else {
                            used.insert(e.id, "blob");
                        }
                    }
                }
            }
        }
        used
    }

    /// Bytes on disk of one of the contents.
    pub fn content_bytes(&self, kind: &str, id: &str) -> u64 {
        std::fs::metadata(self.odb.plain_path(kind, id)).map_or(0, |m| m.len())
    }

    /// Bytes on disk of a session's steps, without the contents of its snapshots.
    pub fn steps_bytes(&self, session: &str) -> u64 {
        self.session_dir(session).map_or(0, |d| bytes_under(&d))
    }

    /// Delete the contents no session needs; returns what could not be deleted. An error: what is needed cannot be
    /// told, and everything stays.
    fn sweep(&self, waiting: Vec<String>) -> Result<Vec<Left>> {
        // (steps that wait need theirs too)
        let mut todo = waiting;
        for s in self.names() {
            let evs = self.events(&s)?;
            if evs.len() != self.steps(&s).len() {
                let why = format!("contents not looked through: session {s} has steps that cannot be read");
                return Err(Error::new(INTEGRITY, "unreadable_steps", why));
            }
            todo.extend(evs.iter().filter_map(|(_, e)| e.snapshot.clone()));
        }
        let used = self.reached(todo);
        let (mut left, mut subs, mut unused) = (vec![], vec![], vec![]);
        for kind in ["files", "trees", "snapshots"] {
            subs.extend(entries_of(&self.dir.join(kind), &mut left).into_iter().filter(|p| p.is_dir()));
        }
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for sub in &subs {
            let head = name(sub);
            let files = entries_of(sub, &mut left).into_iter();
            unused.extend(files.filter(|f| !used.contains_key(&format!("{head}{}", name(f)))));
        }
        left.extend(erase(unused));
        for sub in subs {
            let _ = std::fs::remove_dir(sub); // when empty
        }
        Ok(left)
    }

    /// Bytes on disk.
    pub fn size(&self) -> u64 {
        bytes_under(&self.dir)
    }
}

/// Bytes of the files in a folder, without a queue in it: what waits is not in the journal.
fn bytes_under(p: &Path) -> u64 {
    let all = std::fs::read_dir(p).into_iter().flatten().flatten();
    all.map(|e| match e.metadata() {
        Ok(_) if e.file_name() == SPOOL => 0,
        Ok(m) if m.is_dir() => bytes_under(&e.path()),
        Ok(m) => m.len(),
        Err(_) => 0,
    })
    .sum()
}

pub(crate) const GITLINK: &str = "160000";

pub(crate) struct TreeEntry {
    pub mode: String,
    pub name: Vec<u8>,
    pub id: String,
}

/// The entries of a git tree object (`width`: bytes of an id).
pub(crate) fn parse_tree(mut data: &[u8], width: usize) -> Option<Vec<TreeEntry>> {
    let mut out = vec![];
    while !data.is_empty() {
        let sp = data.iter().position(|&b| b == b' ')?;
        let nul = data.iter().position(|&b| b == 0)?;
        let id = data.get(nul + 1..nul + 1 + width)?;
        out.push(TreeEntry {
            mode: std::str::from_utf8(&data[..sp]).ok()?.to_string(),
            name: data.get(sp + 1..nul)?.to_vec(),
            id: id.iter().map(|b| format!("{b:02x}")).collect(),
        });
        data = &data[nul + 1 + width..];
    }
    Some(out)
}

// ---- a git database of its own ----

impl RemoteStore {
    fn new(repo: &Repo, id: String, dir: PathBuf, key: String, dest: Option<Dest>) -> RemoteStore {
        let odb = repo.guarded(Odb::of_store(dir.join("objects"), false, repo.sha256));
        RemoteStore { id, repo: repo.journal_repo(&dir, &odb), dir, dest, key, odb }
    }

    fn tip(&self, session: &str) -> Result<Option<(String, Event)>> {
        let name = journal::jref(session);
        let from_files = || -> Option<Option<(String, Vec<u8>)>> {
            let f = Files::new(&self.dir, &self.dir, self.repo.git.envs()).filter(|_| !self.repo.sha256)?;
            let Some(tip) = f.ref_id(&name)? else { return Some(None) };
            let blob = f.tree_blob(&f.commit_tree(&tip)?, "event.json")??;
            let bytes = f.object(&blob, "blob")?;
            Some(Some((tip, bytes)))
        };
        let found = match from_files() {
            Some(f) => f,
            None => {
                let mut got = self.repo.git.read_many_ids(&[name.clone(), format!("{name}:event.json")])?.into_iter();
                match (got.next().flatten(), got.next().flatten()) {
                    (Some((id, _)), Some((_, bytes))) => Some((id, bytes)),
                    _ => None,
                }
            }
        };
        Ok(match found {
            Some((id, bytes)) => Some((id, serde_json::from_slice(&bytes)?)),
            None => None,
        })
    }

    fn add(&self, repo: &Repo, ev: &Event, attached: &[(String, Vec<u8>)], tip: Option<&str>) -> Result<bool> {
        let mut entries =
            vec![("event.json".to_string(), self.odb.blob(serde_json::to_string_pretty(ev)?.as_bytes())?)];
        for (name, bytes) in attached {
            entries.push((name.clone(), self.odb.blob(bytes)?));
        }
        let tree = self.odb.tree(&entries)?;
        let parents: Vec<String> = tip.map(String::from).into_iter().chain(ev.snapshot.clone()).collect();
        let msg = format!("{}: {}", ev.kind, ev.summary);
        let c = self.odb.commit(&tree, &parents, &repo.identity_string(), &msg)?;
        crate::journal_spool::fault("ref")?;
        let files = Files::new(&self.dir, &self.dir, self.repo.git.envs()).filter(|_| !self.repo.sha256);
        match journal::update_ref(&self.repo, files.as_ref(), &journal::jref(&ev.session), &c, tip) {
            Ok(()) => Ok(true),
            // not a race: something else is wrong
            Err(e) if self.tip(&ev.session)?.map(|(id, _)| id).as_deref() == tip => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// The outcome of an exchange, for `spruce journal sources`: hooks and late flushes have nobody to tell.
    pub fn note_sync(&self, what: &str, error: Option<&str>) {
        let file = self.dir.join(format!("{what}-error"));
        let _ = match error {
            Some(e) => std::fs::write(&file, e),
            None if file.exists() => std::fs::remove_file(&file),
            None => return,
        };
    }

    fn sync_error(&self) -> Option<String> {
        let read = |what: &str| std::fs::read_to_string(self.dir.join(format!("{what}-error"))).ok();
        let all: Vec<String> = ["push", "fetch"].iter().filter_map(|w| read(w)).collect();
        (!all.is_empty()).then(|| all.join("; "))
    }

    pub fn exists(&self) -> bool {
        self.dir.join("HEAD").is_file()
    }

    /// The configured destination may be written to; `true`: the store is there already.
    fn check(&self, repo: &Repo) -> Result<bool> {
        if self.exists() {
            let of = std::fs::read_to_string(self.dir.join("destination")).unwrap_or_default();
            if of.trim_end() != self.key {
                return Err(Error::new(
                    USAGE,
                    "journal_remote_substituted",
                    format!("the journal store {} belongs to another destination", self.dir.display()),
                ));
            }
            return Ok(true);
        }
        if let Some(d) = &self.dest {
            dest::check_aliases(repo, d)?;
        }
        Ok(false)
    }

    /// Make the store when it is not there yet: whole or not at all.
    pub fn create(&self, repo: &Repo) -> Result<()> {
        if self.check(repo)? {
            return Ok(());
        }
        let parent = base(repo).join("journal-remotes");
        private_dir(&parent)?;
        let tmp = TmpDir::new(&base(repo).join("tmp"), "store")?;
        let format = if repo.sha256 { "--object-format=sha256" } else { "--object-format=sha1" };
        let g = Git::with_envs(&tmp.0, repo.git.envs().to_vec())
            .only_in(&tmp.0)
            .with_env("GIT_DEFAULT_REF_FORMAT", "files");
        g.run(&["init", "-q", "--bare", "--template=", format])?;
        // no hook of the person's runs on journals; what a prune drops is dropped by the prune, not by a background
        // gc that knows nothing of the snapshot indexes
        g.run(&["config", "core.hooksPath", "/dev/null"])?;
        g.run(&["config", "gc.pruneExpire", "never"])?;
        std::fs::write(tmp.0.join("destination"), format!("{}\n", self.key))?;
        Made::write(&tmp.0, repo.sha256)?;
        // steps may wait there already, with the notes on lost ones: the store takes them in
        match std::fs::rename(&tmp.0, &self.dir).or_else(|e| match self.dir.join(SPOOL).is_dir() {
            true => self.fill(&tmp.0),
            false => Err(e),
        }) {
            Ok(()) => private_dir(&self.dir),
            Err(_) if self.exists() => self.create(repo), // another process made it
            Err(e) => Err(e.into()),
        }
    }

    /// Move a new store into its folder, which has the queue already: `HEAD` last, with it the store is there.
    fn fill(&self, made: &Path) -> std::io::Result<()> {
        let turn = std::fs::File::create(self.dir.join(SPOOL).join("create.lock"))?;
        let start = Instant::now();
        while let Ok(false) = crate::safe::hold::lock_now(&turn) {
            if start.elapsed() > PATIENCE {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.exists() {
            return Ok(()); // another process made it
        }
        let parts = std::fs::read_dir(made)?.map(|e| e.map(|e| e.file_name()));
        let mut parts = parts.collect::<std::io::Result<Vec<_>>>()?;
        parts.sort_by_key(|n| n == "HEAD");
        for name in parts {
            let to = self.dir.join(&name);
            // left by one that was stopped half way
            if to.is_dir() {
                std::fs::remove_dir_all(&to)?;
            }
            std::fs::rename(made.join(&name), &to)?;
        }
        Ok(())
    }

    /// Drop the objects no journal needs any more, after a prune; returns what could not be deleted.
    pub fn sweep(&self, repo: &Repo) -> Result<Vec<Left>> {
        let _alone = Pruning::begin(&self.dir)?;
        let mut left = erase(abandoned(&base(repo).join("tmp"), false));
        let indexes = forget_indexes(repo, &self.id);
        if !indexes.is_empty() {
            left.extend(indexes);
            left.push(Left::new(&self.dir, "contents not looked through while a snapshot index names them"));
            return Ok(left);
        }
        // the snapshots of steps that wait get a ref: git deletes what has none
        let me =
            Store::Remote(Arc::new(RemoteStore::new(repo, self.id.clone(), self.dir.clone(), self.key.clone(), None)));
        if let Err(e) = Spool::of(repo, &me).pin_all(&self.repo) {
            left.push(Left::new(&self.dir, format!("contents not looked through: {}", e.message)));
            return Ok(left);
        }
        let start = Instant::now();
        loop {
            // (it only drops objects); a pack the user's configuration would keep whole may hold a pruned journal
            let gc = ["-c", "gc.pruneExpire=now", "-c", "gc.bigPackThreshold=0", "gc", "--quiet", "--prune=now"];
            let done = self.repo.git.vetted().run(&gc);
            // git only warns about a file it cannot delete, and says it succeeded
            let still = self.unneeded()?;
            if still.is_empty() {
                return done.map(|_| left);
            }
            if start.elapsed() > ERASE_PATIENCE {
                let why = done.err().map_or("git gc could not delete it".to_string(), |e| e.message.clone());
                left.extend(still.iter().map(|p| Left::new(p, &why)));
                return Ok(left);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The files with objects no ref needs: loose ones, and the folder of the packs when a pack has some.
    fn unneeded(&self) -> Result<Vec<PathBuf>> {
        let git = &self.repo.git;
        let needed = git.run(&["rev-list", "--objects", "--no-object-names", "--all", "--reflog"])?;
        let needed: HashSet<&str> = needed.lines().collect();
        let all = git.run(&["cat-file", "--batch-all-objects", "--unordered", "--batch-check=%(objectname)"])?;
        let objects = self.dir.join("objects");
        let files = all.lines().filter(|id| !needed.contains(id)).map(|id| {
            let loose = objects.join(&id[..2]).join(&id[2..]);
            if loose.exists() { loose } else { objects.join("pack") }
        });
        Ok(files.collect::<BTreeSet<_>>().into_iter().collect())
    }
}

/// The private snapshot indexes of a source, in every worktree: their entries say "this content is in the store".
/// Returns the ones that could not be deleted.
fn forget_indexes(repo: &Repo, source: &str) -> Vec<Left> {
    let mut dirs = vec![repo.common_dir.clone()];
    dirs.extend(std::fs::read_dir(repo.common_dir.join("worktrees")).into_iter().flatten().flatten().map(|e| e.path()));
    let start = format!("snapshot-{source}-");
    let all = dirs.iter().filter_map(|d| std::fs::read_dir(d.join("spruce")).ok()).flatten().flatten();
    erase(all.filter(|f| f.file_name().to_string_lossy().starts_with(&start)).map(|f| f.path()).collect())
}

// ---- deleting for good ----

/// How long a prune tries again to delete what does not go (a file added to a folder or held meanwhile).
const ERASE_PATIENCE: Duration = Duration::from_secs(2);

/// A file or folder a prune had to delete and could not.
#[derive(Clone, Debug)]
pub(crate) struct Left {
    pub path: PathBuf,
    pub why: String,
}

impl Left {
    pub fn new(path: &Path, why: impl ToString) -> Left {
        Left { path: path.to_path_buf(), why: why.to_string() }
    }
}

/// What became of the sessions of [`LocalStore::take`].
pub(crate) struct Taken {
    /// Which of them are gone; the others were not as judged any more, or are among `left`.
    pub gone: Vec<bool>,
    pub left: Vec<Left>,
}

/// Do `f` for each of `todo`, and again for those it could not do, for [`ERASE_PATIENCE`]; returns what `f` said of
/// them the last time.
fn patiently<T>(mut todo: Vec<T>, mut f: impl FnMut(&T, &mut Vec<Left>)) -> Vec<Left> {
    let start = Instant::now();
    let mut pause = Duration::from_millis(5);
    loop {
        let mut left = vec![];
        todo.retain(|t| {
            let before = left.len();
            f(t, &mut left);
            left.len() > before
        });
        if left.is_empty() || start.elapsed() > ERASE_PATIENCE {
            return left;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(200));
    }
}

/// Delete these files and folders with all they hold; returns what is still there.
pub(crate) fn erase(paths: Vec<PathBuf>) -> Vec<Left> {
    patiently(paths, |p, left| erase_once(p, left))
}

fn erase_once(path: &Path, left: &mut Vec<Left>) {
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let done = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {
            let before = left.len();
            // as much as goes, also when one file does not
            for e in entries_of(path, left) {
                erase_once(&e, left);
            }
            if left.len() > before {
                return;
            }
            std::fs::remove_dir(path)
        }
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    if let Err(e) = done.or_else(|e| if gone(&e) { Ok(()) } else { Err(e) }) {
        left.push(Left::new(path, e));
    }
}

/// The paths in a folder (none when it is not there); a folder that cannot be read is `left`.
fn entries_of(dir: &Path, left: &mut Vec<Left>) -> Vec<PathBuf> {
    match std::fs::read_dir(dir).and_then(|rd| rd.map(|e| e.map(|e| e.path())).collect()) {
        Ok(all) => all,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => {
            left.push(Left::new(dir, e));
            vec![]
        }
    }
}

/// The start of the name of a folder with sessions a prune took out of a store.
const PRUNED: &str = "pruned";

/// Folders in `tmp` nobody works with: those of earlier prunes (`alone`: this process has the lock every prune takes),
/// and old ones whose process is gone.
fn abandoned(tmp: &Path, alone: bool) -> Vec<PathBuf> {
    let all = std::fs::read_dir(tmp).into_iter().flatten().flatten();
    all.filter(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = || e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        (alone && name.starts_with(&format!("{PRUNED}-")))
            || (old().is_some_and(|a| a > STALE) && maker(&name).is_some_and(|pid| !crate::ops::throwaway::alive(pid)))
    })
    .map(|e| e.path())
    .collect()
}

/// The process that made a folder of [`new_tmp`].
fn maker(name: &str) -> Option<u32> {
    name.split('-').nth(1)?.parse().ok()
}

/// `<common git dir>/spruce/prune-unfinished-<source>`: a prune of the source began and did not finish (it was stopped,
/// or could not delete something). Its lines are the sessions it took.
fn unfinished_file(repo: &Repo, source: &str) -> PathBuf {
    base(repo).join(format!("prune-unfinished-{source}"))
}

impl Store {
    /// The sessions of an earlier prune that did not finish (`None`: there is none).
    pub fn unfinished(&self, repo: &Repo) -> Option<Vec<String>> {
        if let Ok(text) = std::fs::read_to_string(unfinished_file(repo, self.id())) {
            return Some(text.lines().map(String::from).collect());
        }
        // left by a version that made no note
        let Store::Local(l) = self else { return None };
        let start = format!("{PRUNED}-");
        let mut tmp = std::fs::read_dir(l.dir.join("tmp")).into_iter().flatten().flatten();
        tmp.any(|e| e.file_name().to_string_lossy().starts_with(&start)).then(Vec::new)
    }

    /// The step stored in `path` is of a session a prune took, and that prune did not get to it: it was stored before
    /// the prune began.
    pub fn pruned_after(&self, repo: &Repo, session: &str, path: &Path) -> bool {
        let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let Some(began) = time(&unfinished_file(repo, self.id())) else { return false };
        time(path).is_some_and(|t| t <= began)
            && self.unfinished(repo).is_some_and(|all| all.iter().any(|s| s == session))
            && !self.has(repo, session)
    }

    /// Before the first deletion of a prune: what a next one has to finish if this one does not. The caller lets nobody
    /// accept or publish a step meanwhile, and none of `sessions` has one that waits.
    ///
    /// A step that waits is dropped when it is older than the note ([`Store::pruned_after`]). So a session an earlier
    /// prune took is not written down again when it has newer steps: they are a session of their own.
    pub fn prune_begins(&self, repo: &Repo, sessions: &[&str]) -> Result<()> {
        let file = unfinished_file(repo, self.id());
        let mut lines: Vec<String> = vec![];
        if let Some(old) = self.unfinished(repo) {
            let spool = Spool::of(repo, self);
            for s in old.into_iter().filter(|s| !sessions.contains(&s.as_str()) && !self.has(repo, s)) {
                let waiting = spool.entries(Some(&s))?;
                if waiting.iter().all(|e| self.pruned_after(repo, &s, &spool.pending().join(&e.name))) {
                    lines.push(s);
                }
            }
        }
        lines.extend(sessions.iter().map(|s| s.to_string()));
        std::fs::create_dir_all(base(repo))?;
        journal::write_atomic(&file, lines.iter().map(|s| format!("{s}\n")).collect::<String>().as_bytes())?;
        // the clock of a file system goes in steps: what is stored a moment from now is not as old as this
        let began = std::time::SystemTime::now() - Duration::from_millis(20);
        Ok(std::fs::File::options().write(true).open(&file)?.set_modified(began)?)
    }

    /// Everything is deleted.
    pub fn prune_ends(&self, repo: &Repo) {
        // (when the note stays, the next prune looks again and finds nothing)
        let _ = std::fs::remove_file(unfinished_file(repo, self.id()));
    }
}

// ---- contents from the project into a store ----

/// Copy `tree` and all it holds from the repository `from` reads into `to`, what `to` lacks only; the tree itself
/// last, so that a tree that is there is there with everything. `skip`: contents this clone lacks are left out and
/// not fetched.
pub(crate) fn import_tree(from: &Git, tree: &str, to: &Odb, skip: bool) -> Result<()> {
    let from = if skip { from.with_env("GIT_NO_LAZY_FETCH", "1") } else { from.clone() };
    if to.has("tree", tree) {
        return Ok(());
    }
    let out = from.run_bytes(&["ls-tree", "-r", "-t", "-z", "--full-tree", tree], None)?;
    let (mut blobs, mut trees, mut seen) = (vec![], vec![], HashSet::new());
    for l in out.split(|&b| b == 0).filter(|l| !l.is_empty()) {
        // `<mode> <type> <id>\t<path>`
        let head = String::from_utf8_lossy(l.split(|&b| b == b'\t').next().unwrap_or_default()).into_owned();
        let f: Vec<&str> = head.split(' ').collect();
        let [_, kind, id] = f[..] else { continue };
        if kind == "commit" || !seen.insert(id.to_string()) || to.has(kind, id) {
            continue;
        }
        if kind == "tree" { trees.push(id.to_string()) } else { blobs.push(id.to_string()) }
    }
    trees.reverse(); // a folder is listed before what is in it
    trees.push(tree.to_string());
    for (kind, ids) in [("blob", blobs), ("tree", trees)] {
        for part in ids.chunks(200) {
            for (id, data) in part.iter().zip(from.read_many(part)?) {
                if data.is_none() && skip && kind == "blob" {
                    continue;
                }
                let data = data.ok_or_else(|| {
                    Error::new(INTEGRITY, "missing_object", format!("object {id} of the snapshot is not in this clone"))
                })?;
                if to.write(kind, &data)? != *id {
                    return Err(Error::new(GENERAL, "git", format!("object {id} was read wrong")));
                }
            }
        }
    }
    Ok(())
}

/// Put a snapshot's tree into the project's objects: only when the user makes a branch of it.
pub(crate) fn tree_into_project(repo: &Repo, view: &View, tree: &str) -> Result<()> {
    if view.objects.is_none() {
        return Ok(());
    }
    let from = reading(&repo.git, &[view]);
    // all of it, before the first object
    repo.check_tree_in(&from, tree, "start")?;
    let to = repo.guarded(Odb::of_project(repo.common_dir.join("objects"), repo.sha256));
    import_tree(&from, tree, &to, is_partial(repo))
}

/// A git that also reads the snapshot `id`, when a store beside the project's has it.
pub fn git_with_snapshot(repo: &Repo, id: &str) -> Option<SnapshotGit> {
    let store = others(repo).into_iter().find(|s| s.odb().is_some_and(|o| o.has("commit", id)))?;
    let view = store.view(repo, &[id]).ok()?;
    Some(SnapshotGit { git: reading(&repo.git, &[&view]), _view: view })
}

/// See [`git_with_snapshot`]; the objects may go away with the value.
pub struct SnapshotGit {
    pub git: Git,
    _view: View,
}

/// A folder only its owner can look into (journals are private).
pub(crate) fn private_dir(d: &Path) -> Result<()> {
    std::fs::create_dir_all(d)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(d)?.permissions();
        if m.mode() & 0o077 != 0 {
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// A folder that goes away with the value.
pub(crate) struct TmpDir(pub PathBuf);

impl TmpDir {
    pub fn new(parent: &Path, what: &str) -> Result<TmpDir> {
        new_tmp(parent, what).map(TmpDir)
    }
}

/// A new folder `<what>-<pid>-...` in `parent`; it stays until someone deletes it.
fn new_tmp(parent: &Path, what: &str) -> Result<PathBuf> {
    private_dir(parent)?;
    // what a killed process left
    for e in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if old.is_some_and(|a| a > Duration::from_secs(24 * 3600))
            && maker(&e.file_name().to_string_lossy()).is_none_or(|pid| !crate::ops::throwaway::alive(pid))
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = parent.join(format!("{what}-{}-{n}-{}", std::process::id(), crate::util::rand_hex(6)));
    std::fs::create_dir(&d)?;
    Ok(d)
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How long a writer waits for a prune, and a prune for the writers.
const PATIENCE: Duration = Duration::from_secs(30);
/// A mark this old whose process is gone was left behind.
const STALE: Duration = Duration::from_secs(600);

/// `path` was left by a process that is gone (its pid is in it).
fn left_behind(path: &Path) -> bool {
    let age = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    age.is_some_and(|a| a > STALE)
        && std::fs::read_to_string(path)
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .is_none_or(|pid| !crate::ops::throwaway::alive(pid))
}

/// What the lock of a prune ends with when the kernel holds it as well: it lets go when the process is gone.
const HELD: &str = " held";

/// Remove the lock of a prune that is gone. `false`: it may still run.
///
/// Whoever removes it has the kernel's lock on that very file, so nobody removes the lock of the prune that came next.
fn remove_left_lock(lock: &Path) -> bool {
    let known = || -> Option<bool> {
        let mut f = std::fs::File::options().read(true).write(true).open(lock).ok()?;
        let mut text = String::new();
        std::io::Read::read_to_string(&mut f, &mut text).ok()?;
        if !text.ends_with(HELD) || !cfg!(unix) {
            return None;
        }
        if !crate::safe::hold::lock_now(&f).ok()? {
            return Some(false);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let (mine, there) = (f.metadata().ok()?, std::fs::metadata(lock).ok()?);
            if (mine.dev(), mine.ino()) == (there.dev(), there.ino()) {
                let _ = std::fs::remove_file(lock);
            }
        }
        Some(true)
    };
    match known() {
        Some(gone) => gone,
        // of another version, or of a file system without locks: by its age and its pid
        None => left_behind(lock) && std::fs::remove_file(lock).is_ok(),
    }
}

/// Someone is writing to a store: any number of them at once, but not during a prune, which deletes the contents no
/// session names (a writer's own are not named yet).
pub(crate) struct Writing {
    mark: PathBuf,
    /// Safe mode: the store whose contents this thread may hold back; what is left of them goes away with the mark.
    held: Option<Odb>,
}

impl Writing {
    /// `dir`: the store's folder.
    pub fn begin(dir: &Path) -> Result<Writing> {
        let marks = dir.join("writers");
        std::fs::create_dir_all(&marks)?;
        let mark = marks.join(format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let lock = dir.join("prune.lock");
        let start = Instant::now();
        loop {
            // the mark first, then the look at the lock; a prune does it the other way round
            std::fs::write(&mark, std::process::id().to_string())?;
            let w = Writing { mark: mark.clone(), held: None };
            if !lock.exists() {
                return Ok(w);
            }
            drop(w);
            if start.elapsed() > PATIENCE {
                return Err(Error::new(LOCKED, "locked", "the journal is being pruned; try again"));
            } else if !remove_left_lock(&lock) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        if let Some(odb) = &self.held {
            odb.drop_held();
        }
        let _ = std::fs::remove_file(&self.mark);
    }
}

/// Alone in a store.
pub(crate) struct Pruning {
    lock: PathBuf,
    /// Open for as long as this lives: the kernel's lock.
    _file: std::fs::File,
}

impl Pruning {
    fn begin(dir: &Path) -> Result<Pruning> {
        let lock = dir.join("prune.lock");
        let busy = || Error::new(LOCKED, "locked", "the journal is in use; try again").next("spruce journal prune");
        let start = Instant::now();
        let file = loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
                Ok(mut f) => {
                    let held = matches!(crate::safe::hold::lock_now(&f), Ok(true));
                    let text = format!("{}{}", std::process::id(), if held { HELD } else { "" });
                    let _ = std::io::Write::write_all(&mut f, text.as_bytes());
                    break f;
                }
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
                Err(_) if remove_left_lock(&lock) => {}
                Err(_) if start.elapsed() > PATIENCE => return Err(busy()),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        let mine = Pruning { lock, _file: file };
        loop {
            let marks: Vec<PathBuf> =
                std::fs::read_dir(dir.join("writers")).into_iter().flatten().flatten().map(|e| e.path()).collect();
            let live = marks.into_iter().filter(|m| {
                let left = left_behind(m);
                if left {
                    let _ = std::fs::remove_file(m);
                }
                !left
            });
            if live.count() == 0 {
                return Ok(mine);
            }
            if start.elapsed() > PATIENCE {
                return Err(busy());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Pruning {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::Options;

    /// A repository whose journals go where `journal` (the lines of `[journal]`) says.
    fn repo_at(root: &Path, journal: &str) -> Repo {
        let env = [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1")];
        let git_env: Vec<(String, String)> = env.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
        Git::with_envs(root, git_env.clone()).run(&["init", "-q", "-b", "main"]).unwrap();
        std::fs::create_dir_all(root.join(".git/spruce")).unwrap();
        std::fs::write(root.join(".git/spruce/config.toml"), format!("[journal]\n{journal}\n")).unwrap();
        let identity =
            Some(crate::repo::Identity { name: "T".into(), email: "t@example.com".into(), signing_key: None });
        Repo::open(root, Options { git_env, identity, ..Options::default() }).unwrap()
    }

    /// The last look before a step is added: the session was there when the late flush began, and is pruned now.
    #[test]
    fn a_completing_handle_begins_no_session() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let elsewhere = root.join("j.git");
        for (i, journal) in [
            "mode = \"normal\"",
            "mode = \"local\"",
            &format!("mode = \"remote\"\nremote = \"{}\"", elsewhere.display()),
        ]
        .iter()
        .enumerate()
        {
            let dir = root.join(format!("r{i}"));
            std::fs::create_dir(&dir).unwrap();
            let add = |repo: &Repo, s: &str| {
                journal::record(repo, s, "a", journal::Rec::new("message", "m", serde_json::json!({ "text": "m" })))
            };
            add(&repo_at(&dir, journal), "known").unwrap();
            let late = repo_at(&dir, journal).completing();
            assert_eq!(add(&late, "known").unwrap().seq, 2, "{journal}");
            assert_eq!(add(&late, "pruned").unwrap_err().slug, "unknown_session", "{journal}");
            let is = |s: &str| presence(&late, s).unwrap();
            assert_eq!((is("known"), is("pruned")), (Presence::Recorded, Presence::Gone), "{journal}");
            // nor does it leave a state file of one, which would pass for the next case
            assert_eq!(journal::bind_session(&late, "pruned").unwrap_err().slug, "unknown_session", "{journal}");
            assert!(!journal::has_state(&late, "pruned"), "{journal}");
            // a hook met it, and nothing was recorded
            journal::bind_session(&repo_at(&dir, journal), "refused").unwrap();
            assert_eq!(is("refused"), Presence::Expected, "{journal}");
            // a prune is at it: its steps are gone, its state is not yet
            active(&late).unwrap().prune_begins(&late, &["refused"]).unwrap();
            assert_eq!(is("refused"), Presence::Gone, "{journal}");
        }
    }

    /// What does not go at first and goes soon is no failure; what stays is named, and everything else goes.
    #[test]
    #[cfg(unix)]
    fn deleting_is_tried_again() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let (dir, held) = (t.path().join("d"), t.path().join("d/held"));
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(held.join("f"), "x").unwrap();
        std::fs::write(dir.join("free"), "x").unwrap();
        let mode = |m| std::fs::set_permissions(&held, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        if std::fs::write(held.join("root"), "").is_ok() {
            return; // permissions do not hold root back
        }
        let left = erase(vec![dir.clone(), t.path().join("never there")]);
        assert_eq!(left.iter().map(|l| l.path.clone()).collect::<Vec<_>>(), [held.join("f")], "{left:?}");
        assert!(!dir.join("free").exists());
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                mode(0o700);
            });
            assert!(erase(vec![dir.clone()]).is_empty());
        });
        assert!(!dir.exists());
    }

    /// What safe mode holds back for a store ends with the mark of its writer: a prune may then take what it builds on.
    #[test]
    fn nothing_is_left_waiting_after_its_writer() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let env = [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1")];
        let git_env: Vec<(String, String)> = env.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
        Git::with_envs(&root, git_env.clone()).run(&["init", "-q", "-b", "main"]).unwrap();
        std::fs::create_dir_all(root.join(".git/spruce")).unwrap();
        std::fs::write(root.join(".git/spruce/config.toml"), "[journal]\nmode = \"local\"\n").unwrap();
        let repo = Repo::open(&root, Options { git_env, ..Options::default() }.safe()).unwrap();
        let store = active(&repo).unwrap();
        let odb = store.odb().unwrap();
        let there = |id: &str| odb.plain_path("blob", id).exists();
        let ids = repo.holding(|| {
            let writing = store.begin(&repo)?;
            let named = odb.blob(b"named by a step")?;
            assert_eq!(odb.blob(b"named by a step")?, named, "written twice");
            assert!(!there(&named), "held back");
            store.release_held()?;
            assert!(there(&named));
            let left = odb.blob(b"left when the writer ends")?;
            drop(writing);
            Ok((named, left))
        });
        let (named, left) = ids.unwrap();
        assert!(there(&named) && !there(&left));
        // outside an operation nothing waits
        assert!(there(&odb.blob(b"on its own").unwrap()));
    }
}

//! Moving agent journals between clones (SPEC.md section 6).
//!
//! - `refs/spruce/journal/<session>` — the full journal, written locally (journal.rs).
//! - `refs/spruce/journal-meta/<session>` — a stripped copy for `journal.push = "metadata"`, built incrementally
//!   at push time: one commit per event of the full journal with `Spruce-Journal-Source: <full commit>` in the
//!   message, so the next push continues where the last one stopped. Tool output, thinking, attachments (the
//!   transcript) and snapshot parents are left out; commit dates are event times, so the copy is deterministic.
//! - `refs/spruce/remotes/<remote>/journal[-meta]/<session>` — what the remote has, like `refs/remotes/`. Fetch
//!   (`journal.fetch = "all"`) updates these and fast-forwards local journals from the ones that changed; push
//!   sends only sessions whose local ref differs from them. A session is written in one place only, so a local
//!   journal that is ahead of the remote one is never moved back.
//!
//! All this is between the project's repository and its remote with `journal.mode = "normal"`. With `remote` the same
//! refs live in the git database of the active journal store, and only that store is exchanged, with its own
//! destination; the project's remote gets and gives no journal. With `local` nothing is exchanged. See
//! [`crate::journal_store`].

use crate::error::{Error, Result};
use crate::journal::{self, Event, PREFIX};
use crate::journal_dest as dest;
use crate::journal_store::{self as store, Mode, RemoteStore, Store};
use crate::redact::{Redactor, walk_strings};
use crate::repo::{RefUpdate, Repo};
use crate::safe::hold::Target;
use crate::safe::quarantine::Quarantine;
use crate::util::{truncate, ts_ms};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const META_PREFIX: &str = "refs/spruce/journal-meta/";
const SOURCE: &str = "Spruce-Journal-Source: ";
/// Tool inputs (a whole file for Write) are cut to this in the metadata copy.
const META_INPUT_MAX: usize = 1024;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ns {
    Full,
    Meta,
}

pub const BOTH: [Ns; 2] = [Ns::Full, Ns::Meta];

impl Ns {
    pub fn local(self) -> &'static str {
        match self {
            Ns::Full => PREFIX,
            Ns::Meta => META_PREFIX,
        }
    }

    /// Remote-tracking prefix, e.g. `refs/spruce/remotes/origin/journal/`.
    pub fn tracking(self, repo: &Repo) -> String {
        let name = match self {
            Ns::Full => "journal",
            Ns::Meta => "journal-meta",
        };
        format!("refs/spruce/remotes/{}/{name}/", repo.remote)
    }
}

/// session → commit for every ref under `prefix`.
pub fn list(repo: &Repo, prefix: &str) -> BTreeMap<String, String> {
    list_all(repo, &[prefix.to_string()]).remove(0)
}

/// `list` for several (non-overlapping) prefixes with one `for-each-ref`.
pub fn list_all(repo: &Repo, prefixes: &[String]) -> Vec<BTreeMap<String, String>> {
    let mut args = vec!["for-each-ref".to_string(), "--format=%(refname)\t%(objectname)".into()];
    args.extend(prefixes.iter().cloned());
    let out = repo.git.run_owned(&args).unwrap_or_default();
    let mut maps = vec![BTreeMap::new(); prefixes.len()];
    for (r, c) in out.lines().filter_map(|l| l.split_once('\t')) {
        if let Some((i, s)) = prefixes.iter().enumerate().find_map(|(i, p)| r.strip_prefix(p.as_str()).map(|s| (i, s)))
        {
            maps[i].insert(s.to_string(), c.to_string());
        }
    }
    maps
}

/// The ref to read a session from: the full journal, unless only the metadata copy exists or it is further along
/// (a teammate switched from `push = "all"` to `"metadata"`).
pub fn session_ref(repo: &Repo, session: &str) -> String {
    let (full, meta) = (format!("{PREFIX}{session}"), format!("{META_PREFIX}{session}"));
    let tips = repo.git.read_many(&[format!("{full}:event.json"), format!("{meta}:event.json")]).unwrap_or_default();
    let seq =
        |i: usize| tips.get(i).cloned().flatten().and_then(|b| serde_json::from_slice::<Event>(&b).ok()).map(|e| e.seq);
    match (seq(0), seq(1)) {
        (Some(f), Some(m)) if m > f => meta,
        (None, Some(_)) => meta,
        _ => full,
    }
}

/// Apply `update-ref --stdin` commands; if the transaction fails (a concurrent writer), apply them one by one.
pub fn apply_ref_cmds(repo: &Repo, cmds: &[String]) -> bool {
    if cmds.is_empty() {
        return true;
    }
    let all: String = cmds.iter().map(|c| format!("{c}\n")).collect();
    if repo.git.run_input(&["update-ref", "--stdin"], Some(all.as_bytes())).is_ok() {
        return true;
    }
    let mut ok = true;
    for c in cmds {
        ok &= repo.git.run_input(&["update-ref", "--stdin"], Some(format!("{c}\n").as_bytes())).is_ok();
    }
    ok
}

// ---- fetch ----

pub(crate) fn tracking_refspecs(repo: &Repo) -> Vec<String> {
    BOTH.iter().map(|ns| format!("+{}*:{}*", ns.local(), ns.tracking(repo))).collect()
}

/// Journals come with every fetch of `repo` (a project whose journals are its own, or a journal store).
fn fetched(repo: &Repo) -> bool {
    repo.config.journal.fetch == "all" && store::in_project(repo) && !repo.records.kept_here()
}

/// Refspecs to add to every fetch (and to `remote.<name>.fetch` on clone/init) when `journal.fetch = "all"` and
/// journals are the project's.
pub fn fetch_refspecs(repo: &Repo) -> Vec<String> {
    if fetched(repo) { tracking_refspecs(repo) } else { vec![] }
}

/// With journals kept outside the project, or `records = "local"`: take the journal refspecs an earlier `spruce init`
/// or `clone` wrote out of `remote.<name>.fetch`, so that a plain `git fetch` brings none either. Every other value
/// stays as it is.
pub(crate) fn drop_refspecs(repo: &Repo) {
    if repo.records.kept_here() || matches!(store::mode(repo), Ok(Mode::Local | Mode::Remote)) {
        unset_refspecs(repo, &tracking_refspecs(repo));
    }
}

/// Remove the values `ours` from `remote.<name>.fetch`; `true`: there were some. No git process when the config read once
/// has none of them.
pub(crate) fn unset_refspecs(repo: &Repo, ours: &[String]) -> bool {
    let key = format!("remote.{}.fetch", repo.remote);
    let there: Vec<String> = match repo.git.config_cached() {
        Some(list) => list.iter().filter(|(k, _)| *k == key).map(|(_, v)| v.clone()).collect(),
        None => {
            let out = repo.git.run(&["config", "--get-all", &key]).unwrap_or_default();
            out.lines().map(String::from).collect()
        }
    };
    let found: Vec<&String> = ours.iter().filter(|o| there.contains(o)).collect();
    for spec in &found {
        // fails when there is no such value (any more): then there is nothing to remove
        let _ = repo.git.run(&["config", "--local", "--fixed-value", "--unset-all", &key, spec]);
    }
    !found.is_empty()
}

/// Remote-tracking journal refs before a fetch; `None` when journals are not fetched.
pub struct Tracked(Option<Vec<BTreeMap<String, String>>>);

pub fn before_fetch(repo: &Repo) -> Tracked {
    let prefixes: Vec<String> = BOTH.iter().map(|ns| ns.tracking(repo)).collect();
    Tracked(fetched(repo).then(|| list_all(repo, &prefixes)))
}

/// Bring local journals up to date with the remote-tracking refs that this fetch changed: create new sessions,
/// fast-forward ones the remote moved, drop pure copies of sessions the remote no longer has. Sessions whose
/// tracking ref did not change are left alone, so a journal pruned locally stays pruned until it moves again.
pub fn after_fetch(repo: &Repo, before: Tracked) {
    let Some(before) = before.0 else { return };
    let prefixes: Vec<String> =
        BOTH.iter().map(|ns| ns.tracking(repo)).chain(BOTH.iter().map(|ns| ns.local().to_string())).collect();
    let now = list_all(repo, &prefixes);
    for (i, (ns, before)) in BOTH.iter().zip(before).enumerate() {
        let (after, local) = (&now[i], &now[i + BOTH.len()]);
        let mut cmds = vec![];
        for (s, old) in &before {
            if !after.contains_key(s) && local.get(s) == Some(old) {
                cmds.push(format!("delete {}{s} {old}", ns.local()));
            }
        }
        for (s, new) in after {
            if before.get(s) == Some(new) {
                continue;
            }
            match local.get(s) {
                None => cmds.push(format!("create {}{s} {new}", ns.local())),
                Some(l) if l == new => {}
                Some(l) if repo.git.is_ancestor(l, new) => cmds.push(format!("update {}{s} {new} {l}", ns.local())),
                Some(_) => {} // ours and ahead (or diverged): never moved back
            }
        }
        apply_ref_cmds(repo, &cmds);
    }
}

/// Fetch the remote's journals (both kinds) into the remote-tracking refs, whatever `journal.fetch` says.
pub fn fetch_tracking(repo: &Repo) -> Result<()> {
    fetch_from(repo, &repo.remote)
}

fn fetch_from(repo: &Repo, address: &str) -> Result<()> {
    let before = before_fetch(repo);
    let mut args: Vec<String> =
        ["fetch", "--prune", "--quiet", "--no-tags", "--no-recurse-submodules", address].map(String::from).to_vec();
    args.extend(tracking_refspecs(repo));
    repo.git.run_owned(&args)?;
    after_fetch(repo, before);
    Ok(())
}

/// The checked address of an active journal store. Its checks look through ssh host aliases: nothing is sent to, or
/// taken from, the project's repository under another name.
pub(crate) fn address(repo: &Repo, r: &RemoteStore) -> Result<String> {
    let Some(d) = &r.dest else {
        return Err(crate::error::Error::new(
            crate::error::USAGE,
            "journal_remote",
            "this journal source is not the active one: it is not exchanged",
        ));
    };
    dest::check_aliases(repo, d)?;
    Ok(d.url.clone())
}

/// Bring the journals of the active store's repository here (`journal.mode = "remote"`), whatever `journal.fetch`
/// says.
pub(crate) fn fetch_store(repo: &Repo, r: &RemoteStore) -> Result<()> {
    let to = address(repo, r)?;
    r.create(repo)?;
    let done = fetch_from(&r.repo, &to).map_err(dest::scrub_error);
    r.note_sync("fetch", done.as_ref().err().map(|e| e.message.as_str()));
    done
}

/// Part of every fetch of the project: with `journal.mode = "remote"` and `journal.fetch = "all"`, the journals of the
/// active store too. A failure is a warning ([`Repo::take_journal_warnings`]): the project's exchange goes on.
pub(crate) fn fetch_active(repo: &Repo) {
    drop_refspecs(repo);
    if store::mode(repo).is_ok_and(|m| m != Mode::Remote) || repo.config.journal.fetch != "all" {
        return;
    }
    let done = match store::active(repo) {
        Ok(Store::Remote(r)) => fetch_store(repo, &r),
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(e) = done {
        repo.journal_warning(format!("journals were not fetched: {}", e.message.trim()));
    }
}

/// Sessions of the store with steps its repository does not have, by the push policy.
pub(crate) fn pending(repo: &Repo, r: &RemoteStore) -> usize {
    if repo.config.journal.push == "none" || !r.exists() { 0 } else { not_there(&r.repo) }
}

/// Sessions with recorded steps the place journals go to does not have, as this clone knows it (nothing is asked, sent
/// or written): of the project's remote with `journal.mode = "normal"`, of the journal repository with `remote`.
/// `None`: by the configuration none are sent.
pub fn unsent(repo: &Repo) -> Result<Option<usize>> {
    if !matches!(repo.config.journal.push.as_str(), "all" | "metadata") {
        return Ok(None);
    }
    Ok(match store::active(repo)? {
        Store::Project if repo.has_remote() && !repo.local_records() => Some(not_there(repo)),
        Store::Remote(r) if !repo.opts.local_records => Some(pending(repo, &r)),
        _ => None,
    })
}

/// Sessions in the refs of `repo` that its remote does not have as they are, by the push policy.
fn not_there(repo: &Repo) -> usize {
    let tracked = list_all(repo, &BOTH.map(|ns| ns.tracking(repo)));
    let sources = if repo.config.journal.push == "metadata" { meta_sources(repo) } else { BTreeMap::new() };
    list(repo, PREFIX)
        .iter()
        .filter(|(s, c)| {
            let sent = sources.get(*s).filter(|(m, _)| tracked[1].get(*s) == Some(m)).and_then(|(_, src)| src.as_ref());
            tracked[0].get(*s) != Some(*c) && sent != Some(*c)
        })
        .count()
}

// ---- push ----

/// Push journals as `journal.push` says: `all` the full journals, `metadata` the stripped copies, `none` nothing.
/// Only sessions that changed since the last push or fetch are sent; never forced. They go to the project's remote
/// with `journal.mode = "normal"`, to the journal repository with `remote`, and nowhere with `local`.
pub fn push(repo: &Repo) -> Value {
    try_push(repo).unwrap_or_else(|e| {
        let source = store::active_id(repo);
        let mut res = json!({ "pushed": false, "mode": repo.config.journal.push, "source": source, "error": e.message,
                              "safe": e.data["safe"] });
        if !store::in_project(repo) {
            not_sent(repo, &mut res);
        }
        res
    })
}

/// Safe mode: the journals the next push would send, all of them, may be published where they go. Asked before the
/// code they belong to is.
pub(crate) fn check(repo: &Repo) -> Result<()> {
    if !repo.is_safe() || repo.opts.local_records {
        return Ok(());
    }
    let asked = match store::active(repo) {
        Ok(Store::Project) if repo.has_remote() && !repo.local_records() => check_from(repo, &repo.remote),
        Ok(Store::Remote(r)) if r.exists() && repo.config.journal.push != "none" => {
            let asked = address(repo, &r).and_then(|to| check_from(&r.repo, &to));
            // nothing of a journal kept elsewhere waits for the project's operation to end
            r.odb.drop_held();
            asked
        }
        _ => Ok(()),
    };
    // (an address that is not valid, or a network that is away, does not stop the project's work)
    crate::safe::only_refusal(asked).map(|_| ())
}

/// The journals in the refs of `repo` that `address` does not have may be published there.
fn check_from(repo: &Repo, address: &str) -> Result<()> {
    let ns = match repo.config.journal.push.as_str() {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        _ => return Ok(()),
    };
    repo.looking(|| {
        let copies = if ns == Ns::Meta { build_copies(repo)?.moved } else { vec![] };
        publishable(repo, address, &outgoing(repo, ns, &copies))
    })
}

/// (ref, commit) of the journals the remote does not have as they are here, or will be once `moved` is done.
fn outgoing(repo: &Repo, ns: Ns, moved: &[RefUpdate]) -> Vec<(String, String)> {
    let (mut local, tracked) = (list(repo, ns.local()), list(repo, &ns.tracking(repo)));
    let new = moved.iter().filter_map(|u| Some((u.dst.strip_prefix(ns.local())?.to_string(), u.src.clone()?)));
    local.extend(new);
    local
        .into_iter()
        .filter(|(s, c)| tracked.get(s) != Some(c))
        .map(|(s, c)| (format!("{}{s}", ns.local()), c))
        .collect()
}

fn publishable(repo: &Repo, address: &str, refs: &[(String, String)]) -> Result<()> {
    let up = |(r, c): &(String, String)| RefUpdate { src: Some(c.clone()), dst: r.clone(), expect: None };
    let ups: Vec<RefUpdate> = refs.iter().map(up).collect();
    crate::safe::history::publish(repo, Some(address), &ups, "journal push")
}

/// Journals of a source outside the project were not sent: what was recorded stays for the next exchange, and the
/// operation they came with goes on.
fn not_sent(repo: &Repo, res: &mut Value) {
    if let Some(e) = res["error"].as_str() {
        repo.journal_warning(format!("journals were not pushed (what is recorded is kept for the next push): {e}"));
        res["pending"] = json!(true);
    }
}

/// [`push`], with a refusal of safe mode as an error (nothing was sent then, and nothing written here).
pub(crate) fn try_push(repo: &Repo) -> Result<Value> {
    drop_refspecs(repo);
    let mode = &repo.config.journal.push;
    let mut res = match store::active(repo) {
        Ok(Store::Project) => {
            let mut res = push_to(repo, &repo.remote, repo.has_remote())?;
            res["source"] = json!(store::NORMAL);
            return Ok(res);
        }
        Ok(Store::Local(_)) => return Ok(json!({ "pushed": false, "mode": mode, "source": store::LOCAL })),
        Ok(Store::Remote(r)) => {
            // (a repository of its own, chosen in the personal config: `records = "local"` is not about it)
            let idle = mode == "none" || repo.opts.local_records || !r.exists();
            let mut res = match if idle { Ok(String::new()) } else { address(repo, &r) } {
                Ok(to) => push_to(&r.repo, &to, !idle).inspect_err(|e| {
                    r.note_sync("push", Some(&e.message));
                    r.odb.drop_held();
                })?,
                Err(e) => json!({ "pushed": false, "mode": mode, "error": e.message }),
            };
            if let Some(e) = res["error"].as_str().map(dest::scrub) {
                res["error"] = json!(e);
            }
            if !idle {
                r.note_sync("push", res["error"].as_str());
            }
            res["source"] = json!(store::Store::Remote(r).id());
            res
        }
        Err(e) => json!({ "pushed": false, "mode": mode, "source": null, "error": e.message }),
    };
    not_sent(repo, &mut res);
    Ok(res)
}

/// Push the journals in the refs of `repo` to `address`. A failure is told in the answer, safe mode's refusal is an
/// error.
fn push_to(repo: &Repo, address: &str, reachable: bool) -> Result<Value> {
    repo.holding(|| push_held(repo, address, reachable))
}

/// What a push of journals sends, or its answer when there is nothing to send.
enum Outgoing {
    Nothing(Value),
    Journals(Ns, Vec<(String, String)>),
}

fn push_held(repo: &Repo, address: &str, reachable: bool) -> Result<Value> {
    match prepare(repo, address, reachable)? {
        Outgoing::Nothing(answer) => Ok(answer),
        Outgoing::Journals(ns, todo) => send(repo, address, ns, &todo),
    }
}

/// The project's journals that go out in the same atomic push as the branch they belong to.
pub(crate) struct Along {
    ns: Ns,
    pub refs: Vec<(String, String)>,
}

/// What the next push of journals would send, asked with a repository made by [`Repo::aside`].
pub(crate) enum Would {
    /// Nothing, and why.
    Nothing(String),
    /// Nothing: the push would say this and go on.
    Fail(String),
    Send(Box<Leaving>),
}

/// Journals about to be sent.
pub(crate) struct Leaving {
    /// The journal repository's store with its scratch folder and address; `None`: they go with the project's own.
    pub store: Option<(Repo, Quarantine, String)>,
    pub ns: Ns,
    pub refs: Vec<Leaves>,
    /// Sessions the remote would not take: it has steps of them that are not here.
    pub refused: Vec<String>,
    /// The destination had journals of this kind before.
    pub known: bool,
}

/// One journal ref: what the destination has of it and what it gets.
pub(crate) struct Leaves {
    pub session: String,
    pub dst: String,
    pub from: Option<String>,
    pub to: String,
}

/// See [`Would`]. An error: safe mode would refuse them.
pub(crate) fn would_push(look: &Repo) -> Result<Would> {
    let mode = look.config.journal.push.as_str();
    let ns = match mode {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        "none" => return Ok(Would::Nothing("journal.push is \"none\"".into())),
        _ => return Ok(Would::Fail(format!("unknown journal.push '{mode}' (all | metadata | none)"))),
    };
    let store = match store::active(look) {
        Ok(Store::Local(_)) => return Ok(Would::Nothing("journal.mode is \"local\"".into())),
        Ok(Store::Project) if look.local_records() => {
            return Ok(Would::Nothing("records are local, and journals stay with them".into()));
        }
        Ok(Store::Project) => None,
        Ok(Store::Remote(_)) if look.opts.local_records => {
            return Ok(Would::Nothing("records are local, and journals stay with them".into()));
        }
        Ok(Store::Remote(r)) if !r.exists() => return Ok(Would::Nothing("nothing was recorded yet".into())),
        Ok(Store::Remote(r)) => match address(look, &r) {
            Ok(to) => {
                let q = Quarantine::new(&r.repo.git)?;
                Some((r.repo.aside(&q), q, to))
            }
            Err(e) => return Ok(Would::Fail(dest::scrub(&e.message))),
        },
        Err(e) => return Ok(Would::Fail(dest::scrub(&e.message))),
    };
    let (repo, to) = store.as_ref().map_or((look, look.remote.as_str()), |(r, _, to)| (r, to.as_str()));
    let copies = if ns == Ns::Meta { build_copies(repo)?.moved } else { vec![] };
    let todo = outgoing(repo, ns, &copies);
    if todo.is_empty() {
        return Ok(Would::Nothing("the destination has all of them".into()));
    }
    let there = there(repo, to, ns);
    let (mut refs, mut refused) = (vec![], vec![]);
    for (dst, to) in &todo {
        let session = dst.strip_prefix(ns.local()).unwrap_or(dst).to_string();
        match there.get(&session) {
            Some(from) if from == to => {}
            Some(from) if !repo.git.is_ancestor(from, to) => refused.push(session),
            from => refs.push(Leaves { session, dst: dst.clone(), from: from.cloned(), to: to.clone() }),
        }
    }
    publishable(repo, to, &todo)?;
    Ok(Would::Send(Box::new(Leaving { ns, refs, refused, known: !there.is_empty(), store })))
}

/// The journals the destination has: as the last fetch found them, or asked now when a fetch brings none.
fn there(repo: &Repo, address: &str, ns: Ns) -> BTreeMap<String, String> {
    if repo.config.journal.fetch != "all"
        && let Ok(said) = repo.git.run(&["ls-remote", "--quiet", address, &format!("{}*", ns.local())])
    {
        let refs = said.lines().filter_map(|l| l.split_once('\t'));
        return refs.filter_map(|(c, r)| Some((r.strip_prefix(ns.local())?.to_string(), c.to_string()))).collect();
    }
    list(repo, &ns.tracking(repo))
}

/// Set while the remote refused a push for the journals in it: they go by themselves until it takes them.
fn apart(repo: &Repo) -> std::path::PathBuf {
    repo.common_dir.join("spruce").join("journals-apart")
}

impl Along {
    /// The journals to send, checked. None: there are none, they are not the project's, or they go by themselves
    /// ([`try_push`]). An error: safe mode refused them.
    pub(crate) fn prepare(repo: &Repo) -> Result<Along> {
        let none = Along { ns: Ns::Full, refs: vec![] };
        if !matches!(store::active(repo), Ok(Store::Project)) || apart(repo).exists() {
            return Ok(none);
        }
        Ok(match prepare(repo, &repo.remote, repo.has_remote())? {
            Outgoing::Journals(ns, refs) => Along { ns, refs },
            Outgoing::Nothing(_) => none,
        })
    }

    /// They went with the branch: the answer of [`try_push`] for it.
    pub(crate) fn sent(&self, repo: &Repo) -> Value {
        track(repo, self.ns, self.refs.iter());
        json!({ "pushed": true, "mode": repo.config.journal.push, "sessions": self.refs.len(),
                "source": store::NORMAL })
    }

    /// The remote took the branch only without them.
    pub(crate) fn refused(&self, repo: &Repo) {
        let _ = journal::write_atomic(&apart(repo), b"");
    }
}

/// The remote has these journals now.
fn track<'a>(repo: &Repo, ns: Ns, sent: impl Iterator<Item = &'a (String, String)>) {
    let tracking = ns.tracking(repo);
    let cmds: Vec<String> =
        sent.filter_map(|(r, c)| Some(format!("update {tracking}{} {c}", r.strip_prefix(ns.local())?))).collect();
    apply_ref_cmds(repo, &cmds);
}

fn prepare(repo: &Repo, address: &str, reachable: bool) -> Result<Outgoing> {
    let nothing = |v: Value| Ok(Outgoing::Nothing(v));
    let mode = repo.config.journal.push.clone();
    let ns = match mode.as_str() {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        "none" => return nothing(json!({ "pushed": false, "mode": mode })),
        _ => {
            return nothing(json!({ "pushed": false, "mode": mode,
                                   "error": format!("unknown journal.push '{mode}' (all | metadata | none)") }));
        }
    };
    if !reachable || repo.local_records() {
        return nothing(json!({ "pushed": false, "mode": mode }));
    }
    let failed = |e: Error| not_pushed(&mode, e).map(Outgoing::Nothing);
    let mut copies = Copies::default();
    if ns == Ns::Meta {
        copies = match build_copies(repo) {
            Ok(c) => c,
            Err(e) => return failed(e),
        };
        // with safe mode on, their refs move when everything that goes with them may be published
        if !repo.is_safe()
            && let Err(e) = std::mem::take(&mut copies).store(repo)
        {
            return failed(e);
        }
    }
    let todo = outgoing(repo, ns, &copies.moved);
    if todo.is_empty() {
        // (copies the remote has already, from another clone)
        if let Err(e) = copies.store(repo) {
            return failed(e);
        }
        return nothing(json!({ "pushed": false, "mode": mode, "sessions": 0 }));
    }
    if let Err(e) = publishable(repo, address, &todo).and_then(|()| copies.store(repo)) {
        return failed(e);
    }
    Ok(Outgoing::Journals(ns, todo))
}

/// A failure is told in the answer, safe mode's refusal is an error.
fn not_pushed(mode: &str, e: Error) -> Result<Value> {
    match crate::safe::is_refusal(&e) {
        true => Err(e),
        false => Ok(json!({ "pushed": false, "mode": mode, "error": e.message })),
    }
}

fn send(repo: &Repo, address: &str, ns: Ns, todo: &[(String, String)]) -> Result<Value> {
    let mode = &repo.config.journal.push;
    let mut args: Vec<String> = vec!["push".into(), "--porcelain".into()];
    if address != repo.remote {
        // settings of the person's git that would send more than the journals named here
        args.extend(["--no-follow-tags", "--recurse-submodules=no", "--no-signed"].map(String::from));
    }
    args.push(address.to_string());
    // by commit: what was checked is what is sent, whatever the ref says by now
    args.extend(todo.iter().map(|(r, c)| format!("{c}:{r}")));
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match repo.git.vetted().output(&a, None) {
        Ok(o) => o,
        Err(e) => return not_pushed(mode, e),
    };
    // porcelain lines: "<flag>\t<src>:<dst>\t<summary>"; ' ' '+' '*' '=' mean the remote has our ref now
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut done = vec![];
    for l in stdout.lines() {
        let mut parts = l.splitn(3, '\t');
        let (Some(flag), Some(spec)) = (parts.next(), parts.next()) else { continue };
        let dst = spec.split(':').nth(1).unwrap_or("");
        if matches!(flag, " " | "+" | "*" | "=")
            && let Some(sent) = todo.iter().find(|(r, _)| r == dst)
        {
            done.push(sent);
        }
    }
    track(repo, ns, done.iter().copied());
    let mut res = json!({ "pushed": !done.is_empty(), "mode": mode, "sessions": done.len() });
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let err = repo.guard.as_ref().map_or(err.clone(), |g| g.scrub(&err));
        res["error"] = json!(if err.is_empty() { "journal push rejected".to_string() } else { err });
    } else if address == repo.remote {
        let _ = std::fs::remove_file(apart(repo));
    }
    Ok(res)
}

/// The metadata copy of an event: no thinking, no tool output, short tool input, no snapshot; current redaction
/// rules applied again (patterns added later also cover old events).
pub fn strip(e: &Event, red: Option<&Redactor>) -> Option<Event> {
    if e.kind == "thinking" {
        return None;
    }
    let mut e = e.clone();
    e.snapshot = None;
    if let Some(o) = e.data.as_object_mut() {
        o.remove("output");
        o.remove("tool_response");
    }
    if let Some(input) = e.data.get_mut("input") {
        walk_strings(input, &|s| truncate(s, META_INPUT_MAX));
    }
    if let Some(r) = red {
        r.redact_value(&mut e.data);
        e.summary = r.redact(&e.summary);
    }
    Some(e)
}

/// session → (metadata tip, full commit it was built up to).
fn meta_sources(repo: &Repo) -> BTreeMap<String, (String, Option<String>)> {
    let fmt = "--format=%(refname)%1f%(objectname)%1f%(contents:body)%1e";
    let out = repo.git.run(&["for-each-ref", fmt, META_PREFIX]).unwrap_or_default();
    out.split('\x1e')
        .filter_map(|rec| {
            let mut p = rec.trim_start_matches('\n').splitn(3, '\x1f');
            let (r, c, body) = (p.next()?, p.next()?, p.next().unwrap_or(""));
            let src = body.lines().find_map(|l| l.strip_prefix(SOURCE)).map(|x| x.trim().to_string());
            Some((r.strip_prefix(META_PREFIX)?.to_string(), (c.to_string(), src)))
        })
        .collect()
}

/// Extend `refs/spruce/journal-meta/<session>` for every local journal the remote does not already have in full.
/// One `git fast-import` for all new events. Returns the number of events added.
pub fn build_meta(repo: &Repo) -> Result<usize> {
    repo.holding(|| build_copies(repo)?.store(repo))
}

/// Metadata copies that no ref names yet.
#[derive(Default)]
struct Copies {
    /// For `git fast-import`, which moves the refs too (safe mode off).
    stream: Vec<u8>,
    /// The refs of the copies [`write_copy`] made (safe mode on, or only looking).
    moved: Vec<RefUpdate>,
    added: usize,
}

impl Copies {
    /// Name them, all or none. Returns the number of events added.
    fn store(self, repo: &Repo) -> Result<usize> {
        // in a journal store: no prune comes between the objects and the refs that name them
        let _writing = match repo.git.target() {
            Target::Journal { .. } if !self.moved.is_empty() => Some(store::Writing::begin(&repo.common_dir)?),
            _ => None,
        };
        repo.update_local(&self.moved)?;
        if !self.stream.is_empty() {
            repo.git.run_input(&["fast-import", "--quiet", "--force"], Some(&self.stream))?;
        }
        Ok(self.added)
    }
}

/// A commit of a metadata copy: the one of the full journal it is made from, its `event.json`, message and time.
type Copied = (String, String, String, i64);

/// Safe mode's part of [`build_meta`]: the commits of one copy written here, as `git fast-import` would make them,
/// all of them checked first.
fn write_copy(repo: &Repo, events: &[Copied], mut parent: Option<String>) -> Result<Option<String>> {
    if let Some(mut batch) = repo.batch() {
        for (of, body, msg, _) in events {
            batch.at(Some(of));
            batch.record("event.json", body.as_bytes());
            batch.text("commit-message", msg);
        }
        batch.done("journal copy")?;
    }
    for (_, body, msg, when) in events {
        let tree = repo.write_tree(&[("event.json".into(), repo.write_blob(body.as_bytes())?)])?;
        let from = parent.iter().map(|p| format!("parent {p}\n")).collect::<String>();
        let who = format!("spruce <spruce@journal> {when} +0000");
        let raw = format!("tree {tree}\n{from}author {who}\ncommitter {who}\n\n{msg}");
        parent = Some(match &repo.odb {
            Some(o) => o.write("commit", raw.as_bytes())?,
            None => repo.git.write_raw("commit", raw.as_bytes())?,
        });
    }
    Ok(parent)
}

fn build_copies(repo: &Repo) -> Result<Copies> {
    let cfg = &repo.config.journal;
    let red = if cfg.redact { Some(Redactor::new(&cfg.redact_patterns)?) } else { None };
    let remote_full = list(repo, &Ns::Full.tracking(repo));
    let metas = meta_sources(repo);
    let mut stream: Vec<u8> = vec![];
    let mut moved: Vec<RefUpdate> = vec![];
    let mut added = 0;
    // (`git fast-import` moves the refs too: not when they are only looked at)
    let by_object = repo.is_safe() || repo.git.scratch();
    for (s, tip) in list(repo, PREFIX) {
        if remote_full.get(&s) == Some(&tip) {
            continue; // the remote has the whole journal already (pushed before the switch to metadata)
        }
        let (parent, source) = match metas.get(&s) {
            Some((m, src)) => (Some(m.clone()), src.clone()),
            None => (None, None),
        };
        if source.as_deref() == Some(tip.as_str()) {
            continue;
        }
        let (mut parent, range) = match source {
            Some(src) if repo.git.is_ancestor(&src, &tip) => (parent, format!("{src}..{tip}")),
            _ => (None, tip.clone()), // no copy yet (or an unrelated one): build from the start
        };
        let mut events = vec![];
        for (c, e) in journal::read_events_at(repo, &range)? {
            let Some(e) = strip(&e, red.as_ref()) else { continue };
            let body = serde_json::to_string_pretty(&e)?;
            let msg = format!("{}: {}\n\n{SOURCE}{c}\n", e.kind, e.summary);
            let when = ts_ms(&e.time).div_euclid(1000).max(0);
            if by_object {
                events.push((c, body, msg, when));
                added += 1;
                continue;
            }
            stream.extend_from_slice(
                format!(
                    "commit {META_PREFIX}{s}\ncommitter spruce <spruce@journal> {when} +0000\ndata {}\n{msg}\n",
                    msg.len()
                )
                .as_bytes(),
            );
            if let Some(p) = parent.take() {
                stream.extend_from_slice(format!("from {p}\n").as_bytes());
            }
            stream.extend_from_slice(format!("M 100644 inline event.json\ndata {}\n{body}\n\n", body.len()).as_bytes());
            added += 1;
        }
        if !events.is_empty() {
            let old = metas.get(&s).map(|(m, _)| m.clone());
            moved.push(RefUpdate {
                src: write_copy(repo, &events, parent)?,
                dst: format!("{META_PREFIX}{s}"),
                expect: old,
            });
        }
    }
    Ok(Copies { stream, moved, added })
}

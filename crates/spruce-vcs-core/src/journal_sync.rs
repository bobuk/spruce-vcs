//! Moving agent journals between clones (SPEC.md section 6).
//!
//! - `refs/spruce/journal/<session>` — the full journal, written locally (journal.rs).
//! - `refs/spruce/journal-meta/<id>` — on a remote, the public copy of a journal (`journal.push = "metadata"`, the default
//!   where others can read): one commit per step with what [`strip`] lets through, by nobody, under identifiers of
//!   their own ([`crate::anonymous`]). Here, those of others that a fetch brought. Up to 0.9 the name was the session's
//!   and the copy held prompts, summaries and tool input: such refs are read, and nothing is built on them.
//! - `refs/spruce/public/journal/<id>` — the public copies of this clone's own journals, made when they are pushed. What
//!   each was made of is in `<common dir>/spruce/public/journals.json`, so the next push continues where the last one
//!   stopped; without that they come out the same again, commit by commit.
//! - `refs/spruce/remotes/<remote>/journal[-meta]/<session>` — what the remote has, like `refs/remotes/`. Fetch
//!   (`journal.fetch = "all"`) updates these and fast-forwards local journals from the ones that changed; push
//!   sends only sessions whose local ref differs from them. A session is written in one place only, so a local
//!   journal that is ahead of the remote one is never moved back.
//!
//! All this is between the project's repository and its remote with `journal.mode = "normal"`. With `remote` the same
//! refs live in the git database of the active journal store, and only that store is exchanged, with its own
//! destination; the project's remote gets and gives no journal. With `local` nothing is exchanged. See
//! [`crate::journal_store`].

use crate::anonymous::{Ids, Kind};
use crate::error::{Error, Result};
use crate::journal::{self, Event, PREFIX};
use crate::journal_dest as dest;
use crate::journal_spool::{Spool, hash16};
use crate::journal_store::{self as store, Mode, RemoteStore, Store};
use crate::journal_summary as summary;
use crate::redact::Redactor;
use crate::repo::{RefUpdate, Repo};
use crate::safe::hold::Target;
use crate::safe::quarantine::Quarantine;
use crate::util::ts_ms;
use crate::visibility;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const META_PREFIX: &str = "refs/spruce/journal-meta/";
/// The public copies of this clone's journals, by the identifier of the session.
pub(crate) const PUBLIC_PREFIX: &str = "refs/spruce/public/journal/";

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

    /// The policy that sends it.
    fn mode(self) -> &'static str {
        match self {
            Ns::Full => "all",
            Ns::Meta => "metadata",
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
    let journals = BOTH.iter().map(|ns| format!("+{}*:{}*", ns.local(), ns.tracking(repo)));
    // and what is left of those that were pruned there
    journals.chain([summary::refspec(repo)]).collect()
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
/// tracking ref did not change are left alone, so a journal pruned locally stays pruned until it moves again. A
/// session with steps that wait to be published stays: they go on where it ends. So does a full journal unless full ones
/// are what is sent there: where only public copies go, or nothing, that it is gone says nothing of the one here.
pub fn after_fetch(repo: &Repo, before: Tracked) {
    let Some(before) = before.0 else { return };
    summary::keep(repo);
    let prefixes: Vec<String> =
        BOTH.iter().map(|ns| ns.tracking(repo)).chain(BOTH.iter().map(|ns| ns.local().to_string())).collect();
    let now = list_all(repo, &prefixes);
    // (asked when something would go; when it cannot be told, nothing goes)
    let waiting = std::cell::OnceCell::new();
    let waits = |s: &str| match waiting.get_or_init(|| Spool::beside_refs(repo).waiting().ok()) {
        Some(all) => all.contains_key(&hash16(s)),
        None => true,
    };
    let belongs = std::cell::OnceCell::new();
    let belongs = || {
        let sent = || match repo.git.target() {
            // (who can read a journal repository decides nothing: `visibility::chosen`)
            Target::Journal { .. } => sent_as(&repo.config.journal.push),
            _ => sends(repo, &Store::Project, Ask::Yes),
        };
        *belongs.get_or_init(|| sent() == Some(Ns::Full))
    };
    // the public copies of this clone's own journals: the journals themselves are here
    let ids = Ids::existing(repo);
    let own: BTreeSet<String> =
        ids.iter().flat_map(|i| now[BOTH.len()].keys().map(|s| i.id(Kind::Session, s))).collect();
    for (i, (ns, before)) in BOTH.iter().zip(before).enumerate() {
        let (after, local) = (&now[i], &now[i + BOTH.len()]);
        let mut cmds = vec![];
        for (s, old) in &before {
            let goes = !after.contains_key(s) && local.get(s) == Some(old) && !waits(s);
            if goes && (*ns == Ns::Meta || belongs()) {
                cmds.push(format!("delete {}{s} {old}", ns.local()));
            }
        }
        for (s, new) in after {
            if before.get(s) == Some(new) || *ns == Ns::Meta && own.contains(s) {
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
    summary::keep(repo);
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
    sent_as(&mode(repo)).filter(|_| r.exists()).map_or(0, |ns| not_there(&r.repo, ns).len())
}

/// Sessions with recorded steps the place journals go to does not have, as this clone knows it (nothing is asked, sent
/// or written): of the project's remote with `journal.mode = "normal"`, of the journal repository with `remote`.
/// `None`: by the configuration none are sent.
pub fn unsent(repo: &Repo) -> Result<Option<usize>> {
    let ns = sent_as(&mode(repo));
    Ok(match store::active(repo)? {
        Store::Project if repo.has_remote() && !repo.local_records() => ns.map(|ns| not_there(repo, ns).len()),
        Store::Remote(r) if !repo.opts.local_records && r.exists() => ns.map(|ns| not_there(&r.repo, ns).len()),
        Store::Remote(_) if !repo.opts.local_records => ns.map(|_| 0),
        _ => None,
    })
}

/// What a push policy sends. `None`: nothing. Public copies when who can read the remote decides and was not asked.
fn sent_as(push: &str) -> Option<Ns> {
    match push {
        "all" => Some(Ns::Full),
        "metadata" | AUTO => Some(Ns::Meta),
        _ => None,
    }
}

/// Whether [`sends`] may ask who can read the project's remote.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Ask {
    No,
    Yes,
    /// Something is about to be sent there: it is one publication, and a person is told who can read it.
    Publishing,
}

/// What the push policy sends to the server of the journal source `from`.
pub(crate) fn sends(repo: &Repo, from: &Store, ask: Ask) -> Option<Ns> {
    if from.is_project() && ask == Ask::Publishing {
        repo.destination(); // (also when the policy does not depend on it)
        return sent_as(&repo.journal_policy().push);
    }
    let known = mode(repo);
    if from.is_project() && ask == Ask::Yes && known == AUTO {
        let to = visibility::ask(repo, visibility::urls(repo, &repo.remote), None);
        return sent_as(&visibility::policy(repo, &to).push);
    }
    sent_as(&known)
}

/// The journals in the refs of `repo` that its remote has not in full as they are: session → commit. What was pruned
/// there and did not change since, in full or as a public copy, is not lacking: nothing sends it again.
fn lacking(repo: &Repo) -> BTreeMap<String, String> {
    let mut lists = list_all(repo, &[PREFIX.to_string(), Ns::Full.tracking(repo)]);
    let (tracked, mut left) = (lists.remove(1), lists.remove(0));
    left.retain(|s, c| tracked.get(s) != Some(c));
    let gone = if left.is_empty() { Default::default() } else { summary::pruned_there(repo) };
    if !gone.is_empty() {
        let (made, ids) = (Made::read(repo), Ids::existing(repo));
        let copy = |s: &String, c: &String| made.0.get(s).filter(|m| m.source == *c).map(|m| &m.copy);
        let was = |s: &String, c: &String| {
            let hidden = || ids.as_ref().is_some_and(|i| gone.contains(&summary::hidden(i, c)));
            gone.contains(c) || copy(s, c).is_some_and(|copy| gone.contains(copy)) || hidden()
        };
        left.retain(|s, c| !was(s, c));
    }
    left
}

/// Sessions in the refs of `repo` whose steps its remote does not have all: in full or, when public copies are what is
/// sent (`ns`), in one of those.
pub(crate) fn not_there(repo: &Repo, ns: Ns) -> BTreeSet<String> {
    let mut left = lacking(repo);
    if ns == Ns::Meta
        && !left.is_empty()
        && let Some(ids) = Ids::existing(repo)
    {
        let (made, there) = (Made::read(repo), list(repo, &Ns::Meta.tracking(repo)));
        let copy = |s: &String, c: &String| made.0.get(s).filter(|m| m.source == *c).map(|m| &m.copy);
        left.retain(|s, c| copy(s, c).is_none_or(|copy| there.get(&ids.id(Kind::Session, s)) != Some(copy)));
    }
    left.into_keys().collect()
}

// ---- push ----

/// The push policy depends on who can read the destination.
const AUTO: &str = "auto";

/// The push policy as far as it is known without asking about the destination: [`AUTO`] when it depends on that.
fn mode(repo: &Repo) -> String {
    visibility::chosen(repo).map_or_else(|| AUTO.into(), |p| p.push)
}

/// Push journals as the policy says ([`Repo::journal_policy`]): `all` the full journals, `metadata` their public copies,
/// `none` nothing. Only sessions that changed since the last push or fetch are sent; never forced. They go to the project's remote
/// with `journal.mode = "normal"`, to the journal repository with `remote`, and nowhere with `local`.
pub fn push(repo: &Repo) -> Value {
    try_push(repo).unwrap_or_else(|e| {
        let source = store::active_id(repo);
        let mut res = json!({ "pushed": false, "mode": mode(repo), "source": source, "error": e.message,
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
        Ok(Store::Project) if repo.has_remote() && !repo.local_records() && something(repo) => {
            check_from(repo, &repo.remote, &repo.journal_policy().push)
        }
        Ok(Store::Remote(r)) if r.exists() && mode(repo) != "none" => {
            let asked = address(repo, &r).and_then(|to| check_from(&r.repo, &to, &mode(repo)));
            // nothing of a journal kept elsewhere waits for the project's operation to end
            r.odb.drop_held();
            asked
        }
        _ => Ok(()),
    };
    // (an address that is not valid, or a network that is away, does not stop the project's work)
    crate::safe::only_refusal(asked).map(|_| ())
}

/// There are journals the project's remote does not have in full. When not, nobody has to say who can read it.
fn something(repo: &Repo) -> bool {
    mode(repo) != "none" && !lacking(repo).is_empty()
}

/// The journals in the refs of `repo` that `address` does not have may be published there.
fn check_from(repo: &Repo, address: &str, push: &str) -> Result<()> {
    let ns = match push {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        _ => return Ok(()),
    };
    repo.looking(|| {
        let copies = if ns == Ns::Meta { build_copies(repo)? } else { Copies::default() };
        publishable(repo, address, &outgoing(repo, ns, &copies)?)
    })
}

/// (ref there, commit) of the journals the remote does not have as they are here, or will be once `copies` are stored.
fn outgoing(repo: &Repo, ns: Ns, copies: &Copies) -> Result<Vec<(String, String)>> {
    let todo = lacking(repo);
    let named = |s: String, c: String| (format!("{}{s}", ns.local()), c);
    if ns == Ns::Full {
        return Ok(todo.into_iter().map(|(s, c)| named(s, c)).collect());
    }
    let Some(ids) = Ids::existing(repo) else { return Ok(vec![]) };
    // (only the copies made here: nothing is sent on from others, or from the copies of an older spruce)
    let made = Made::read(repo);
    let copy = |s: &String| copies.made.0.get(s).or_else(|| made.0.get(s)).map(|m| m.copy.clone());
    let todo = todo.keys().filter_map(|s| Some((ids.id(Kind::Session, s), copy(s)?)));
    let tracked = list(repo, &ns.tracking(repo));
    Ok(todo.filter(|(s, c)| tracked.get(s) != Some(c)).map(|(s, c)| named(s, c)).collect())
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
    let mode = &mode(repo);
    let mut res = match store::active(repo) {
        Ok(Store::Project) => {
            let mut res = repo.publishing(|| push_to(repo, &repo.remote, repo.has_remote(), None))?;
            res["source"] = json!(store::NORMAL);
            return Ok(res);
        }
        Ok(Store::Local(_)) => return Ok(json!({ "pushed": false, "mode": mode, "source": store::LOCAL })),
        Ok(Store::Remote(r)) => {
            // (a repository of its own, chosen in the personal config: `records = "local"` is not about it)
            let idle = mode == "none" || repo.opts.local_records || !r.exists();
            let mut res = match if idle { Ok(String::new()) } else { address(repo, &r) } {
                Ok(to) => push_to(&r.repo, &to, !idle, Some(mode)).inspect_err(|e| {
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
/// error. `push`: the policy; `None`: the one for the project's remote.
fn push_to(repo: &Repo, address: &str, reachable: bool, push: Option<&str>) -> Result<Value> {
    repo.holding(|| match prepare(repo, address, reachable, push)? {
        Outgoing::Nothing(answer) => Ok(answer),
        Outgoing::Journals(ns, todo) => send(repo, address, ns, &todo),
    })
}

/// What a push of journals sends, or its answer when there is nothing to send.
enum Outgoing {
    Nothing(Value),
    Journals(Ns, Vec<(String, String)>),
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
    /// The session as it is called here; the ref of a public copy has an identifier in its place.
    pub session: String,
    pub dst: String,
    pub from: Option<String>,
    pub to: String,
}

/// See [`Would`]. An error: safe mode would refuse them.
pub(crate) fn would_push(look: &Repo) -> Result<Would> {
    let nothing = |why: &str| Ok(Would::Nothing(why.into()));
    if mode(look) == "none" {
        return nothing("journal.push is \"none\"");
    }
    let store = match store::active(look) {
        Ok(Store::Local(_)) => return nothing("journal.mode is \"local\""),
        Ok(Store::Project) if look.local_records() => {
            return nothing("records are local, and journals stay with them");
        }
        Ok(Store::Project) if !look.has_remote() => return nothing("there is no remote"),
        Ok(Store::Project) if !something(look) => return nothing("the destination has all of them"),
        Ok(Store::Project) => None,
        Ok(Store::Remote(_)) if look.opts.local_records => {
            return nothing("records are local, and journals stay with them");
        }
        Ok(Store::Remote(r)) if !r.exists() => return nothing("nothing was recorded yet"),
        Ok(Store::Remote(r)) => match address(look, &r) {
            Ok(to) => {
                let q = Quarantine::new(&r.repo.git)?;
                Some((r.repo.aside(&q), q, to))
            }
            Err(e) => return Ok(Would::Fail(dest::scrub(&e.message))),
        },
        Err(e) => return Ok(Would::Fail(dest::scrub(&e.message))),
    };
    let push = if store.is_some() { mode(look) } else { look.journal_policy().push };
    let ns = match push.as_str() {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        _ => return Ok(Would::Fail(unknown_push(&push))),
    };
    let (repo, to) = store.as_ref().map_or((look, look.remote.as_str()), |(r, _, to)| (r, to.as_str()));
    let copies = if ns == Ns::Meta { build_copies(repo)? } else { Copies::default() };
    let todo = outgoing(repo, ns, &copies)?;
    if todo.is_empty() {
        return nothing("the destination has all of them");
    }
    // what the sessions are called here
    let ids = if ns == Ns::Meta { Ids::existing(repo) } else { None };
    let named = |ids: Ids| list(repo, PREFIX).into_keys().map(|s| (ids.id(Kind::Session, &s), s)).collect();
    let names: BTreeMap<String, String> = ids.map(named).unwrap_or_default();
    let there = there(repo, to, ns);
    let (mut refs, mut refused) = (vec![], vec![]);
    for (dst, to) in &todo {
        let name = dst.strip_prefix(ns.local()).unwrap_or(dst);
        let session = names.get(name).map_or(name, String::as_str).to_string();
        match there.get(name) {
            Some(from) if from == to => {}
            Some(from) if !repo.git.is_ancestor(from, to) => refused.push(session),
            from => refs.push(Leaves { session, dst: dst.clone(), from: from.cloned(), to: to.clone() }),
        }
    }
    publishable(repo, to, &todo)?;
    Ok(Would::Send(Box::new(Leaving { ns, refs, refused, known: !there.is_empty(), store })))
}

fn unknown_push(push: &str) -> String {
    format!("unknown journal.push '{push}' (all | metadata | none)")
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
        Ok(match prepare(repo, &repo.remote, repo.has_remote(), None)? {
            Outgoing::Journals(ns, refs) => Along { ns, refs },
            Outgoing::Nothing(_) => none,
        })
    }

    /// They went with the branch: the answer of [`try_push`] for it.
    pub(crate) fn sent(&self, repo: &Repo) -> Value {
        track(repo, self.ns, self.refs.iter());
        json!({ "pushed": true, "mode": self.ns.mode(), "sessions": self.refs.len(),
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

fn prepare(repo: &Repo, address: &str, reachable: bool, push: Option<&str>) -> Result<Outgoing> {
    let nothing = |v: Value| Ok(Outgoing::Nothing(v));
    let known = push.map_or_else(|| mode(repo), String::from);
    if known == "none" || !reachable || repo.local_records() {
        return nothing(json!({ "pushed": false, "mode": known }));
    }
    if push.is_none() && !something(repo) {
        return nothing(json!({ "pushed": false, "mode": known, "sessions": 0 }));
    }
    let mode = push.map_or_else(|| repo.journal_policy().push, String::from);
    let ns = match mode.as_str() {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        _ => {
            return nothing(json!({ "pushed": false, "mode": mode, "error": unknown_push(&mode) }));
        }
    };
    if push.is_none() {
        repo.destination(); // (also when the policy does not depend on it: a person is told who can read this)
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
    let todo = outgoing(repo, ns, &copies)?;
    if todo.is_empty() {
        // (copies the remote has already)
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
    let mode = ns.mode();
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

/// Kinds of steps a public copy names. Any other word is one of a caller or of another spruce: [`OTHER`].
const KINDS: [&str; 19] = [
    "prompt",
    "message",
    "tool",
    "tool.call",
    "session.start",
    "session.end",
    "stop",
    "subagent.stop",
    "compact",
    "notification",
    "system",
    "usage",
    "snapshot",
    "undo",
    "restore",
    "run",
    "test",
    "note",
    OTHER,
];
const OTHER: &str = "other";

/// A step as others may read it, all of `event.json` in a public copy. The fields are named one by one: what an [`Event`]
/// gets later is not published until it is added here.
#[derive(Serialize)]
struct Public<'a> {
    format: u32,
    seq: u64,
    time: &'a str,
    session: &'a str,
    agent: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<&'a str>,
    #[serde(rename = "type")]
    kind: &'a str,
    changed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    keep: bool,
}

impl<'a> Public<'a> {
    fn of(e: &'a Event) -> Public<'a> {
        Public {
            format: e.format,
            seq: e.seq,
            time: &e.time,
            session: &e.session,
            agent: &e.agent,
            branch: e.branch.as_deref(),
            kind: &e.kind,
            changed: e.changed,
            keep: e.keep,
        }
    }
}

/// What a public copy keeps of a step: that there was one of this kind, when, and whether it changed files. No text, no
/// data, no snapshot; session, agent and branch are kept only when they are identifiers of a public copy already. `None`:
/// the step is left out (reasoning). The redactor is not needed any more: nothing is left to redact.
pub fn strip(e: &Event, _red: Option<&Redactor>) -> Option<Event> {
    publish(e, &Ids::reader(), "")
}

/// [`strip`] with the identifiers of this clone. A step on `main` names no branch.
fn publish(e: &Event, ids: &Ids, main: &str) -> Option<Event> {
    if e.kind == "thinking" {
        return None;
    }
    let branch = e.branch.as_deref().filter(|b| *b != main).map(|b| ids.id(Kind::Task, b)).filter(|b| !b.is_empty());
    Some(Event {
        format: e.format.min(journal::FORMAT),
        seq: e.seq,
        time: crate::anonymous::time(&e.time),
        session: ids.id(Kind::Session, &e.session),
        agent: ids.id(Kind::Agent, &e.agent),
        branch,
        kind: KINDS.iter().find(|k| **k == e.kind).unwrap_or(&OTHER).to_string(),
        summary: String::new(),
        data: Value::Null,
        snapshot: None,
        tree: None,
        changed: e.changed,
        keep: e.keep,
        // (whoever records a step gives it any text it likes)
        id: None,
    })
}

/// The steps of a journal as a public copy of it has them (those of one stay as they are).
pub(crate) fn published(evs: &[(String, Event)], ids: &Ids, main: &str) -> Vec<(String, Event)> {
    evs.iter().filter_map(|(c, e)| Some((c.clone(), publish(e, ids, main)?))).collect()
}

/// `event.json` of a public copy.
fn public_json(e: &Event) -> Result<String> {
    Ok(serde_json::to_string_pretty(&Public::of(e))?)
}

/// The commit of a journal ref is one of a public copy as this spruce makes them, by its raw text and its `event.json`.
pub(crate) fn is_public(commit: &str, event: &str) -> bool {
    let Ok(e) = serde_json::from_str::<Event>(event) else { return false };
    let Some(clean) = publish(&e, &Ids::reader(), "") else { return false };
    let Some((head, msg)) = commit.split_once("\n\n") else { return false };
    let who = crate::anonymous::who(ts_ms(&clean.time).div_euclid(1000).max(0));
    let people: Vec<&str> = head.lines().filter(|l| !l.starts_with("tree ") && !l.starts_with("parent ")).collect();
    public_json(&clean).is_ok_and(|text| text == event)
        && msg == format!("{}\n", clean.kind)
        && people == [format!("author {who}"), format!("committer {who}")]
        && head.lines().filter(|l| l.starts_with("parent ")).count() <= 1
}

/// Which journal each public copy of this clone was made from, and up to where: session → [`Copy`].
#[derive(Serialize, Deserialize, Default)]
struct Made(BTreeMap<String, Copy>);

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Copy {
    /// The commit of the full journal.
    source: String,
    /// The one of the copy made from it.
    copy: String,
}

fn made_file(repo: &Repo) -> std::path::PathBuf {
    repo.common_dir.join("spruce/public/journals.json")
}

impl Made {
    /// (one that cannot be read: the copies are made again, and come out the same)
    fn read(repo: &Repo) -> Made {
        std::fs::read(made_file(repo)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
}

/// The session is gone here: so is what was known of its public copy.
pub(crate) fn forget_copies<'a>(repo: &Repo, sessions: impl Iterator<Item = &'a String>) {
    let mut made = Made::read(repo);
    let before = made.0.len();
    sessions.for_each(|s| {
        made.0.remove(s);
    });
    if made.0.len() != before
        && let Ok(text) = serde_json::to_vec(&made)
    {
        let _ = journal::write_atomic(&made_file(repo), &text);
    }
}

/// Make the public copy of every local journal the remote does not already have in full, or extend it. Returns the number
/// of steps added.
pub fn build_meta(repo: &Repo) -> Result<usize> {
    repo.holding(|| build_copies(repo)?.store(repo))
}

/// Public copies that no ref names yet.
#[derive(Default)]
struct Copies {
    /// For `git fast-import`, which moves the refs too (safe mode off): (session, identifier, commit of the journal).
    stream: Vec<u8>,
    streamed: Vec<(String, String, String)>,
    /// The refs of the copies [`write_copy`] made (safe mode on, or only looking).
    moved: Vec<RefUpdate>,
    made: Made,
    added: usize,
}

impl Copies {
    /// Name them, all or none. Returns the number of events added.
    fn store(mut self, repo: &Repo) -> Result<usize> {
        // in a journal store: no prune comes between the objects and the refs that name them
        let _writing = match repo.git.target() {
            Target::Journal { .. } if !self.moved.is_empty() => Some(store::Writing::begin(&repo.common_dir)?),
            _ => None,
        };
        repo.update_local(&self.moved)?;
        if !self.stream.is_empty() {
            repo.git.run_input(&["fast-import", "--quiet", "--force"], Some(&self.stream))?;
            let now = list(repo, PUBLIC_PREFIX);
            for (session, id, source) in std::mem::take(&mut self.streamed) {
                if let Some(copy) = now.get(&id).cloned() {
                    self.made.0.insert(session, Copy { source, copy });
                }
            }
        }
        if !self.made.0.is_empty() {
            let mut all = Made::read(repo);
            all.0.extend(self.made.0);
            journal::write_atomic(&made_file(repo), &serde_json::to_vec(&all)?)?;
        }
        Ok(self.added)
    }
}

/// A commit of a public copy: the one of the full journal it is made from, its `event.json`, message and time.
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
        parent = Some(crate::anonymous::commit(repo, &tree, parent.as_deref(), msg, *when)?);
    }
    Ok(parent)
}

fn build_copies(repo: &Repo) -> Result<Copies> {
    let mut copies = Copies::default();
    // (not of those the remote has whole: pushed when they could be)
    let todo = lacking(repo);
    if todo.is_empty() {
        return Ok(copies);
    }
    let (ids, made, now) = (Ids::of(repo)?, Made::read(repo), list(repo, PUBLIC_PREFIX));
    for (s, tip) in &todo {
        let id = ids.id(Kind::Session, s);
        let old = now.get(&id);
        // only a copy known to be made from this very journal is continued: no other parent is ever taken
        let last = made.0.get(s).filter(|m| old == Some(&m.copy));
        if last.is_some_and(|m| m.source == *tip) {
            continue;
        }
        let (mut parent, range) = match last {
            Some(m) if repo.git.is_ancestor(&m.source, tip) => (Some(m.copy.clone()), format!("{}..{tip}", m.source)),
            _ => (None, tip.clone()),
        };
        let mut events = vec![];
        for (c, e) in journal::read_events_at(repo, &range)? {
            let Some(e) = publish(&e, &ids, &repo.main) else { continue };
            let when = ts_ms(&e.time).div_euclid(1000).max(0);
            events.push((c, public_json(&e)?, format!("{}\n", e.kind), when));
        }
        copies.added += events.len();
        if events.is_empty() {
            // (nothing but steps that are left out)
            if let Some(copy) = parent {
                copies.made.0.insert(s.clone(), Copy { source: tip.clone(), copy });
            }
            continue;
        }
        let refname = format!("{PUBLIC_PREFIX}{id}");
        // (`git fast-import` moves the refs too: not when they are only looked at)
        if repo.is_safe() || repo.git.scratch() {
            let copy = write_copy(repo, &events, parent)?;
            copies.made.0.extend(copy.clone().map(|copy| (s.clone(), Copy { source: tip.clone(), copy })));
            copies.moved.push(RefUpdate { src: copy, dst: refname, expect: old.cloned() });
            continue;
        }
        // (without `from` the first commit has no parent, whatever the ref names now)
        for (_, body, msg, when) in &events {
            let who = crate::anonymous::who(*when);
            let from = parent.take().map(|p| format!("from {p}\n")).unwrap_or_default();
            let head = format!("commit {refname}\ncommitter {who}\ndata {}\n{msg}\n{from}", msg.len());
            copies.stream.extend_from_slice(head.as_bytes());
            let file = format!("M 100644 inline event.json\ndata {}\n{body}\n\n", body.len());
            copies.stream.extend_from_slice(file.as_bytes());
        }
        copies.streamed.push((s.clone(), id, tip.clone()));
    }
    Ok(copies)
}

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

use crate::error::Result;
use crate::journal::{self, Event, PREFIX};
use crate::journal_dest as dest;
use crate::journal_store::{self as store, Mode, RemoteStore, Store};
use crate::redact::{Redactor, walk_strings};
use crate::repo::Repo;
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

fn tracking_refspecs(repo: &Repo) -> Vec<String> {
    BOTH.iter().map(|ns| format!("+{}*:{}*", ns.local(), ns.tracking(repo))).collect()
}

/// Journals come with every fetch of `repo` (a project whose journals are its own, or a journal store).
fn fetched(repo: &Repo) -> bool {
    repo.config.journal.fetch == "all" && store::in_project(repo)
}

/// Refspecs to add to every fetch (and to `remote.<name>.fetch` on clone/init) when `journal.fetch = "all"` and
/// journals are the project's.
pub fn fetch_refspecs(repo: &Repo) -> Vec<String> {
    if fetched(repo) { tracking_refspecs(repo) } else { vec![] }
}

/// With journals kept outside the project: take the journal refspecs an earlier `spruce init` or `clone` wrote out of
/// `remote.<name>.fetch`, so that a plain `git fetch` brings none either. Every other value stays as it is.
pub(crate) fn drop_refspecs(repo: &Repo) {
    if !matches!(store::mode(repo), Ok(Mode::Local | Mode::Remote)) {
        return;
    }
    let key = format!("remote.{}.fetch", repo.remote);
    let ours = tracking_refspecs(repo);
    let stale = |v: &str| ours.iter().any(|o| o == v);
    let known = match repo.git.config_cached() {
        Some(list) => list.iter().any(|(k, v)| *k == key && stale(v)),
        None => repo.git.run(&["config", "--get-all", &key]).is_ok_and(|out| out.lines().any(stale)),
    };
    for spec in ours.iter().filter(|_| known) {
        // fails when there is no such value (any more): then there is nothing to remove
        let _ = repo.git.run(&["config", "--local", "--fixed-value", "--unset-all", &key, spec]);
    }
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
    if repo.config.journal.push == "none" || !r.exists() {
        return 0;
    }
    let tracked = list_all(&r.repo, &BOTH.map(|ns| ns.tracking(&r.repo)));
    let sources = if repo.config.journal.push == "metadata" { meta_sources(&r.repo) } else { BTreeMap::new() };
    list(&r.repo, PREFIX)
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
    drop_refspecs(repo);
    let mode = &repo.config.journal.push;
    let mut res = match store::active(repo) {
        Ok(Store::Project) => {
            let mut res = push_to(repo, &repo.remote, repo.has_remote());
            res["source"] = json!(store::NORMAL);
            return res;
        }
        Ok(Store::Local(_)) => return json!({ "pushed": false, "mode": mode, "source": store::LOCAL }),
        Ok(Store::Remote(r)) => {
            let idle = mode == "none" || repo.opts.local_records || !r.exists();
            let res = match if idle { Ok(String::new()) } else { address(repo, &r) } {
                Ok(to) => push_to(&r.repo, &to, !idle),
                Err(e) => json!({ "pushed": false, "mode": mode, "error": e.message }),
            };
            let mut res = res;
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
    if let Some(e) = res["error"].as_str() {
        repo.journal_warning(format!("journals were not pushed (what is recorded is kept for the next push): {e}"));
        res["pending"] = json!(true);
    }
    res
}

/// Push the journals in the refs of `repo` to `address`.
fn push_to(repo: &Repo, address: &str, reachable: bool) -> Value {
    let mode = repo.config.journal.push.clone();
    let ns = match mode.as_str() {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        "none" => return json!({ "pushed": false, "mode": mode }),
        _ => {
            return json!({ "pushed": false, "mode": mode,
                           "error": format!("unknown journal.push '{mode}' (all | metadata | none)") });
        }
    };
    if !reachable || repo.opts.local_records {
        return json!({ "pushed": false, "mode": mode });
    }
    if ns == Ns::Meta
        && let Err(e) = build_meta(repo)
    {
        return json!({ "pushed": false, "mode": mode, "error": e.message });
    }
    let (local, tracked) = (list(repo, ns.local()), list(repo, &ns.tracking(repo)));
    let todo: Vec<&String> = local.iter().filter(|(s, c)| tracked.get(*s) != Some(*c)).map(|(s, _)| s).collect();
    if todo.is_empty() {
        return json!({ "pushed": false, "mode": mode, "sessions": 0 });
    }
    let mut args: Vec<String> = vec!["push".into(), "--porcelain".into()];
    if address != repo.remote {
        // settings of the person's git that would send more than the journals named here
        args.extend(["--no-follow-tags", "--recurse-submodules=no", "--no-signed"].map(String::from));
    }
    args.push(address.to_string());
    args.extend(todo.iter().map(|s| format!("{p}{s}:{p}{s}", p = ns.local())));
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match repo.git.output(&a, None) {
        Ok(o) => o,
        Err(e) => return json!({ "pushed": false, "mode": mode, "error": e.message }),
    };
    // porcelain lines: "<flag>\t<src>:<dst>\t<summary>"; ' ' '+' '*' '=' mean the remote has our ref now
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut done = vec![];
    for l in stdout.lines() {
        let mut parts = l.splitn(3, '\t');
        let (Some(flag), Some(spec)) = (parts.next(), parts.next()) else { continue };
        let dst = spec.split(':').nth(1).unwrap_or("");
        if matches!(flag, " " | "+" | "*" | "=")
            && let Some(s) = dst.strip_prefix(ns.local())
            && let Some(c) = local.get(s)
        {
            done.push(format!("update {}{s} {c}", ns.tracking(repo)));
        }
    }
    apply_ref_cmds(repo, &done);
    let mut res = json!({ "pushed": !done.is_empty(), "mode": mode, "sessions": done.len() });
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        res["error"] = json!(if err.is_empty() { "journal push rejected".to_string() } else { err });
    }
    res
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
    let cfg = &repo.config.journal;
    let red = if cfg.redact { Some(Redactor::new(&cfg.redact_patterns)?) } else { None };
    let remote_full = list(repo, &Ns::Full.tracking(repo));
    let metas = meta_sources(repo);
    let mut stream: Vec<u8> = vec![];
    let mut added = 0;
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
        for (c, e) in journal::read_events_at(repo, &range)? {
            let Some(e) = strip(&e, red.as_ref()) else { continue };
            let body = serde_json::to_string_pretty(&e)?;
            let msg = format!("{}: {}\n\n{SOURCE}{c}\n", e.kind, e.summary);
            let when = ts_ms(&e.time).div_euclid(1000).max(0);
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
    }
    if !stream.is_empty() {
        repo.git.run_input(&["fast-import", "--quiet", "--force"], Some(&stream))?;
    }
    Ok(added)
}

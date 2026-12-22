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

use crate::error::{Error, Result};
use crate::journal::{self, Event, PREFIX};
use crate::redact::{Redactor, walk_strings};
use crate::repo::{RefUpdate, Repo};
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

/// Refspecs to add to every fetch (and to `remote.<name>.fetch` on clone/init) when `journal.fetch = "all"`.
pub fn fetch_refspecs(repo: &Repo) -> Vec<String> {
    if repo.config.journal.fetch == "all" { tracking_refspecs(repo) } else { vec![] }
}

/// Remote-tracking journal refs before a fetch; `None` when journals are not fetched.
pub struct Tracked(Option<Vec<BTreeMap<String, String>>>);

pub fn before_fetch(repo: &Repo) -> Tracked {
    let prefixes: Vec<String> = BOTH.iter().map(|ns| ns.tracking(repo)).collect();
    Tracked((repo.config.journal.fetch == "all").then(|| list_all(repo, &prefixes)))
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
    let before = before_fetch(repo);
    let mut args: Vec<String> = ["fetch", "--prune", "--quiet", &repo.remote].map(String::from).to_vec();
    args.extend(tracking_refspecs(repo));
    repo.git.run_owned(&args)?;
    after_fetch(repo, before);
    Ok(())
}

// ---- push ----

/// Push journals as `journal.push` says: `all` the full journals, `metadata` the stripped copies, `none` nothing.
/// Only sessions that changed since the last push or fetch are sent; never forced.
pub fn push(repo: &Repo) -> Value {
    let refused = |e: Error| {
        let mode = &repo.config.journal.push;
        json!({ "pushed": false, "mode": mode, "error": e.message, "safe": e.data["safe"] })
    };
    try_push(repo).unwrap_or_else(refused)
}

/// Safe mode: the journals the next push would send, all of them, may be published. Asked before the code they
/// belong to is.
pub(crate) fn check(repo: &Repo) -> Result<()> {
    let ns = match repo.config.journal.push.as_str() {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        _ => return Ok(()),
    };
    if !repo.is_safe() || !repo.has_remote() || repo.opts.local_records {
        return Ok(());
    }
    // (the copies made to be looked at are held back with the rest of the operation; no ref names them yet)
    crate::safe::only_refusal(repo.holding(|| {
        let copies = if ns == Ns::Meta { build_copies(repo)?.moved } else { vec![] };
        publishable(repo, &outgoing(repo, ns, &copies))
    }))
    .map(|_| ())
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

fn publishable(repo: &Repo, refs: &[(String, String)]) -> Result<()> {
    let up = |(r, c): &(String, String)| RefUpdate { src: Some(c.clone()), dst: r.clone(), expect: None };
    let ups: Vec<RefUpdate> = refs.iter().map(up).collect();
    crate::safe::history::publish(repo, Some(&repo.remote), &ups, "journal push")
}

/// [`push`], with a refusal of safe mode as an error (nothing was sent then, and nothing written here).
pub(crate) fn try_push(repo: &Repo) -> Result<Value> {
    repo.holding(|| try_push_held(repo))
}

fn try_push_held(repo: &Repo) -> Result<Value> {
    let mode = repo.config.journal.push.clone();
    let ns = match mode.as_str() {
        "all" => Ns::Full,
        "metadata" => Ns::Meta,
        "none" => return Ok(json!({ "pushed": false, "mode": mode })),
        _ => {
            return Ok(json!({ "pushed": false, "mode": mode,
                              "error": format!("unknown journal.push '{mode}' (all | metadata | none)") }));
        }
    };
    if !repo.has_remote() || repo.opts.local_records {
        return Ok(json!({ "pushed": false, "mode": mode }));
    }
    // a failure is told in the answer, safe mode's refusal is an error
    let failed = |e: Error| match crate::safe::is_refusal(&e) {
        true => Err(e),
        false => Ok(json!({ "pushed": false, "mode": mode, "error": e.message })),
    };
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
        return Ok(json!({ "pushed": false, "mode": mode, "sessions": 0 }));
    }
    if let Err(e) = publishable(repo, &todo).and_then(|()| copies.store(repo)) {
        return failed(e);
    }
    let mut args: Vec<String> = ["push", "--porcelain", &repo.remote].map(String::from).to_vec();
    // by commit: what was checked is what is sent, whatever the ref says by now
    args.extend(todo.iter().map(|(r, c)| format!("{c}:{r}")));
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match repo.git.vetted().output(&a, None) {
        Ok(o) => o,
        Err(e) => return failed(e),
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
            && let Some((_, c)) = todo.iter().find(|(r, _)| r == dst)
        {
            done.push(format!("update {}{s} {c}", ns.tracking(repo)));
        }
    }
    apply_ref_cmds(repo, &done);
    let mut res = json!({ "pushed": !done.is_empty(), "mode": mode, "sessions": done.len() });
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let err = repo.guard.as_ref().map_or(err.clone(), |g| g.scrub(&err));
        res["error"] = json!(if err.is_empty() { "journal push rejected".to_string() } else { err });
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
    /// The refs of the copies [`write_copy`] made (safe mode on).
    moved: Vec<RefUpdate>,
    added: usize,
}

impl Copies {
    /// Name them, all or none. Returns the number of events added.
    fn store(self, repo: &Repo) -> Result<usize> {
        repo.update_local(&self.moved)?;
        if !self.stream.is_empty() {
            repo.git.run_input(&["fast-import", "--quiet", "--force"], Some(&self.stream))?;
        }
        Ok(self.added)
    }
}

/// Safe mode's part of [`build_meta`]: the commits of one copy written here, as `git fast-import` would make them,
/// each checked first.
fn write_copy(repo: &Repo, events: &[(String, String, i64)], mut parent: Option<String>) -> Result<Option<String>> {
    for (body, msg, when) in events {
        repo.check_record("event.json", body.as_bytes(), msg)?;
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
            if repo.is_safe() {
                events.push((body, msg, when));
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

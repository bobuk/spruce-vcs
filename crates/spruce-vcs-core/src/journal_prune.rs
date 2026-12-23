//! `spruce journal prune` (drop journals of finished work) and `spruce journal stats`.
//!
//! A prune works on one journal source ([`crate::journal_store`]): the active one, or another one of this clone. With
//! `--remote` it is always the active one, on its own remote: the project's with `journal.mode = "normal"`, the
//! journal repository with `remote`.

use crate::anonymous::{Ids, Kind};
use crate::error::{Error, GENERAL, LOCKED, Result, USAGE};
use crate::journal::{self, PREFIX};
use crate::journal_cache::{self as cache, Want};
use crate::journal_dest as dest;
use crate::journal_spool::Spool;
use crate::journal_store::{self as store, Left, LocalStore, Removed, Store};
use crate::journal_sync::{self as sync, BOTH, META_PREFIX, Ns};
use crate::meta::{self, Status};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::ts_ms;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub const DEFAULT_AGE: &str = "30d";

/// How long a prune waits for those who publish steps.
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

/// (ref, commit) pairs.
type Refs = Vec<(String, String)>;

/// A session and what prune thinks of it.
struct Verdict {
    session: String,
    /// Local refs (both kinds) and, with `--remote`, remote-tracking refs: (ref, commit).
    local: Refs,
    tracking: Refs,
    branches: Vec<String>,
    last: String,
    events: usize,
    /// The steps that wait to be published (their names in the queue).
    waiting: Vec<String>,
    /// Why the session stays; `None` = prunable.
    keep: Option<String>,
}

impl Verdict {
    fn json(&self) -> Value {
        json!({ "session": self.session, "branches": self.branches, "last": self.last, "events": self.events,
                "pending": self.waiting.len(), "on_remote": !self.tracking.is_empty(), "reason": self.keep })
    }
}

/// Look at every session of `from` that has a local journal (and, with `remote`, every session the remote has).
/// A session is prunable when each task branch it worked on is merged or closed and nothing happened in it
/// for `limit_ms`. Events on main or outside a branch don't hold a session back; an unknown branch does.
/// Steps that wait to be published count as the session's own.
fn evaluate(repo: &Repo, from: &Store, remote: bool, limit_ms: i64) -> Vec<Verdict> {
    let mut waiting: BTreeMap<String, Vec<(String, journal::Event)>> = BTreeMap::new();
    for (entry, step) in Spool::of(repo, from).steps(None) {
        waiting.entry(step.session.clone()).or_default().push((entry.name, step.event(None, None, false)));
    }
    if let Store::Local(l) = from {
        let all = l.sessions().unwrap_or_default();
        let found = all.into_iter().map(|(s, _)| {
            let evs = l.events(&s).unwrap_or_default();
            (s, vec![], vec![], vec![evs])
        });
        return judge(repo, found, waiting, limit_ms);
    }
    let Some(j) = from.refs_repo(repo) else { return judge(repo, std::iter::empty(), waiting, limit_ms) };
    let mut refs: BTreeMap<String, (Refs, Refs)> = BTreeMap::new();
    let mut lists = sync::list_all(j, &BOTH.map(|ns| ns.local().to_string()));
    lists.extend(sync::list_all(j, &BOTH.map(|ns| ns.tracking(j))));
    // the public copies of journals that are here: they go with the journal and say nothing it does not
    let ids = Ids::existing(j);
    let own: BTreeMap<String, String> =
        ids.iter().flat_map(|i| lists[0].keys().map(|s| (i.id(Kind::Session, s), s.clone()))).collect();
    let mut copies: BTreeMap<String, (Refs, Refs)> = BTreeMap::new();
    for (id, c) in sync::list(j, sync::PUBLIC_PREFIX) {
        if let Some(s) = own.get(&id) {
            copies.entry(s.clone()).or_default().0.push((format!("{}{id}", sync::PUBLIC_PREFIX), c));
        }
    }
    let mut lists = lists.into_iter();
    for (ns, list) in BOTH.iter().zip(lists.by_ref()) {
        for (s, c) in list {
            refs.entry(s.clone()).or_default().0.push((format!("{}{s}", ns.local()), c));
        }
    }
    for (ns, list) in BOTH.iter().zip(lists) {
        let prefix = ns.tracking(j);
        for (s, c) in list {
            if let Some(session) = own.get(&s).filter(|_| *ns == Ns::Meta) {
                copies.entry(session.clone()).or_default().1.push((format!("{prefix}{s}"), c));
                continue;
            }
            // without --remote, tracking refs only add evidence for sessions we have locally
            if remote || refs.contains_key(&s) {
                refs.entry(s.clone()).or_default().1.push((format!("{prefix}{s}"), c));
            }
        }
    }
    let wants: Vec<Want> = refs
        .values()
        .flat_map(|(local, tracking)| local.iter().chain(tracking))
        .map(|(r, c)| Want { refname: r.clone(), commit: c.clone(), seq: None })
        .collect();
    let mut events = cache::read(j, &wants).into_iter();
    let found = refs.into_iter().map(|(s, (local, tracking))| {
        let evs = events.by_ref().take(local.len() + tracking.len()).map(|e| e.unwrap_or_default()).collect();
        (s, local, tracking, evs)
    });
    let mut all = judge(repo, found, waiting, limit_ms);
    for v in &mut all {
        if let Some((local, tracking)) = copies.remove(&v.session) {
            v.local.extend(local);
            v.tracking.extend(tracking);
        }
    }
    all
}

/// The verdicts on sessions: (session, local refs, tracking refs, the events of each of its journals), and the steps
/// that wait, of these and of others.
fn judge(
    repo: &Repo,
    found: impl Iterator<Item = (String, Refs, Refs, Vec<journal::Events>)>,
    mut waiting: BTreeMap<String, Vec<(String, journal::Event)>>,
    limit_ms: i64,
) -> Vec<Verdict> {
    let now = chrono::Utc::now().timestamp_millis();
    // every record at once; when one of them cannot be read, each by itself
    let all: std::cell::OnceCell<Option<BTreeMap<String, Status>>> = Default::default();
    let all = || {
        let list = || {
            let mut all: BTreeMap<String, Status> =
                meta::list(&repo.git).ok()?.into_iter().map(|(m, _)| (m.name, m.status)).collect();
            // (a public copy of a journal that was pruned here names this clone's tasks as others see them)
            if let Some(ids) = Ids::existing(repo) {
                let named: Vec<(String, Status)> = all.iter().map(|(n, s)| (ids.id(Kind::Task, n), *s)).collect();
                all.extend(named);
            }
            Some(all)
        };
        all.get_or_init(list).as_ref()
    };
    let mut status: BTreeMap<String, Option<Status>> = BTreeMap::new();
    let found: Vec<_> = found.collect();
    let mut queued: Vec<String> = waiting.keys().cloned().collect();
    queued.retain(|s| !found.iter().any(|(f, ..)| f == s));
    let found = found.into_iter().chain(queued.into_iter().map(|s| (s, vec![], vec![], vec![])));
    found
        .map(|(session, local, tracking, mut journals)| {
            let queued = waiting.remove(&session).unwrap_or_default();
            let (waiting, queued): (Vec<String>, Vec<(String, journal::Event)>) =
                queued.into_iter().map(|(n, e)| (n.clone(), (n, e))).unzip();

            let (mut branches, mut last, mut events, mut kept) = (BTreeSet::new(), (i64::MIN, String::new()), 0, false);
            for evs in &journals {
                events = events.max(evs.len());
            }
            journals.push(std::sync::Arc::new(queued));
            for evs in journals {
                for (_, e) in evs.iter() {
                    kept |= e.keep;
                    if let Some(b) = e.branch.as_ref().filter(|b| **b != repo.main) {
                        branches.insert(b.clone());
                    }
                    let t = ts_ms(&e.time);
                    if t > last.0 {
                        last = (t, e.time.clone());
                    }
                }
            }
            let mut keep = kept.then(|| "marked keep".to_string());
            for b in branches.iter().filter(|_| keep.is_none()) {
                let st = *status.entry(b.clone()).or_insert_with(|| match all() {
                    Some(all) => all.get(b).copied(),
                    None => meta::read(&repo.git, b).ok().flatten().map(|(m, _)| m.status),
                });
                keep = match st {
                    Some(Status::Merged | Status::Closed) => continue,
                    Some(Status::Open) => Some(format!("branch {b} is open")),
                    None => Some(format!("branch {b} is unknown here")),
                };
                break;
            }
            if keep.is_none() && events == 0 && waiting.is_empty() {
                keep = Some("no readable events".into());
            }
            if keep.is_none() && now - last.0 < limit_ms {
                keep = Some(format!("active since {}", last.1));
            }
            let branches = branches.into_iter().collect();
            Verdict { session, local, tracking, branches, last: last.1, events, waiting, keep }
        })
        .collect()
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
fn incomplete(left: &[Left]) -> Error {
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
    // where `--remote` deletes
    let mut address = repo.remote.clone();
    match &from {
        Store::Local(_) if remote => {
            return Err(Error::new(USAGE, "no_journal_remote", "journals of the source 'local' are on no remote")
                .next("spruce journal prune"));
        }
        Store::Remote(r) if remote => {
            if repo.has_remote() {
                repo.fetch_soft()?;
            }
            sync::fetch_store(repo, r)?;
            address = sync::address(repo, r)?;
        }
        Store::Project if remote => {
            repo.fetch()?;
            sync::fetch_tracking(repo)?;
        }
        _ if repo.has_remote() => {
            repo.fetch_soft()?; // fresh branch statuses when online
        }
        _ => {}
    }
    let name = match source {
        Some(_) => format!(" --journal-source {}", from.id()),
        None => String::new(),
    };
    let verdicts = evaluate(repo, &from, remote, limit);
    let (prune, kept): (Vec<&Verdict>, Vec<&Verdict>) = verdicts.iter().partition(|v| v.keep.is_none());
    let mut state_removed = 0;
    // an earlier prune may have left something, also when there is nothing to prune now
    let unfinished = if dry_run { None } else { from.unfinished(repo) };
    let work = !dry_run && (!prune.is_empty() || unfinished.is_some());
    // the sessions whose other files go too: never of one that has a journal
    let mut taken: BTreeSet<String> = unfinished.into_iter().flatten().collect();
    taken.extend(prune.iter().map(|v| v.session.clone()));
    let begin = || from.prune_begins(repo, &prune.iter().map(|v| v.session.as_str()).collect::<Vec<_>>());
    let spool = Spool::of(repo, &from);
    // from here to the end nobody publishes a step that waits: one that was read before would bring its session back
    let turn = || -> Result<Option<std::fs::File>> {
        let changed = || {
            Error::new(LOCKED, "locked", "some journals changed while pruning")
                .next(format!("spruce journal prune{name}"))
        };
        if spool.entries(None)?.is_empty() && !spool.pending().is_dir() {
            return Ok(None);
        }
        let turn = spool.publishing(PATIENCE)?.ok_or_else(changed)?;
        for v in &prune {
            let now: Vec<String> = spool.entries(Some(&v.session))?.into_iter().map(|e| e.name).collect();
            if now != v.waiting {
                return Err(changed());
            }
        }
        Ok(Some(turn))
    };
    // the steps of the pruned sessions that wait, and those an earlier prune did not get to
    let drop_waiting = |taken: &BTreeSet<String>| -> Vec<Left> {
        let mut names: Vec<String> = prune.iter().flat_map(|v| v.waiting.clone()).collect();
        for s in taken {
            let all = spool.entries(Some(s)).unwrap_or_default().into_iter().map(|e| e.name);
            names.extend(all.filter(|n| from.pruned_after(repo, s, &spool.pending().join(n))));
        }
        spool.forget(repo, &from, &names)
    };
    // what is left is told after everything else was tried
    let mut cleared = Ok(Removed::default());
    if let Store::Local(l) = &from
        && work
    {
        let _alone = turn()?;
        begin()?;
        let left = drop_waiting(&taken);
        let gone: Vec<(String, u64)> =
            prune.iter().filter(|v| v.events > 0).map(|v| (v.session.clone(), v.events as u64)).collect();
        cleared = l.remove(repo, &gone).map(|mut r| {
            r.left.extend(left);
            r
        });
    }
    if from.refs_repo(repo).is_none() && matches!(from, Store::Remote(_)) && work {
        // nothing but steps that wait
        let _alone = turn()?;
        begin()?;
        cleared = Ok(Removed { moved: false, left: drop_waiting(&taken) });
    }
    if let Some(j) = from.refs_repo(repo).filter(|_| work) {
        if remote {
            // one atomic push deletes them all, each only if the remote still has what we judged
            let mut args: Vec<String> = ["push", "--atomic", "--quiet"].map(String::from).to_vec();
            if !from.is_project() {
                args.extend(["--no-follow-tags", "--recurse-submodules=no", "--no-signed"].map(String::from));
            }
            args.push(address);
            let mut dels = vec![];
            for v in &prune {
                for (tr, c) in &v.tracking {
                    let dst = BOTH
                        .iter()
                        .find_map(|ns| tr.strip_prefix(&ns.tracking(j)).map(|s| format!("{}{s}", ns.local())))
                        .unwrap_or_default();
                    args.push(format!("--force-with-lease={dst}:{c}"));
                    dels.push(format!(":{dst}"));
                }
            }
            if !dels.is_empty() {
                args.extend(dels);
                // only deletes: nothing is published
                j.git.vetted().run_owned(&args).map_err(|e| {
                    let e = if from.is_project() { e } else { dest::scrub_error(e) };
                    if e.slug == "remote_moved" {
                        e.next(format!("spruce journal prune --remote --older-than {age}"))
                    } else {
                        e
                    }
                })?;
            }
        }
        let alone = turn()?;
        begin()?;
        // local journals only if nobody wrote to them meanwhile; tracking refs are mirrors (the push may have
        // dropped them already)
        let mut cmds: Vec<String> =
            prune.iter().flat_map(|v| &v.local).map(|(r, c)| format!("delete {r} {c}")).collect();
        if remote {
            cmds.extend(prune.iter().flat_map(|v| &v.tracking).map(|(r, _)| format!("delete {r}")));
        }
        if !sync::apply_ref_cmds(j, &cmds) {
            return Err(Error::new(LOCKED, "locked", "some journal refs changed while pruning")
                .next(format!("spruce journal prune{name}")));
        }
        let mut left = drop_waiting(&taken);
        drop(alone);
        if let Store::Remote(r) = &from {
            left.extend(r.sweep(repo)?);
        }
        cleared = Ok(Removed { moved: false, left });
    }
    if work {
        taken.retain(|s| !store::known(repo, &from, s));
        let dirs = git_dirs(repo);
        let mut files: Vec<PathBuf> = taken.iter().flat_map(|s| state_files(&dirs, from.id(), s)).collect();
        state_removed = files.len();
        if let Some(j) = from.refs_repo(repo) {
            files.extend(taken.iter().map(|s| crate::search::cache_file(j, s)));
            files.extend(cache::files_of(j, taken.iter()));
            sync::forget_copies(j, taken.iter());
        }
        let rest = store::erase(files);
        let mut cleared = cleared?;
        cleared.left.extend(rest);
        if !cleared.left.is_empty() {
            return Err(incomplete(&cleared.left).next(format!("spruce journal prune{name}")));
        }
        from.prune_ends(repo);
        if cleared.moved {
            return Err(Error::new(LOCKED, "locked", "some journals changed while pruning")
                .next(format!("spruce journal prune{name}")));
        }
    }
    let still_on_remote = if remote { 0 } else { prune.iter().filter(|v| !v.tracking.is_empty()).count() };
    let verb = if dry_run { "would prune" } else { "pruned" };
    let mut human = format!(
        "{verb} {} journal session(s){}{}, kept {} (older than {age}, every branch merged or closed)\n",
        prune.len(),
        if from.is_project() { String::new() } else { format!(" of {}", from.id()) },
        if remote { " here and on the remote" } else { "" },
        kept.len()
    );
    for v in &prune {
        let br = if v.branches.is_empty() { "-".into() } else { v.branches.join(",") };
        human.push_str(&format!("  {verb:<11} {}  {br}  last {}  {} events\n", v.session, v.last, v.events));
    }
    for v in &kept {
        human.push_str(&format!("  {:<11} {}  {}\n", "kept", v.session, v.keep.as_deref().unwrap_or("")));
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
                "state_files_removed": state_removed, "still_on_remote": still_on_remote }),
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

/// Bytes of a store's journals: (all, those of the metadata copies).
fn sizes(repo: &Repo, from: &Store) -> (u64, u64) {
    if let Store::Local(l) = from {
        return (LocalStore::size(l), 0);
    }
    let Some(j) = from.refs_repo(repo) else { return (0, 0) };
    let (full, meta) = (PREFIX.trim_end_matches('/'), META_PREFIX.trim_end_matches('/'));
    let public = sync::PUBLIC_PREFIX.trim_end_matches('/');
    (disk_usage(j, &[full, meta, public]), disk_usage(j, &[meta, public]))
}

/// Disk usage of objects reachable from `globs` and not from code (branches, main, metadata, marks).
fn disk_usage(repo: &Repo, globs: &[&str]) -> u64 {
    let mut args: Vec<String> = vec!["rev-list".into(), "--objects".into(), "--disk-usage".into()];
    args.extend(globs.iter().map(|g| format!("--glob={g}")));
    args.extend(
        ["--not", "--branches", "--remotes", "--tags", "--glob=refs/spruce/branches", "--glob=refs/marks"]
            .map(String::from),
    );
    repo.git.run_owned(&args).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

fn human_size(b: u64) -> String {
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
        let old = evaluate(repo, &from, false, limit).iter().filter(|v| v.keep.is_none()).count();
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

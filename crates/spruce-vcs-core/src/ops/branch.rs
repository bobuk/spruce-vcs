use super::{cleanup_local, work};
use crate::agent_landing::{self, AgentLanding};
use crate::error::{CONFLICT, DIRTY, Error, NETWORK, Result, USAGE};
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::{first_line, now, rand_hex, short, slug};
use serde_json::{Value, json};
use std::path::PathBuf;

pub(crate) fn summary_key(name: &str) -> String {
    format!("branch.{name}.sprucesummary")
}

pub(crate) fn taken(repo: &Repo, name: &str) -> bool {
    repo.git.rev(&meta_ref(name)).is_some() || repo.local_head(name).is_some() || repo.remote_head(name).is_some()
}

pub fn start(
    repo: &Repo,
    summary: Vec<String>,
    name: Option<String>,
    worktree: bool,
    dir: Option<PathBuf>,
) -> Result<Out> {
    start_in(repo, &summary.join(" "), name, worktree, dir)
}

pub fn start_in(repo: &Repo, summary: &str, name: Option<String>, worktree: bool, dir: Option<PathBuf>) -> Result<Out> {
    start_on(repo, summary, name, worktree, dir, None)
}

/// `start`, optionally stacked on another open branch (`on`): the new branch starts at that branch's head and
/// follows it until it lands.
pub fn start_on(
    repo: &Repo,
    summary: &str,
    name: Option<String>,
    worktree: bool,
    dir: Option<PathBuf>,
    on: Option<String>,
) -> Result<Out> {
    let origin = match on {
        Some(p) => Origin::On(p),
        None => Origin::Main,
    };
    start_from(repo, summary, name, if worktree { Place::Worktree(dir) } else { Place::Here }, origin)
}

/// What a new branch starts from.
pub enum Origin {
    Main,
    /// Stacked on an open branch.
    On(String),
    /// The working tree of a journal step (session: None = the current one): the first checkpoint is that
    /// snapshot, on the main commit the step's branch was based on.
    Step {
        session: Option<String>,
        step: u64,
    },
}

/// Where the new branch is checked out.
pub enum Place {
    Here,
    Worktree(Option<PathBuf>),
    /// Not checked out (the viewer creates branches this way).
    Nowhere,
}

fn tree_of(repo: &Repo, commit: &str) -> Option<String> {
    repo.git.run(&["rev-parse", "--verify", "-q", &format!("{commit}^{{tree}}")]).ok().filter(|s| !s.is_empty())
}

/// The snapshot to fork from: (main commit it was based on, first checkpoint's tree, session, step).
/// The last value: the session is in the project's own journal (else the task's record, which is published, does not
/// name it).
fn step_origin(repo: &Repo, session: Option<String>, step: u64) -> Result<(String, String, String, u64, bool)> {
    let s = crate::journal::resolve_session(repo, session)?;
    let (store, bare) = crate::journal_store::locate(repo, &s)?;
    let evs = store.events(repo, &bare)?;
    let e = evs
        .iter()
        .rev()
        .map(|(_, e)| e)
        .find(|e| e.seq <= step && e.snapshot.is_some())
        .ok_or_else(|| Error::new(USAGE, "no_snapshot", format!("no snapshot at or before step {step} of {s}")))?;
    let snap = e.snapshot.clone().expect("snapshot");
    let view = store.view(repo, &[&snap])?;
    let tree = if store.is_project() { tree_of(repo, &snap) } else { e.tree.clone() }.ok_or_else(|| {
        Error::new(crate::error::INTEGRITY, "missing_snapshot", format!("snapshot {snap} is not in this clone"))
            .next("spruce journal pull")
    })?;
    let main = repo.main_head();
    let base = store
        .base_commit(repo, &snap)
        .and_then(|h| main.as_ref().and_then(|mh| repo.git.run(&["merge-base", mh, &h]).ok()))
        .filter(|b| !b.is_empty())
        .or(main)
        .ok_or_else(|| Error::new(USAGE, "no_main", "the remote has no main branch yet").next("spruce init"))?;
    // the task starts with these files: from here on they are the project's
    crate::journal_store::tree_into_project(repo, &view, &tree)?;
    Ok((base, tree, s, e.seq, store.is_project()))
}

pub fn start_from(repo: &Repo, summary: &str, name: Option<String>, place: Place, origin: Origin) -> Result<Out> {
    start_with(repo, summary, name, place, origin, crate::sparse::Checkout::Inherit)
}

/// `start_from` with the checkout of a new worktree (`Place::Worktree`): the sparse paths of this one, others, or
/// every file. Ignored for the other places.
pub fn start_with(
    repo: &Repo,
    summary: &str,
    name: Option<String>,
    place: Place,
    origin: Origin,
    checkout: crate::sparse::Checkout,
) -> Result<Out> {
    repo.holding(|| start_now(repo, summary, name, place, origin, checkout))
}

fn start_now(
    repo: &Repo,
    summary: &str,
    name: Option<String>,
    place: Place,
    origin: Origin,
    checkout: crate::sparse::Checkout,
) -> Result<Out> {
    let worktree = matches!(place, Place::Worktree(_));
    if !matches!(place, Place::Nowhere) && repo.merge_in_progress() {
        return Err(Error::new(CONFLICT, "merge_in_progress", "finish the pull in progress first")
            .next("spruce pull --continue"));
    }
    let online = repo.fetch_soft()?;
    let main = repo
        .main_head()
        .ok_or_else(|| Error::new(USAGE, "no_main", "the remote has no main branch yet").next("spruce init"))?;
    let on = match &origin {
        Origin::On(p) => Some(p.clone()),
        _ => None,
    };
    let mut forked = None;
    let mut recorded = true;
    let mut first = None;
    let base = match &origin {
        Origin::Main => main,
        Origin::Step { session, step } => {
            let (base, tree, s, n, named) = step_origin(repo, session.clone(), *step)?;
            if tree_of(repo, &base).as_deref() != Some(tree.as_str()) {
                repo.check_tree(&tree, "start")?;
                first =
                    Some(repo.git.commit_tree(&tree, std::slice::from_ref(&base), &repo.config.checkpoint.message)?);
            }
            forked = Some(meta::ForkedFrom { session: s, step: n });
            recorded = named;
            base
        }
        Origin::On(p) => {
            let (pm, _) = meta::read(&repo.git, p)?.ok_or_else(|| meta::not_found(p))?;
            if pm.status != Status::Open {
                return Err(Error::new(
                    USAGE,
                    "parent_not_open",
                    format!("{p} is {}: stack on open branches only", pm.status.as_str()),
                ));
            }
            crate::stack::head_of(repo, &pm)
        }
    };
    let user = repo.user();
    let explicit = name.is_some();
    let mut name = name.unwrap_or_else(|| {
        let s = slug(summary);
        if s.is_empty() { format!("{}-{}", slug(&user), rand_hex(6)) } else { s }
    });
    super::check_name(repo, &name)?;
    if taken(repo, &name) {
        if explicit {
            return Err(Error::new(USAGE, "branch_exists", format!("branch '{name}' already exists"))
                .next(format!("spruce switch {name}")));
        }
        name = format!("{name}-{}", rand_hex(4));
    }
    if let Some(other) = super::clash(repo, &name) {
        if explicit {
            return Err(super::clash_err(&name, &other));
        }
        name = format!("{name}-{}", rand_hex(4));
    }
    let head = first.clone().unwrap_or_else(|| base.clone());
    let m = BranchMeta {
        format: meta::FORMAT,
        name: name.clone(),
        author: user,
        created: now(),
        base: base.clone(),
        status: Status::Open,
        head: head.clone(),
        ready_head: None,
        merged_as: None,
        closed_reason: None,
        merged_by: None,
        external_id: None,
        description: summary.trim().to_string(),
        parent: on.clone(),
        parent_head: on.as_ref().map(|_| base.clone()),
        forked_from: forked.clone().filter(|_| recorded),
        ..Default::default()
    };
    if repo.is_safe() {
        // before the branch, its folder and its settings are made
        repo.safe_texts("start", &[("description.md", summary.trim()), ("ref-name", &name)])?;
        meta::check(&repo.git, &m, &[])?;
        let dst = format!("refs/heads/{name}");
        repo.check_push(&[RefUpdate { src: Some(head.clone()), dst, expect: None }])?;
    }
    let mut prepared = None;
    let mut sparse = None;
    let (work, wdir) = match place {
        Place::Worktree(dir) => {
            let d = dir.unwrap_or_else(|| super::worktree::default_dir(repo, &name));
            sparse = crate::sparse::add_worktree(repo, &name, &d, &head, &checkout)?;
            super::worktree_gc::mark_made(&d, &name);
            prepared = Some(super::worktree::prepare(repo, &d));
            (repo.git.at(&d), Some(d))
        }
        Place::Here => {
            repo.git.run(&["switch", "-q", "-c", &name, &head])?;
            (repo.git.clone(), Some(repo.root.clone()))
        }
        Place::Nowhere => {
            repo.git.run(&["branch", &name, &head])?;
            (repo.git.clone(), None)
        }
    };
    work.run(&["config", &format!("branch.{name}.remote"), &repo.remote])?;
    work.run(&["config", &format!("branch.{name}.merge"), &format!("refs/heads/{name}")])?;
    work.run(&["config", &summary_key(&name), summary.trim()])?;
    let c = meta::write(&repo.git, &m, std::slice::from_ref(&head), "start")?;
    let published = online
        && match repo.push(&[
            RefUpdate { src: Some(head.clone()), dst: format!("refs/heads/{name}"), expect: None },
            RefUpdate { src: Some(c), dst: meta_ref(&name), expect: None },
        ]) {
            Ok(()) => true,
            Err(e) if e.code() == NETWORK => false,
            Err(e) => return Err(e),
        };
    let mut human = format!("started {name} from {} {}", on.as_deref().unwrap_or(&repo.main), short(&base));
    if let Some(f) = &forked {
        human.push_str(&format!(
            ", {} step {} of {}",
            if first.is_some() { "first checkpoint = the working tree at" } else { "nothing changed at" },
            f.step,
            short(&f.session)
        ));
    }
    if let (true, Some(d)) = (worktree, &wdir) {
        human.push_str(&format!(" in {}", d.display()));
        if let Some(s) = &sparse {
            human.push_str(&format!(" ({})", crate::sparse::describe(s)));
        }
    }
    if let Some(p) = prepared.as_ref().filter(|p| !p.steps.is_empty() || !p.cloned.is_empty() || !p.copied.is_empty()) {
        let mut did: Vec<String> =
            p.steps.iter().map(|s| if s.ok { s.action.clone() } else { format!("{} FAILED", s.action) }).collect();
        did.extend(
            p.cloned
                .iter()
                .filter(|c| !p.steps.iter().any(|s| s.action.contains(c.as_str())))
                .map(|c| format!("cloned {c}/")),
        );
        did.extend(p.copied.iter().map(|c| format!("copied {c}")));
        human.push_str(&format!(
            " (prepared: {}; {} ms{})",
            did.join(", "),
            p.ms,
            if p.fell_back_to_copy { ", copied: no copy-on-write" } else { "" }
        ));
    }
    if !published {
        human.push_str(" (offline: will be published by `spruce push`)");
    }
    Ok(Out::new(
        human,
        json!({ "branch": name, "base": base, "head": head, "parent": on, "forked_from": forked, "dir": wdir, "published": published, "description": m.description,
                "cloned": prepared.as_ref().map(|p| &p.cloned), "prepared": prepared,
                "sparse": crate::sparse::to_json(&sparse) }),
    )
    .next("spruce commit")
    .next("spruce desc \"<what and why>\"")
    .next("spruce finish"))
}

/// Make sure the current branch has metadata on the remote (publishing it if needed). Always fetches.
pub fn ensure_published(repo: &Repo, b: &str) -> Result<()> {
    repo.fetch()?;
    if meta::read(&repo.git, b)?.is_none() {
        work::publish(repo, false, true, &[])?;
    }
    Ok(())
}

/// Metadata for a branch that was started offline / with plain git.
pub fn fresh_meta(repo: &Repo, b: &str, head: &str) -> BranchMeta {
    let base = repo
        .main_head()
        .and_then(|mh| repo.git.run(&["merge-base", &mh, head]).ok())
        .unwrap_or_else(|| head.to_string());
    BranchMeta {
        format: meta::FORMAT,
        name: b.into(),
        author: repo.user(),
        created: now(),
        base,
        status: Status::Open,
        head: head.into(),
        ready_head: None,
        merged_as: None,
        closed_reason: None,
        merged_by: None,
        external_id: None,
        description: repo.git.run(&["config", &summary_key(b)]).unwrap_or_default(),
        ..Default::default()
    }
}

/// `file_text`: the description read from a file (or stdin) by the caller; wins over `text`.
pub fn desc(repo: &Repo, text: Vec<String>, file_text: Option<String>, append: bool) -> Result<Out> {
    let b = repo.require_branch()?;
    let old = || -> Result<String> {
        let known = meta::read(&repo.git, &b)?.map(|(m, _)| m.description);
        Ok(known.unwrap_or_else(|| repo.git.run(&["config", &summary_key(&b)]).unwrap_or_default()))
    };
    let new = match (file_text, text.is_empty()) {
        (Some(f), _) => f,
        (None, false) => text.join(" "),
        (None, true) => {
            let d = old()?;
            return Ok(Out::new(d.clone(), json!({ "branch": b, "description": d })));
        }
    };
    let after = |old: &str| match append && !old.trim().is_empty() {
        true => format!("{}\n\n{}", old.trim_end(), new.trim()),
        false => new.trim().to_string(),
    };
    if repo.is_safe() {
        // the whole of it: what is added may only say something with what is there
        repo.safe_texts("description", &[("description.md", &after(&old()?))])?;
    }
    ensure_published(repo, &b)?;
    let m = meta::mutate_fetched(repo, &b, "desc", |m| {
        m.description = after(&m.description);
        Ok(())
    })?;
    Ok(Out::new(format!("description of {b} updated"), json!({ "branch": b, "description": m.description })))
}

fn no_description(b: &str) -> Error {
    Error::new(USAGE, "no_description", format!("{b} has no description; it becomes the commit message on main"))
        .next("spruce desc \"<what and why>\"")
}

pub fn ready(repo: &Repo, off: bool) -> Result<Out> {
    let b = repo.require_branch()?;
    if off {
        meta::mutate(repo, &b, "unready", |m| {
            m.ready_head = None;
            Ok(())
        })?;
        return Ok(Out::new(format!("{b} is no longer ready"), json!({ "branch": b, "ready": false })));
    }
    if repo.is_dirty()? {
        return Err(Error::new(DIRTY, "dirty", "uncommitted changes").next("spruce finish"));
    }
    ensure_published(repo, &b)?;
    let head = repo.head().expect("HEAD");
    if repo.remote_head(&b).as_deref() != Some(head.as_str()) {
        return Err(Error::new(DIRTY, "unpushed", "local commits are not pushed").next("spruce push"));
    }
    if let Some((m, _)) = meta::read(&repo.git, &b)? {
        crate::locks::check_branch(repo, &b, &m, &head)?;
    }
    meta::mutate_fetched(repo, &b, "ready", |m| set_ready(repo, m, &head, None))?;
    let mut out =
        Out::new(format!("{b} is ready at {}", short(&head)), json!({ "branch": b, "ready": true, "head": head }));
    out.next = crate::policy::next_steps(repo, &b);
    Ok(out)
}

pub fn mark_ready(repo: &Repo, b: &str, head: &str, new_desc: Option<String>) -> Result<BranchMeta> {
    let known = meta::read(&repo.git, b)?.map(|(m, _)| m);
    mark_ready_known(repo, b, head, new_desc, known)
}

/// `mark_ready` with the branch's metadata as the caller read it (`None`: spruce does not track it), for the lock
/// check before the change; the change itself fetches and reads it again.
pub(crate) fn mark_ready_known(
    repo: &Repo,
    b: &str,
    head: &str,
    new_desc: Option<String>,
    known: Option<BranchMeta>,
) -> Result<BranchMeta> {
    if let Some(m) = &known {
        crate::locks::check_branch(repo, b, m, head)?;
    }
    meta::mutate(repo, b, "ready", |m| set_ready(repo, m, head, new_desc.as_deref()))
}

/// The record of a branch that is ready at `head`.
fn set_ready(repo: &Repo, m: &mut BranchMeta, head: &str, new_desc: Option<&str>) -> Result<()> {
    if let Some(d) = new_desc {
        m.description = d.trim().to_string();
    }
    if m.description.trim().is_empty() {
        return Err(no_description(&m.name));
    }
    if !m.conflicts.is_empty() {
        return Err(meta::unresolved(m));
    }
    m.ready_head = Some(head.to_string());
    crate::revisions::record(repo, m, head);
    Ok(())
}

/// What `finish` does to the record of the task `b`.
fn finishing<'a>(repo: &'a Repo, b: &'a str, resolved: &'a [String], desc: Option<&'a str>) -> Vec<work::Change<'a>> {
    let mut changes = work::resolving(resolved);
    let ready = move |m: &mut BranchMeta, head: &str| {
        crate::locks::check_branch(repo, b, m, head)?;
        set_ready(repo, m, head, desc)
    };
    changes.push(work::Change { event: "ready".into(), f: Box::new(ready) });
    changes
}

/// `spruce finish --dry-run`: who would get what from [`finish`] now, with the commit it would make of the worktree.
/// Fetches; nothing is committed or sent.
pub fn finish_preview(repo: &Repo, new_desc: Option<String>) -> Result<Out> {
    let b = work::open_task(repo)?;
    if let Some(d) = &new_desc {
        repo.safe_texts("description", &[("description.md", d)])?;
    }
    repo.fetch()?;
    let q = crate::safe::quarantine::Quarantine::new(&repo.git)?;
    let look = repo.aside(&q);
    let commit = work::would_commit(&look, &q)?;
    let head = commit.clone().or_else(|| repo.head()).ok_or_else(work::no_commits)?;
    let resolved = work::cleared_now(repo, &b);
    let p = work::plan(&look, b.clone(), head, false, &finishing(&look, &b, &resolved, new_desc.as_deref()))?;
    let mut sent = crate::preview::of_task(&look, &p, false)?;
    if commit.is_some() {
        sent.note("the uncommitted changes are committed first: that commit is made anew then, with another id");
    }
    let data = json!({ "dry_run": true, "branch": p.branch, "head": p.head, "would_commit": commit.is_some(),
                       "description": p.record.description, "would_send": sent.json() });
    let what = if commit.is_some() { ", with a commit of the uncommitted changes" } else { "" };
    let human = format!("finish of {}{what} (dry run, nothing was committed or sent)\n{}", p.branch, sent.human());
    Ok(Out::new(human, data).next("spruce finish"))
}

pub fn finish(repo: &Repo, new_desc: Option<String>) -> Result<Out> {
    // (what safe mode asks before is part of the publication)
    let _publication = repo.publication();
    let b = repo.require_branch()?;
    if repo.merge_in_progress() {
        return Err(Error::new(CONFLICT, "merge_in_progress", "a pull is in progress").next("spruce pull --continue"));
    }
    if let Some(d) = &new_desc {
        repo.safe_texts("description", &[("description.md", d)])?;
    }
    meta::check_next(repo, &b, new_desc.as_deref())?;
    work::check_rest(repo, true)?;
    let committed = work::commit_in(repo, &[], false)?;
    // one push for all of it: the branch, its record as resolved and ready, the journals
    let resolved = work::cleared_now(repo, &b);
    let changes = finishing(repo, &b, &resolved, new_desc.as_deref());
    let (_, m) = work::publish(repo, false, false, &changes)?;
    let head = m.head.clone();
    let mut out = Out::new(
        format!("{b} pushed and ready at {}: {}", short(&head), first_line(&m.description)),
        json!({ "branch": b, "head": head, "ready": true, "committed": committed, "description": m.description }),
    );
    out.next = crate::policy::next_steps(repo, &b);
    Ok(out)
}

fn close_one(repo: &Repo, name: &str, reason: Option<String>) -> Result<String> {
    repo.holding(|| close_now(repo, name, reason))
}

fn close_now(repo: &Repo, name: &str, reason: Option<String>) -> Result<String> {
    let mut last = None;
    let _publication = repo.publication();
    for _ in 0..3 {
        repo.fetch()?;
        let (mut m, old) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
        if m.status != Status::Open {
            return Err(Error::new(USAGE, "already_closed", format!("{name} is already {}", m.status.as_str())));
        }
        crate::locks::check_release(repo, &[name.to_string()])?;
        let remote = repo.remote_head(name);
        let head = remote.clone().unwrap_or_else(|| m.head.clone());
        m.head = head.clone();
        m.status = Status::Closed;
        m.closed_reason = reason.clone();
        m.ready_head = None;
        let c = meta::write(&repo.git, &m, &[old.clone(), head.clone()], "close")?;
        let mut ups = vec![RefUpdate { src: Some(c), dst: meta_ref(name), expect: Some(old) }];
        if let Some(r) = remote {
            ups.push(RefUpdate { src: None, dst: format!("refs/heads/{name}"), expect: Some(r) });
        }
        match repo.push(&ups) {
            Ok(()) => return Ok(head),
            Err(e) if e.slug == "remote_moved" => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("retried"))
}

pub fn close(repo: &Repo, names: Vec<String>, reason: Option<String>) -> Result<Out> {
    let names = if names.is_empty() { vec![repo.require_branch()?] } else { names };
    close_in(repo, names, reason)
}

pub fn close_in(repo: &Repo, names: Vec<String>, reason: Option<String>) -> Result<Out> {
    if repo.is_safe() && names.len() > 1 {
        // all of them, with the locks they release, before the first one is closed
        repo.fetch()?;
        for n in &names {
            meta::check_next(repo, n, None)?;
        }
        crate::locks::check_release(repo, &names)?;
    }
    for n in &names {
        let head = close_one(repo, n, reason.clone())?;
        cleanup_local(repo, n, &head);
        crate::locks::try_release(repo, n)?;
    }
    Ok(Out::new(format!("closed {}", names.join(", ")), json!({ "closed": names })).next("spruce branch reopen <name>"))
}

pub fn reopen(repo: &Repo, name: String) -> Result<Out> {
    reopen_in(repo, name)
}

pub fn reopen_in(repo: &Repo, name: String) -> Result<Out> {
    repo.holding(|| reopen_now(repo, name))
}

fn reopen_now(repo: &Repo, name: String) -> Result<Out> {
    repo.fetch()?;
    let (mut m, old) = meta::read(&repo.git, &name)?.ok_or_else(|| meta::not_found(&name))?;
    match m.status {
        Status::Open => return Err(Error::new(USAGE, "already_open", format!("{name} is open"))),
        Status::Merged => {
            return Err(Error::new(USAGE, "merged", format!("{name} is merged; start a new branch"))
                .next("spruce start \"<summary>\""));
        }
        Status::Closed => {}
    }
    m.status = Status::Open;
    m.closed_reason = None;
    let c = meta::write(&repo.git, &m, &[old.clone(), m.head.clone()], "reopen")?;
    repo.push(&[
        RefUpdate { src: Some(c), dst: meta_ref(&name), expect: Some(old) },
        RefUpdate { src: Some(m.head.clone()), dst: format!("refs/heads/{name}"), expect: None },
    ])?;
    Ok(Out::new(format!("reopened {name}"), json!({ "branch": name, "head": m.head }))
        .next(format!("spruce switch {name}")))
}

pub fn meta_json(repo: &Repo, m: &BranchMeta) -> Value {
    json_with(repo, m, agent_landing::of_task(repo, m).ok().flatten().as_ref())
}

fn json_with(repo: &Repo, m: &BranchMeta, by_agent: Option<&AgentLanding>) -> Value {
    json!({
        "name": m.name,
        "status": m.status.as_str(),
        "ready": meta::is_ready(repo, m),
        "author": m.author,
        "created": m.created,
        "head": repo.remote_head(&m.name).unwrap_or_else(|| m.head.clone()),
        "merged_as": m.merged_as,
        "merged_by": m.merged_by,
        "closed_reason": m.closed_reason,
        "external_id": m.external_id,
        "description": m.description,
        "conflicts": m.conflicts,
        "revisions": m.revisions.len(),
        "parent": m.parent,
        "forked_from": m.forked_from,
        "split_from": m.split_from,
        "structural": m.structural,
        "policy_override": m.policy_override,
        "landed_review": m.landed_review,
        "agent_landing": by_agent,
    })
}

/// "  [! conflicts with a; ~ overlaps b]" for `branch list`.
fn overlap_mark(o: Option<&Vec<crate::overlap::Overlap>>) -> String {
    let Some(o) = o.filter(|o| !o.is_empty()) else { return String::new() };
    let names =
        |c: bool| o.iter().filter(|x| x.conflict == c).map(|x| x.branch.as_str()).collect::<Vec<_>>().join(", ");
    let mut parts = vec![];
    if o.iter().any(|x| x.conflict) {
        parts.push(format!("! conflicts with {}", names(true)));
    }
    if o.iter().any(|x| !x.conflict) {
        parts.push(format!("~ overlaps {}", names(false)));
    }
    format!("  [{}]", parts.join("; "))
}

/// `spruce branch adopt`: track a branch another program made.
pub fn adopt(repo: &Repo, a: crate::api::Adopt) -> Result<Out> {
    let m = repo.branch_adopt(a)?;
    let v = meta_json(repo, &m);
    Ok(Out::new(
        format!(
            "adopted {} (base {}){}",
            m.name,
            short(&m.base),
            m.external_id.as_ref().map(|i| format!(", external id {i}")).unwrap_or_default()
        ),
        json!({ "branch": v }),
    )
    .next(format!("spruce branch show {}", m.name)))
}

/// `spruce branch merged`: another program landed the branch.
pub fn merged(repo: &Repo, name: &str, commit: &str, by: Option<String>) -> Result<Out> {
    let m = repo.branch_merged(name, commit, by)?;
    let v = meta_json(repo, &m);
    Ok(Out::new(
        format!(
            "{} marked merged as {} by {}",
            m.name,
            short(m.merged_as.as_deref().unwrap_or_default()),
            m.merged_by.as_deref().unwrap_or_default()
        ),
        json!({ "branch": v }),
    ))
}

pub fn list(repo: &Repo, all: bool, ready_only: bool) -> Result<Out> {
    let online = repo.fetch_to_read()?;
    let mut found: Vec<(BranchMeta, String)> = meta::list(&repo.git)?
        .into_iter()
        .filter(|(m, _)| all || m.status == Status::Open)
        .filter(|(m, _)| !ready_only || meta::is_ready(repo, m))
        .collect();
    found.sort_by(|(a, _), (b, _)| b.created.cmp(&a.created));
    let by_agents = agent_landing::of_tasks(&repo.git, &found)?;
    let tasks: Vec<(&BranchMeta, &str)> = found.iter().map(|(m, c)| (m, c.as_str())).collect();
    let checks = crate::checks::of_tasks(repo, &tasks);
    let metas: Vec<&BranchMeta> = found.iter().map(|(m, _)| m).collect();
    let current = repo.current_branch();
    let overlaps = crate::overlap::all(repo).unwrap_or_default();
    let mut human = String::new();
    // names like `cm/PROJ-1234` or `feature/x` run long: the column grows to fit them
    let w = metas.iter().map(|m| m.name.chars().count()).max().unwrap_or(0).max(32);
    for (m, checks) in metas.iter().zip(&checks) {
        let mark = if current.as_deref() == Some(m.name.as_str()) { "*" } else { " " };
        let state = if !m.conflicts.is_empty() && m.status == Status::Open {
            "conflicted"
        } else if meta::is_ready(repo, m) {
            "ready"
        } else {
            m.status.as_str()
        };
        human.push_str(&format!(
            "{mark} {:<w$} {:<7} {:<12} {}{}{}{}\n",
            m.name,
            state,
            m.author,
            first_line(&m.description),
            m.parent.as_ref().filter(|_| m.status == Status::Open).map(|p| format!("  [on {p}]")).unwrap_or_default(),
            overlap_mark(overlaps.get(&m.name)),
            checks.summary().map(|s| format!("  [{s}]")).unwrap_or_default()
        ));
    }
    if metas.is_empty() {
        human = "no branches".into();
    }
    let rows: Vec<Value> = metas
        .iter()
        .zip(checks.iter().zip(&by_agents))
        .map(|(m, (checks, by_agent))| {
            let mut v = json_with(repo, m, by_agent.as_ref());
            v["checks"] = checks.json(false);
            v["overlaps"] = crate::overlap::to_json(overlaps.get(&m.name).map(Vec::as_slice).unwrap_or_default());
            v
        })
        .collect();
    Ok(Out::new(
        human,
        json!({ "branches": rows, "online": online, "fetched_secs_ago": crate::fetched::secs_ago(repo, None) }),
    ))
}

pub fn show(repo: &Repo, name: Option<String>) -> Result<Out> {
    let name = match name {
        Some(n) => n,
        None => repo.require_branch()?,
    };
    repo.fetch_to_read()?;
    let (m, record) = meta::read(&repo.git, &name)?.ok_or_else(|| meta::not_found(&name))?;
    let events: Vec<Value> = meta::events(&repo.git, &name)?
        .into_iter()
        .rev()
        .map(|(time, who, event)| json!({ "time": time, "who": who, "event": event }))
        .collect();
    let head = repo.remote_head(&name).unwrap_or_else(|| m.head.clone());
    let stat = crate::stack::diff_base(repo, &m, &head)
        .and_then(|mb| repo.git.run(&["diff", "--shortstat", &mb, &head]).ok())
        .unwrap_or_default();
    let by_agent = agent_landing::of_task(repo, &m)?;
    let mut data = json_with(repo, &m, by_agent.as_ref());
    data["events"] = json!(events);
    data["fetched_secs_ago"] = crate::fetched::secs_ago(repo, None);
    data["stat"] = json!(stat.trim());
    let checks = crate::checks::of_task(repo, &m, &record, &head);
    data["checks"] = checks.json(true);
    let conflicted = if m.conflicts.is_empty() {
        String::new()
    } else {
        format!(
            "\nconflicted ({}): {}",
            m.conflicts.len(),
            m.conflicts.iter().map(|c| c.path.as_str()).collect::<Vec<_>>().join(", ")
        )
    };
    let overrode = m.policy_override.as_ref().map(|o| format!("\nlanded over the merge policy ({})", o.human()));
    let overrode = overrode.unwrap_or_default();
    let by_agent = by_agent.map(|a| format!("\nlanded by an agent: {}", a.human())).unwrap_or_default();
    let mut human = format!(
        "{} — {}{}{conflicted}{overrode}{by_agent}\nauthor {}, created {}\n{}\n\n{}\n{}\nevents:\n",
        m.name,
        m.status.as_str(),
        if meta::is_ready(repo, &m) { ", ready" } else { "" },
        m.author,
        m.created,
        stat.trim(),
        if m.description.trim().is_empty() { "(no description)" } else { m.description.trim() },
        checks.lines().iter().map(|l| format!("\n{l}")).collect::<String>() + if checks.is_empty() { "" } else { "\n" }
    );
    for e in &events {
        human.push_str(&format!(
            "  {} {:<12} {}\n",
            e["time"].as_str().unwrap_or(""),
            e["who"].as_str().unwrap_or(""),
            e["event"].as_str().unwrap_or("")
        ));
    }
    Ok(Out::new(human, data))
}

pub fn switch(repo: &Repo, name: Option<String>, detach: bool) -> Result<Out> {
    if name.as_deref() == Some(repo.main.as_str()) && !detach {
        return Err(Error::new(USAGE, "main_is_remote", "main exists only on the remote; look at it detached")
            .next("spruce switch --detach"));
    }
    if detach {
        repo.fetch_soft()?;
        let mh = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "no main yet"))?;
        repo.git.run(&["switch", "-q", "--detach", &mh])?;
        return Ok(Out::new(format!("detached at {} {}", repo.main, short(&mh)), json!({ "detached": mh }))
            .next("spruce start \"<summary>\""));
    }
    let Some(n) = name else {
        let cur = repo.current_branch();
        return Ok(Out::new(cur.clone().unwrap_or_else(|| "(detached)".into()), json!({ "branch": cur })));
    };
    if repo.local_head(&n).is_some() {
        repo.git.run(&["switch", "-q", &n])?;
    } else {
        repo.fetch_soft()?;
        if repo.remote_head(&n).is_none() {
            return Err(meta::not_found(&n));
        }
        let tracking = format!("{}/{n}", repo.remote);
        repo.git.run(&["switch", "-q", "-c", &n, "--track", &tracking])?;
    }
    Ok(Out::new(format!("on {n}"), json!({ "branch": n })))
}

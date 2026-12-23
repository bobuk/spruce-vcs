use super::branch::fresh_meta;
use crate::error::{CONFLICT, DIRTY, Error, GENERAL, Result, USAGE};
use crate::git::Git;
use crate::journal;
use crate::journal_sync::Along;
use crate::meta::{self, BranchMeta, Conflict, Status, meta_ref};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::safe::quarantine::Quarantine;
use crate::safe::{quarantine, stage};
use crate::util::{first_line, short};
use serde_json::json;

fn merge_in_progress_err() -> Error {
    Error::new(CONFLICT, "merge_in_progress", "a pull is in progress")
        .next("spruce conflict status")
        .next("spruce pull --continue")
        .next("spruce pull --abort")
}

/// Checkpoint everything (or `paths`). Returns the new commit, or None if nothing changed.
pub fn commit_in(repo: &Repo, paths: &[String], no_verify: bool) -> Result<Option<String>> {
    commit_after(repo, paths, no_verify, false)
}

/// [`commit_in`]; `merged`: the index is what git just made here (a revert), which safe mode takes into account.
pub(crate) fn commit_after(repo: &Repo, paths: &[String], no_verify: bool, merged: bool) -> Result<Option<String>> {
    repo.require_branch()?;
    if repo.merge_in_progress() {
        return Err(merge_in_progress_err());
    }
    if repo.is_safe() {
        let b = repo.current_branch();
        let message = Some(repo.config.checkpoint.message.as_str());
        let c = stage::Commit { specs: paths, message, no_verify, from: None, merged, what: "commit" };
        return stage::commit(repo, c, |files| b.map_or(Ok(()), |b| crate::locks::check(repo, &b, files)));
    }
    // `--sparse`: in a sparse worktree, also files written outside the cone (files the cone leaves out are kept
    // as they are either way)
    if paths.is_empty() {
        repo.git.run(&["add", "-A", "--sparse"])?;
    } else {
        let mut args = vec!["add".to_string(), "-A".into(), "--sparse".into(), "--".into()];
        args.extend(paths.iter().cloned());
        repo.cwd_git().run_owned(&args)?;
    }
    if repo.git.ok(&["diff", "--cached", "--quiet"]) {
        return Ok(None);
    }
    if let Some(b) = repo.current_branch() {
        let files: Vec<String> = repo
            .git
            .run(&["diff", "--cached", "--name-only", "--no-renames"])?
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        crate::locks::check(repo, &b, &files)?;
    }
    let msg = repo.config.checkpoint.message.clone();
    let mut args = vec!["commit", "-q", "--allow-empty-message", "-m", &msg];
    if no_verify {
        args.push("--no-verify");
    }
    repo.git
        .run(&args)
        .map_err(|e| Error::new(GENERAL, "commit_failed", e.0.message).next("spruce commit --no-verify"))?;
    Ok(repo.head())
}

/// Safe mode: what an operation does after the commit it is about to make would not be refused. Resolved conflicts
/// leave the task's record; with `push`, all that waits here goes out: the branch, the journals, the PR's branch.
pub(crate) fn check_rest(repo: &Repo, push: bool) -> Result<()> {
    let task = repo.current_branch().filter(|b| repo.is_safe() && *b != repo.main);
    let (Some(b), Some(head)) = (task, repo.head()) else { return Ok(()) };
    let m = meta::read(&repo.git, &b).ok().flatten().map(|(m, _)| m);
    if m.as_ref().is_some_and(|m| !cleared(repo, m).is_empty()) {
        meta::check_next(repo, &b, None)?;
    }
    if !push {
        return Ok(());
    }
    if m.is_none() {
        // the push publishes the task
        meta::check(&repo.git, &fresh_meta(repo, &b, &head), &[])?;
    }
    let up = RefUpdate { src: Some(head.clone()), dst: format!("refs/heads/{b}"), expect: None };
    check_sent(repo, &[up], m.and_then(|m| m.pr).as_ref(), &b, &head)
}

/// Safe mode: everything a push of the task `b` sends may be published, asked before any of it goes.
fn check_sent(repo: &Repo, ups: &[RefUpdate], pr: Option<&crate::pr::PrRef>, b: &str, head: &str) -> Result<()> {
    if !repo.is_safe() {
        return Ok(());
    }
    repo.check_push(ups)?;
    crate::journal_sync::check(repo)?;
    let pr = pr.map_or(Ok(()), |p| crate::pr::check_pr_push(repo, p, b, head));
    crate::safe::only_refusal(pr).map(|_| ())
}

pub fn commit(repo: &Repo, paths: Vec<String>, push: bool, no_verify: bool) -> Result<Out> {
    // (what safe mode asks before is part of the publication)
    let _publication = repo.publication();
    check_rest(repo, push)?;
    let Some(sha) = commit_in(repo, &paths, no_verify)? else {
        return Ok(Out::new("nothing to commit", json!({ "committed": false })));
    };
    let resolved = match repo.current_branch() {
        // (they go out with the push)
        Some(b) if push => cleared_now(repo, &b),
        Some(b) => auto_resolved(repo, &b)?,
        None => vec![],
    };
    let files = repo.git.run(&["diff-tree", "--no-commit-id", "--name-only", "-r", "-m", "--first-parent", &sha])?;
    let n = files.lines().filter(|l| !l.is_empty()).count();
    let sent = if push { Some(publish(repo, false, false, &resolving(&resolved))?.0) } else { None };
    let mut human = format!("checkpoint {} ({n} file(s)){}", short(&sha), if push { ", pushed" } else { "" });
    if !resolved.is_empty() {
        human.push_str(&format!("; resolved {}", resolved.join(", ")));
    }
    let mut data = json!({ "committed": true, "commit": sha, "files": n, "pushed": push, "resolved": resolved });
    if let Some(sent) = sent {
        data["journal"] = sent.data["journal"].clone();
    }
    let out = Out::new(human, data);
    Ok(if push { out.next("spruce finish") } else { out.next("spruce push").next("spruce finish") })
}

pub fn push_in(repo: &Repo, force: bool) -> Result<Out> {
    publish(repo, force, false, &[]).map(|(out, _)| out)
}

type Edit<'a> = dyn Fn(&mut BranchMeta, &str) -> Result<()> + 'a;

/// A change of the task's record that goes out in the same push as the branch: the event it is, and what it does to
/// the record of a branch pushed at a head.
pub(crate) struct Change<'a> {
    pub event: String,
    pub f: Box<Edit<'a>>,
}

/// The files in `done` are no longer conflicted.
pub(crate) fn resolving(done: &[String]) -> Vec<Change<'_>> {
    let f = |m: &mut BranchMeta, _: &str| {
        m.conflicts.retain(|c| !done.contains(&c.path));
        Ok(())
    };
    if done.is_empty() { vec![] } else { vec![Change { event: "resolve".into(), f: Box::new(f) }] }
}

/// Push the branch, `changes` of its record (one event each) and the project's journals: one fetch, and one atomic push
/// with compare-and-swap of the branch and the record. With changes, three tries when someone else moved one of them
/// meanwhile. `fetched`: the caller has just fetched, so the first try does not. Returns the record too.
pub(crate) fn publish(repo: &Repo, force: bool, fetched: bool, changes: &[Change]) -> Result<(Out, BranchMeta)> {
    let tries = if changes.is_empty() { 1 } else { 3 };
    let mut n = 0;
    // the check, the push, its retries and the journals that go after it are one publication
    let _publication = repo.publication();
    loop {
        n += 1;
        match repo.holding(|| publish_now(repo, force, fetched && n == 1, changes)) {
            Err(e) if e.slug == "remote_moved" && n < tries => {}
            done => return done,
        }
    }
}

/// The task that is checked out, when it can be pushed.
pub(crate) fn open_task(repo: &Repo) -> Result<String> {
    let b = repo.require_branch()?;
    if repo.merge_in_progress() { Err(merge_in_progress_err()) } else { Ok(b) }
}

pub(crate) fn no_commits() -> Error {
    Error::new(USAGE, "no_commits", "nothing to push")
}

/// What a push of the task `b` at `head`, with `changes` of its record, sends. After a fetch; no ref moves.
pub(crate) fn plan(repo: &Repo, b: String, head: String, force: bool, changes: &[Change]) -> Result<Planned> {
    let remote = repo.remote_head(&b);
    let mut ups = vec![];
    // the record, its commit on the remote and the one it will have
    let (mut m, old, mut commit, carried) = match meta::read_with(&repo.git, &b, &[])? {
        Some(r) if r.meta.status != Status::Open => {
            return Err(Error::new(USAGE, "branch_closed", format!("{b} is {}", r.meta.status.as_str()))
                .next(format!("spruce branch reopen {b}"))
                .next("spruce start \"<summary>\""));
        }
        Some(r) => (r.meta, Some(r.commit.clone()), r.commit, r.carried),
        None => {
            let m = fresh_meta(repo, &b, &head);
            let c = meta::write(&repo.git, &m, std::slice::from_ref(&head), "start")?;
            (m, None, c, vec![])
        }
    };
    if remote.as_deref() != Some(head.as_str()) {
        if let Some(r) = &remote
            && !force
            && !repo.git.is_ancestor(r, &head)
        {
            return Err(Error::new(CONFLICT, "diverged", format!("the remote {b} has commits you don't have"))
                .next("spruce pull")
                .next("spruce push --force"));
        }
        ups.push(RefUpdate { src: Some(head.clone()), dst: format!("refs/heads/{b}"), expect: remote.clone() });
    }
    for c in changes {
        (c.f)(&mut m, &head)?;
        m.head = head.clone();
        commit = meta::write_carried(&repo.git, &m, &[commit, head.clone()], &c.event, &carried)?;
    }
    // (one the remote has not taken yet goes with its branch, whatever else waits)
    if old.as_ref() != Some(&commit) || crate::record_sync::waits(repo, &meta_ref(&b)) {
        ups.push(RefUpdate { src: Some(commit), dst: meta_ref(&b), expect: old });
    }
    Ok(Planned { branch: b, head, record: m, ups })
}

/// What a push of a task sends: its branch, its record as it will be, and the updates of both that the remote needs.
pub(crate) struct Planned {
    pub branch: String,
    pub head: String,
    pub record: BranchMeta,
    pub ups: Vec<RefUpdate>,
}

fn publish_now(repo: &Repo, force: bool, fetched: bool, changes: &[Change]) -> Result<(Out, BranchMeta)> {
    let b = open_task(repo)?;
    if !fetched {
        repo.fetch()?;
    }
    let head = repo.head().ok_or_else(no_commits)?;
    let Planned { branch: b, head, record: m, ups } = plan(repo, b, head, force, changes)?;
    let pushed = !ups.is_empty();
    check_sent(repo, &ups, m.pr.as_ref(), &b, &head)?;
    let along = if pushed { Some(Along::prepare(repo)?).filter(|a| !a.refs.is_empty()) } else { None };
    let went = repo.push_along(&ups, along.as_ref().map_or(&[], |a| &a.refs))?;
    let delivered = repo.deliver();
    let journals = match along {
        Some(a) if went => a.sent(repo),
        a => {
            if let Some(a) = a {
                a.refused(repo);
            }
            journal::try_push_journals(repo)?
        }
    };
    let pr_push = match &m.pr {
        Some(p) => crate::pr::push_to_pr_remote(repo, p, &b, &head, force)?,
        None => None,
    };
    let dirty = repo.is_dirty()?;
    let mut human = if pushed { format!("pushed {b} at {}", short(&head)) } else { format!("{b} is up to date") };
    if !delivered.is_empty() {
        human.push_str(&format!("\nsent {} record(s) that waited", delivered.len()));
    }
    if let Some(p) = &pr_push {
        human.push_str(&match p["error"].as_str() {
            Some(e) => format!("\ncould not update the PR's branch on {}: {e}", p["remote"].as_str().unwrap_or("")),
            None => format!("\nPR branch on {} updated", p["remote"].as_str().unwrap_or("")),
        });
    }
    let out = Out::new(
        human,
        json!({ "branch": b, "head": head, "pushed": pushed, "uncommitted_changes": dirty, "journal": journals,
                "pr_push": pr_push, "records_sent": delivered }),
    );
    Ok((if dirty { out.next("spruce commit --push") } else { out.next("spruce finish") }, m))
}

pub fn push(repo: &Repo, force: bool) -> Result<Out> {
    push_in(repo, force)
}

/// `spruce push --dry-run`: who would get what from [`push`] now. Fetches; nothing is sent.
pub fn push_preview(repo: &Repo, force: bool) -> Result<Out> {
    let b = open_task(repo)?;
    repo.fetch()?;
    let q = Quarantine::new(&repo.git)?;
    let look = repo.aside(&q);
    let head = repo.head().ok_or_else(no_commits)?;
    let p = plan(&look, b, head, force, &[])?;
    let dirty = repo.is_dirty()?;
    let mut sent = crate::preview::of_task(&look, &p, force)?;
    if dirty {
        sent.note("uncommitted changes are not part of it");
    }
    let data = json!({ "dry_run": true, "branch": p.branch, "head": p.head, "uncommitted_changes": dirty,
                       "would_send": sent.json() });
    Ok(Out::new(
        format!("push of {} at {} (dry run, nothing was sent)\n{}", p.branch, short(&p.head), sent.human()),
        data,
    )
    .next(if force { "spruce push --force" } else { "spruce push" }))
}

/// The commit [`commit_in`] would make now of everything in the worktree, written by `look`; `None`: nothing changed.
/// Hooks of the repository do not run.
pub(crate) fn would_commit(look: &Repo, q: &Quarantine) -> Result<Option<String>> {
    let index = q.folder().join("index-to-look");
    match std::fs::copy(look.git_dir.join("index"), &index) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let git = look.git.with_env("GIT_INDEX_FILE", &index.to_string_lossy());
    git.run(&["add", "-A", "--sparse"])?;
    let files = git.run(&["diff", "--cached", "--name-only", "--no-renames"])?;
    let files: Vec<String> = files.lines().filter(|l| !l.is_empty()).map(String::from).collect();
    if files.is_empty() {
        return Ok(None);
    }
    if let Some(b) = look.current_branch() {
        crate::locks::check(look, &b, &files)?;
    }
    let tree = git.run(&["write-tree"])?;
    let parents: Vec<String> = look.head().into_iter().collect();
    look.git.commit_tree(&tree, &parents, &look.config.checkpoint.message).map(Some)
}

pub fn conflict_err(paths: Vec<String>) -> Error {
    Error::new(CONFLICT, "conflict", format!("{} conflicted file(s)", paths.len()))
        .data(json!({ "conflict_paths": paths }))
        .next("spruce conflict take <path> --ours|--theirs")
        .next("spruce pull --continue")
        .next("spruce pull --abort")
}

/// Merge `r` into the current branch. A conflict does not stop the work: the files are committed as they are
/// (with conflict markers) in the merge commit, and the conflicts are returned, to be recorded in the metadata
/// and resolved later.
pub(crate) fn merge_ref(
    repo: &Repo,
    r: &str,
    msg: &str,
    with: &str,
    structural: &mut Vec<String>,
) -> Result<Vec<Conflict>> {
    let log = crate::lockmerge::StructuralLog::new(repo);
    if repo.is_safe() {
        let path = log.path();
        let env = Some((crate::lockmerge::STRUCTURAL_ENV, path.as_str()));
        let done = stage::merge(repo, r, msg, env, true, |g, paths| {
            // they go into the task's record
            repo.current_branch().map_or(Ok(()), |b| meta::check_next(repo, &b, None))?;
            conflicts_of(g, &repo.root, paths, with)
        });
        structural.extend(log.take());
        return Ok(done?.1.unwrap_or_default());
    }
    let out = repo
        .git
        .with_env(crate::lockmerge::STRUCTURAL_ENV, &log.path())
        .output(&["merge", "-q", "--no-edit", "--no-verify", "-m", msg, r], None)?;
    structural.extend(log.take());
    if out.status.success() {
        return Ok(vec![]);
    }
    let paths = repo.conflicts();
    if paths.is_empty() {
        return Err(Error::new(GENERAL, "merge_failed", String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let conflicts = conflicts_of(&repo.git, &repo.root, &paths, with)?;
    repo.git.run(&["add", "-A", "--sparse"])?;
    repo.git.run(&["commit", "-q", "--no-edit", "--no-verify"])?;
    Ok(conflicts)
}

/// The conflicted `paths` with the three sides the index has of each.
fn conflicts_of(git: &Git, root: &std::path::Path, paths: &[String], with: &str) -> Result<Vec<Conflict>> {
    let staged = git.run(&["ls-files", "-u"])?;
    let side = |path: &str, stage: &str| {
        staged
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .find(|(info, p)| *p == path && info.split_whitespace().nth(2) == Some(stage))
            .and_then(|(info, _)| info.split_whitespace().nth(1).map(String::from))
            .unwrap_or_default()
    };
    Ok(paths
        .iter()
        .map(|p| Conflict {
            path: p.clone(),
            base: side(p, "1"),
            ours: side(p, "2"),
            theirs: side(p, "3"),
            markers: has_markers(&root.join(p)),
            with: with.to_string(),
        })
        .collect())
}

/// Record conflicts in the branch's metadata (when it has any yet).
fn record_conflicts(repo: &Repo, b: &str, found: &[Conflict]) -> Result<()> {
    if found.is_empty() || meta::read(&repo.git, b)?.is_none() {
        return Ok(());
    }
    meta::mutate(repo, b, "conflicts", |m| {
        for c in found {
            m.conflicts.retain(|x| x.path != c.path);
            m.conflicts.push(c.clone());
        }
        m.ready_head = None;
        Ok(())
    })?;
    Ok(())
}

/// After a checkpoint: conflicts whose markers are gone from the file count as resolved. Returns their paths.
/// Best effort: offline, the metadata catches up at the next `spruce resolve`.
pub fn auto_resolve(repo: &Repo, b: &str) -> Vec<String> {
    auto_resolved(repo, b).unwrap_or_default()
}

/// [`auto_resolve`]; safe mode refusing the metadata is an error.
pub(crate) fn auto_resolved(repo: &Repo, b: &str) -> Result<Vec<String>> {
    let done = cleared_now(repo, b);
    if done.is_empty() {
        return Ok(vec![]);
    }
    let ok = meta::mutate(repo, b, "resolve", |m| {
        m.conflicts.retain(|c| !done.contains(&c.path));
        Ok(())
    });
    Ok(if crate::safe::only_refusal(ok)?.is_some() { done } else { vec![] })
}

/// [`cleared`] of the branch's record as it is here.
pub(crate) fn cleared_now(repo: &Repo, b: &str) -> Vec<String> {
    meta::read(&repo.git, b).ok().flatten().map(|(m, _)| cleared(repo, &m)).unwrap_or_default()
}

/// The conflicted files of a task whose markers are gone.
fn cleared(repo: &Repo, m: &meta::BranchMeta) -> Vec<String> {
    let gone = m.conflicts.iter().filter(|c| c.markers && !has_markers(&repo.root.join(&c.path)));
    gone.map(|c| c.path.clone()).collect()
}

/// `spruce resolve [PATH...]`: mark conflicted files resolved. Named files must have no markers left; without
/// names, every file whose markers are gone. The resolution is checkpointed.
pub fn resolve(repo: &Repo, paths: Vec<String>) -> Result<Out> {
    let b = repo.require_branch()?;
    let (m, _) = meta::read(&repo.git, &b)?.ok_or_else(|| meta::not_found(&b))?;
    if m.conflicts.is_empty() {
        return Ok(Out::new(format!("{b} has no conflicted files"), json!({ "resolved": [], "remaining": [] })));
    }
    let rel = |p: &str| -> String {
        let abs = repo.cwd.join(p);
        abs.strip_prefix(&repo.root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string())
    };
    let targets: Vec<String> = if paths.is_empty() {
        cleared(repo, &m)
    } else {
        let named: Vec<String> = paths.iter().map(|p| rel(p)).collect();
        let unknown: Vec<&String> = named.iter().filter(|p| !m.conflicts.iter().any(|c| &c.path == *p)).collect();
        if !unknown.is_empty() {
            return Err(Error::new(
                USAGE,
                "not_conflicted",
                format!("not conflicted: {}", unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
            )
            .next("spruce status"));
        }
        let marked: Vec<String> = named.iter().filter(|p| has_markers(&repo.root.join(p))).cloned().collect();
        if !marked.is_empty() {
            return Err(Error::new(
                CONFLICT,
                "markers_left",
                format!("conflict markers left in {}", marked.join(", ")),
            )
            .data(json!({ "conflict_paths": marked })));
        }
        named
    };
    if targets.is_empty() {
        return Err(meta::unresolved(&m));
    }
    meta::check_next(repo, &b, None)?;
    let committed = commit_in(repo, &[], false)?;
    let m = meta::mutate(repo, &b, "resolve", |m| {
        m.conflicts.retain(|c| !targets.contains(&c.path));
        Ok(())
    })?;
    let remaining: Vec<&str> = m.conflicts.iter().map(|c| c.path.as_str()).collect();
    let mut human = format!("resolved {}", targets.join(", "));
    if !remaining.is_empty() {
        human.push_str(&format!("; still conflicted: {}", remaining.join(", ")));
    }
    let out = Out::new(human, json!({ "resolved": targets, "remaining": remaining, "committed": committed }));
    Ok(if remaining.is_empty() {
        out.next("spruce push").next("spruce finish")
    } else {
        out.next("spruce resolve <path>")
    })
}

fn has_markers(path: &std::path::Path) -> bool {
    std::fs::read(path).is_ok_and(|b| {
        String::from_utf8_lossy(&b).lines().any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "))
    })
}

/// Safe mode: a pull may merge twice (the branch as others pushed it, then its parent or main) and change the task's
/// record after that. What would be refused then is refused here, before the first merge is made.
fn check_pull(repo: &Repo, b: &str) -> Result<()> {
    let Some(head) = repo.head().filter(|_| repo.is_safe()) else { return Ok(()) };
    let missing = |c: &String| !repo.git.is_ancestor(c, &head);
    let me = meta::read(&repo.git, b)?.map(|(m, _)| m);
    let parent = me.as_ref().map_or(Ok(None), |m| crate::stack::parent(repo, m))?;
    // the second merge, the base it has when the parent landed, and whether the record tells of it
    let (next, since, told) = match (&me, &parent) {
        (Some(m), Some(p)) if p.status == Status::Open => {
            let ph = crate::stack::head_of(repo, p);
            let told = m.parent_head.as_ref() != Some(&ph);
            (Some(ph).filter(missing), None, told)
        }
        (Some(m), Some(_)) => (repo.main_head(), Some(m.parent_head.as_ref().unwrap_or(&m.base).clone()), true),
        _ => (repo.main_head().filter(missing), None, false),
    };
    let first = repo.remote_head(b).filter(missing);
    // (it may come with the first one)
    let next = next.filter(|n| since.is_some() || first.as_ref().is_none_or(|f| !repo.git.is_ancestor(n, f)));
    if told || first.is_some() && next.is_some() {
        meta::check_next(repo, b, None)?;
    }
    // (one merge alone is checked before it is made)
    let (Some(first), Some(next)) = (first, next) else { return Ok(()) };
    let try_merge = ["merge-tree", "--write-tree", "--no-messages"];
    let q = quarantine::Quarantine::new(&repo.git)?;
    let merged = if repo.git.is_ancestor(&head, &first) {
        first
    } else {
        let out = q.git().output(&[&try_merge[..], &[&head, &first]].concat(), None)?;
        if !out.status.success() {
            return Ok(()); // the pull ends with these conflicts
        }
        let tree = String::from_utf8_lossy(&out.stdout).trim().to_string();
        q.git().run(&["commit-tree", &tree, "-p", &head, "-p", &first, "-m", "merge"])?
    };
    let base = since.map(|s| format!("--merge-base={s}"));
    let args = match &base {
        Some(base) => [&try_merge[..], &[base, &next, &merged]].concat(),
        None => [&try_merge[..], &[&merged, &next]].concat(),
    };
    quarantine::merge_check(q.git(), &args, "merge")
}

pub fn pull(repo: &Repo, cont: bool, abort: bool) -> Result<Out> {
    let b = repo.require_branch()?;
    if abort {
        repo.git.run(&["merge", "--abort"])?;
        return Ok(Out::new("pull aborted", json!({ "aborted": true })));
    }
    if cont {
        if !repo.merge_in_progress() {
            return Err(Error::new(USAGE, "no_pull", "no pull in progress"));
        }
        // files edited by hand count as resolved once no conflict markers are left in them
        let c: Vec<String> = repo.conflicts().into_iter().filter(|f| has_markers(&repo.root.join(f))).collect();
        if !c.is_empty() {
            return Err(conflict_err(c));
        }
        if repo.is_safe() {
            let c =
                stage::Commit { specs: &[], message: None, no_verify: true, from: None, merged: false, what: "merge" };
            stage::commit(repo, c, |_| Ok(()))?;
        } else {
            repo.git.run(&["add", "-A", "--sparse"])?;
            repo.git.run(&["commit", "-q", "--no-edit", "--no-verify"])?;
        }
        return Ok(Out::new("pull completed", json!({ "head": repo.head() })).next("spruce push"));
    }
    if repo.merge_in_progress() {
        return Err(merge_in_progress_err());
    }
    if repo.is_dirty()? {
        return Err(Error::new(DIRTY, "dirty", "commit your changes before pulling").next("spruce commit"));
    }
    repo.fetch()?;
    if let Some((m, _)) = meta::read(&repo.git, &b)?
        && !m.conflicts.is_empty()
    {
        // merging more into files that still carry markers would nest them
        return Err(meta::unresolved(&m));
    }
    check_pull(repo, &b)?;
    let mut structural: Vec<String> = vec![];
    let mut merged = vec![];
    let mut conflicts: Vec<Conflict> = vec![];
    if let Some(rb) = repo.remote_head(&b) {
        let head = repo.head().expect("HEAD");
        if !repo.git.is_ancestor(&rb, &head) {
            let with = format!("{}/{b}", repo.remote);
            conflicts.extend(merge_ref(repo, &rb, &format!("merge {with}"), &with, &mut structural)?);
            merged.push("branch");
        }
    }
    let me = meta::read(&repo.git, &b)?.map(|(m, _)| m);
    let parent = match &me {
        Some(m) => crate::stack::parent(repo, m)?,
        None => None,
    };
    if !conflicts.is_empty() {
        // markers would nest: the rest waits for the next pull
    } else if let (Some(m), Some(p)) = (&me, &parent) {
        let head = repo.head().expect("HEAD");
        if p.status == Status::Open {
            // stacked: follow the parent while it is open
            let ph = crate::stack::head_of(repo, p);
            if !repo.git.is_ancestor(&ph, &head) {
                conflicts.extend(merge_ref(repo, &ph, &format!("merge {}", p.name), &p.name, &mut structural)?);
                merged.push("parent");
            }
            if conflicts.is_empty() && m.parent_head.as_deref() != Some(ph.as_str()) {
                meta::mutate(repo, &b, "pull parent", |m| {
                    m.parent_head = Some(ph.clone());
                    Ok(())
                })?;
            }
        } else if let Some(mh) = repo.main_head() {
            // the parent landed (or was closed): replay this branch's own changes onto main
            let since = m.parent_head.clone().unwrap_or_else(|| m.base.clone());
            let (tree, found) = crate::stack::replay(repo, &since, &mh, &head, &repo.main)?;
            let msg = format!("restack onto {}: {} is {}", repo.main, p.name, p.status.as_str());
            let c = repo.git.commit_tree(&tree, &[head.clone(), mh.clone()], &msg)?;
            repo.git.vetted().run(&["merge", "-q", "--ff-only", &c])?;
            conflicts.extend(found);
            merged.push("main (restacked)");
            meta::mutate(repo, &b, "restack", |m| {
                m.parent = None;
                m.parent_head = None;
                m.base = mh.clone();
                Ok(())
            })?;
        }
    } else if let Some(mh) = repo.main_head() {
        let head = repo.head().expect("HEAD");
        if !repo.git.is_ancestor(&mh, &head) {
            conflicts.extend(merge_ref(repo, &mh, &format!("merge {}", repo.main), &repo.main, &mut structural)?);
            merged.push("main");
        }
    }
    record_conflicts(repo, &b, &conflicts)?;
    let paths: Vec<&str> = conflicts.iter().map(|c| c.path.as_str()).collect();
    let mut human =
        if merged.is_empty() { "already up to date".to_string() } else { format!("merged {}", merged.join(" and ")) };
    if !conflicts.is_empty() {
        human.push_str(&format!(
            " with {} conflicted file(s), committed with markers: {}\nedit them, then `spruce resolve`",
            paths.len(),
            paths.join(", ")
        ));
    }
    if !structural.is_empty() {
        human.push_str(&format!("\nmerged by declarations (structural merge): {}", structural.join(", ")));
    }
    let out = Out::new(
        human,
        json!({ "merged": merged, "head": repo.head(), "conflicts": conflicts, "structural": structural }),
    );
    Ok(if !conflicts.is_empty() {
        out.next("spruce conflict explain   # where both sides come from: task, description, prompt")
            .next("spruce resolve <path>   # after removing the markers")
    } else if merged.is_empty() {
        out
    } else {
        out.next("spruce push")
    })
}

pub fn status(repo: &Repo) -> Result<Out> {
    let files = repo.dirty_files()?;
    let conflicts = repo.conflicts();
    let head = repo.head();
    let mut next: Vec<String> = vec![];
    let branch = repo.current_branch().filter(|b| *b != repo.main);
    let sparse = crate::sparse::current(repo);
    let Some(b) = branch else {
        let at_main = head.is_some() && head == repo.main_head();
        let mut human = format!(
            "detached at {} (read-only){}",
            head.as_deref().map(short).unwrap_or("-"),
            if at_main { format!(", = {}", repo.main) } else { String::new() }
        );
        if let Some(s) = &sparse {
            human.push_str(&format!("\n  {}", crate::sparse::describe(s)));
        }
        for l in crate::records::lines(repo) {
            human.push_str(&format!("\n  {l}"));
        }
        let landing = crate::agent_landing::mode(repo, None);
        human.push_str(&format!("\n  {}", landing.line()));
        return Ok(Out::new(
            human,
            json!({ "branch": null, "head": head, "at_main": at_main, "changes": files,
                    "sparse": crate::sparse::to_json(&sparse), "records": crate::records::to_json(repo),
                    "landing": landing, "fetched_secs_ago": crate::fetched::secs_ago(repo, None) }),
        )
        .next("spruce start \"<summary>\""));
    };
    crate::review::refresh(repo, &b);
    let (meta, record) = meta::read(&repo.git, &b)?.unzip();
    let remote = repo.remote_head(&b);
    let (behind_remote, ahead) = match (&remote, &head) {
        (Some(r), Some(h)) => {
            let s = repo.git.run(&["rev-list", "--left-right", "--count", &format!("{r}...{h}")])?;
            let mut it = s.split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0));
            (it.next().unwrap_or(0), it.next().unwrap_or(0))
        }
        (None, Some(h)) => {
            let n = repo
                .main_head()
                .and_then(|mh| repo.git.run(&["rev-list", "--count", &format!("{mh}..{h}")]).ok())
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            (0, n)
        }
        _ => (0, 0),
    };
    let behind_main: u64 = repo
        .main_head()
        .and_then(|mh| repo.git.run(&["rev-list", "--count", &format!("HEAD..{mh}")]).ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let published = meta.is_some();
    let ready = meta.as_ref().is_some_and(|m| meta::is_ready(repo, m)) && remote == head;
    let description = meta.as_ref().map(|m| m.description.clone()).unwrap_or_default();
    let merging = repo.merge_in_progress();
    // the change request that stands, and everything requested with the fixes that threads ask for
    let general = meta.as_ref().map(|m| crate::review::open_items(repo, m)).unwrap_or_default();
    let requested = match (&meta, &record) {
        (Some(m), Some(c)) => {
            let r = crate::review::read_at(&repo.git, c);
            super::review::requested_json(&r, m, &crate::review::head_of(repo, m))
        }
        _ => vec![],
    };
    let mut threads = match (&meta, &record) {
        (Some(m), Some(c)) => crate::review::threads_at(repo, m, c),
        _ => vec![],
    };
    threads.retain(|t| t.state == "open");
    // marked ready, but it may not land: what it waits for; what path owners want is said before that too
    let crate::policy::Standing { mut blockers, path_owners } = match (&meta, &record) {
        (Some(m), Some(c)) => crate::policy::standing(repo, m, c),
        _ => Default::default(),
    };
    let landing = {
        use crate::agent_landing::{Obstacle, Task, mode};
        let mut other = vec![];
        if !files.is_empty() {
            other.push(Obstacle::new("dirty", "uncommitted changes", &["spruce commit"]));
        }
        if ahead > 0 {
            other.push(Obstacle::new("unpushed", "local commits are not pushed", &["spruce finish"]));
        }
        match (&meta, &record) {
            (Some(meta), Some(record)) => mode(repo, Some(Task { meta, record, blockers: &blockers, other })),
            _ => {
                let mut m = mode(repo, None);
                m.block(Obstacle::new("unpublished", format!("{b} is not published"), &["spruce finish"]));
                m
            }
        }
    };
    if !ready {
        blockers.clear();
    }
    // of the commit that is worked on: what is not pushed yet has not been checked by what was
    let checks = match (&meta, &record) {
        (Some(m), Some(c)) => {
            let here = head.clone().filter(|_| m.status == Status::Open && ahead > 0);
            crate::checks::of_task(repo, m, c, &here.unwrap_or_else(|| crate::review::head_of(repo, m)))
        }
        _ => Default::default(),
    };
    let unresolved: Vec<Conflict> = meta.as_ref().map(|m| m.conflicts.clone()).unwrap_or_default();
    let parent = meta.as_ref().and_then(|m| crate::stack::parent(repo, m).ok().flatten());
    // locks this branch holds, and other branches' locks on files it changes (committed or not)
    let all_locks = crate::locks::held(repo);
    let held: Vec<&crate::locks::Lock> = all_locks.iter().filter(|l| l.branch == b).collect();
    let mut touched: Vec<String> = match (&meta, &head) {
        (Some(m), Some(h)) => crate::locks::branch_files(repo, m, h),
        _ => vec![],
    };
    for args in
        [&["diff", "HEAD", "--name-only", "--no-renames"][..], &["ls-files", "--others", "--exclude-standard"][..]]
    {
        touched.extend(repo.git.run(args).unwrap_or_default().lines().filter(|l| !l.is_empty()).map(String::from));
    }
    let blocking: Vec<serde_json::Value> = all_locks
        .iter()
        .filter(|l| l.branch != b)
        .filter_map(|l| touched.iter().find(|f| l.covers(f)).map(|f| json!({ "path": f, "lock": l })))
        .collect();
    let overlaps = match &head {
        Some(h) if !merging => crate::overlap::against(repo, &b, h).unwrap_or_default(),
        _ => vec![],
    };

    if !conflicts.is_empty() {
        next.push("spruce conflict take <path> --ours|--theirs".into());
        next.push("spruce pull --continue".into());
    } else if merging {
        next.push("spruce pull --continue".into());
    } else if !unresolved.is_empty() {
        next.push("spruce resolve <path>   # after removing the conflict markers".into());
    } else {
        if !requested.is_empty() {
            next.push("spruce review   # changes requested: address them".into());
        } else if !threads.is_empty() {
            next.push(format!("spruce review   # {} open thread(s) on lines", threads.len()));
        }
        if !files.is_empty() {
            next.push("spruce commit".into());
        }
        if ahead > 0 || !published {
            next.push("spruce push".into());
        }
        match &parent {
            Some(p) if p.status != Status::Open => {
                next.push(format!("spruce pull   # {} is {}: restack onto {}", p.name, p.status.as_str(), repo.main))
            }
            Some(_) => {}
            None if behind_main > 0 => next.push("spruce pull".into()),
            None => {}
        }
        if description.trim().is_empty() {
            next.push("spruce desc \"<what and why>\"".into());
        }
        if let Some(o) = overlaps.first() {
            next.push(format!("spruce branch show {}   # {}", o.branch, o.describe()));
        }
        if !ready {
            next.push("spruce finish".into());
        } else {
            let steps = crate::policy::landing_steps(&landing, &b, head.as_deref().unwrap_or_default(), &blockers);
            next.extend(steps.into_iter().filter(|h| !next.contains(h)).collect::<Vec<_>>());
        }
    }

    let mut human = format!("on {b}");
    match meta.as_ref().map(|m| m.status) {
        None => human.push_str(" (not published)"),
        Some(Status::Open) => {}
        Some(s) => human.push_str(&format!(" ({})", s.as_str())),
    }
    if ready {
        human.push_str(", ready");
    }
    if ahead > 0 {
        human.push_str(&format!(", {ahead} unpushed"));
    }
    if behind_remote > 0 {
        human.push_str(&format!(", {behind_remote} behind remote"));
    }
    if behind_main > 0 {
        human.push_str(&format!(", {behind_main} behind {}", repo.main));
    }
    human.push('\n');
    if !description.trim().is_empty() {
        human.push_str(&format!("  {}\n", first_line(&description)));
    }
    if let Some(s) = &sparse {
        human.push_str(&format!("  {}\n", crate::sparse::describe(s)));
    }
    for l in crate::records::lines(repo) {
        human.push_str(&format!("  {l}\n"));
    }
    if !held.is_empty() {
        let paths: Vec<&str> = held.iter().map(|l| l.path.as_str()).collect();
        human.push_str(&format!("  holds lock(s): {}\n", paths.join(", ")));
    }
    for x in &blocking {
        human.push_str(&format!(
            "  {} is locked by {}: this branch cannot be checkpointed or merged with that change\n",
            x["path"].as_str().unwrap_or_default(),
            x["lock"]["branch"].as_str().unwrap_or_default()
        ));
    }
    if let Some(p) = &parent {
        human.push_str(&match p.status {
            Status::Open => format!("  stacked on {} (open): lands after it\n", p.name),
            s => format!("  stacked on {} ({}): `spruce pull` restacks onto {}\n", p.name, s.as_str(), repo.main),
        });
    }
    if !general.is_empty() {
        human.push_str(&super::review::status_lines(&general));
    }
    human.push_str(&super::review::status_threads(&threads));
    for w in blockers.iter().filter(|w| w.kind == crate::policy::BlockerKind::MissingApprovals) {
        human.push_str(&format!("  {}\n", w.message));
    }
    for l in path_owners.iter().flat_map(crate::owners::PathOwners::lines) {
        human.push_str(&format!("  {l}\n"));
    }
    for l in checks.lines() {
        human.push_str(&format!("  {l}\n"));
    }
    human.push_str(&format!("  {}\n", landing.line()));
    if merging {
        human.push_str("pull in progress\n");
    }
    if !unresolved.is_empty() {
        human.push_str(&format!("conflicted ({}), committed with markers:\n", unresolved.len()));
        for c in &unresolved {
            human.push_str(&format!(
                "  ! {}{}\n",
                c.path,
                if c.markers { "" } else { " (no markers: resolve by name)" }
            ));
        }
    }
    for f in &files {
        human.push_str(&format!("  {f}\n"));
    }
    if !overlaps.is_empty() {
        human.push_str("overlaps with other branches:\n");
        for o in &overlaps {
            human.push_str(&format!("  {} {}: {}\n", if o.conflict { "!" } else { "~" }, o.branch, o.describe()));
        }
    }
    Ok(Out {
        human,
        data: json!({
            "branch": b,
            "head": head,
            "published": published,
            "status": meta.as_ref().map(|m| m.status.as_str()),
            "ready": ready,
            "ahead": ahead,
            "behind_remote": behind_remote,
            "behind_main": behind_main,
            "description": description,
            "merge_in_progress": merging,
            "conflicts": conflicts,
            "unresolved_conflicts": unresolved,
            "parent": parent.as_ref().map(|p| json!({ "name": p.name, "status": p.status.as_str() })),
            "locks": { "held": held, "blocking": blocking },
            "changes": files,
            "changes_requested": requested,
            "review_threads": threads,
            "path_owners": path_owners,
            "checks": checks.json(true),
            "landing": landing,
            "overlaps": crate::overlap::to_json(&overlaps),
            "fetched_secs_ago": crate::fetched::secs_ago(repo, Some(&b)),
            "sparse": crate::sparse::to_json(&sparse),
            "records": crate::records::to_json(repo),
        }),
        next,
    })
}

pub fn diff(repo: &Repo, branch: bool, stat: bool, args: Vec<String>) -> Result<Out> {
    let mut a = vec!["diff".to_string()];
    if stat {
        a.push("--stat".into());
    }
    if branch {
        let mh = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "no main yet"))?;
        let head = repo.head().ok_or_else(|| Error::new(USAGE, "no_commits", "no commits"))?;
        a.push(repo.git.run(&["merge-base", &mh, &head])?);
    } else if repo.head().is_some() {
        a.push("HEAD".into());
    }
    a.extend(args);
    let out = repo.cwd_git().run_owned(&a)?;
    Ok(Out::new(out.clone(), json!({ "diff": out })))
}

pub fn conflict_status(repo: &Repo) -> Result<Out> {
    let c = repo.conflicts();
    let human = if c.is_empty() { "no conflicts".to_string() } else { c.join("\n") };
    let out = Out::new(human, json!({ "conflict_paths": c, "merge_in_progress": repo.merge_in_progress() }));
    Ok(if c.is_empty() && repo.merge_in_progress() { out.next("spruce pull --continue") } else { out })
}

pub fn conflict_take(repo: &Repo, path: String, ours: bool, theirs: bool) -> Result<Out> {
    if ours == theirs {
        return Err(Error::new(USAGE, "usage", "pass exactly one of --ours / --theirs"));
    }
    let side = if ours { "--ours" } else { "--theirs" };
    let g = repo.cwd_git();
    g.run(&["checkout", side, "--", &path])?;
    if repo.is_safe() {
        stage::resolve(repo, path.clone())?;
    } else {
        g.run(&["add", "--sparse", "--", &path])?;
    }
    let left = repo.conflicts();
    let out = Out::new(format!("took {} for {path}", &side[2..]), json!({ "path": path, "remaining": left }));
    Ok(if left.is_empty() { out.next("spruce pull --continue") } else { out })
}

pub fn restore_paths(repo: &Repo, paths: Vec<String>, source: Option<String>) -> Result<Out> {
    if paths.is_empty() {
        return Err(Error::new(USAGE, "usage", "name paths to restore (or `.`), or use --step N"));
    }
    let src = source.unwrap_or_else(|| "HEAD".into());
    let mut a =
        vec!["restore".to_string(), format!("--source={src}"), "--staged".into(), "--worktree".into(), "--".into()];
    a.extend(paths.iter().cloned());
    repo.cwd_git().run_owned(&a)?;
    Ok(Out::new(format!("restored {} from {src}", paths.join(" ")), json!({ "paths": paths, "source": src })))
}

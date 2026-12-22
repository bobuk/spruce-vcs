use super::cleanup_local;
use crate::error::{CONFLICT, DIRTY, Error, GENERAL, Result, USAGE};
use crate::journal;
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::{first_line, short};
use serde_json::{Value, json};

/// How [`merge_in`] lands a branch. The default is what `spruce merge` does: fetch, land the branch's published
/// head, push main, the record and the branch delete in one atomic push, retry when the remote moves, auto-pull.
#[derive(Clone, Debug)]
pub struct MergeOpts {
    /// Only say whether it would merge cleanly (and into what tree); nothing is written.
    pub dry_run: bool,
    /// Do not fetch first (with `dry_run`: an uncertified answer).
    pub offline: bool,
    /// Land this commit (any git name of one) instead of the branch's published head: a branch that was never
    /// pushed can land. `None`: the published head (with `local_only`: the local branch, else the published one).
    pub head: Option<String>,
    /// Main must be this commit, else `main_moved` at once (no retry onto a new main), with the new main and the
    /// tree the merge gives on it in the error data (`main`, `tree`).
    pub expect_main: Option<String>,
    /// The merged tree must be this one, else `main_moved` at once, as for `expect_main`.
    pub expect_tree: Option<String>,
    /// Bring the new main into the other clean worktrees afterwards (`worktree.auto_pull` must allow it too).
    pub auto_pull: bool,
    /// More trailers for the squash commit, after spruce's own, e.g. (`Committed-By`, `CM`).
    pub trailers: Vec<(String, String)>,
    /// Land with no network (a local main only): main, the record and the branch delete in one local ref
    /// transaction; no fetch, nothing pushed, locks not released (the caller publishes the record later).
    pub local_only: bool,
    /// Sync the task's PR (`spruce pr sync`) through this gh before landing; `None`: no sync (the PR trailers
    /// come from what was synced before). Skipped for `dry_run`, `offline` and `local_only`; a failed sync does not
    /// stop the landing.
    pub gh: Option<crate::pr::Gh>,
}

impl Default for MergeOpts {
    fn default() -> Self {
        MergeOpts {
            dry_run: false,
            offline: false,
            head: None,
            expect_main: None,
            expect_tree: None,
            auto_pull: true,
            trailers: vec![],
            local_only: false,
            gh: None,
        }
    }
}

/// What a landing (or a dry run) gave.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Merged {
    pub branch: String,
    /// The squash commit on main; `None` for a dry run.
    pub commit: Option<String>,
    /// The merged tree (the squash commit's tree).
    pub tree: String,
    /// Main the branch was merged into (the squash commit's parent).
    pub main_before: String,
    /// The branch head that was landed.
    pub head: String,
    /// Files merged by declarations (the structural merge driver).
    pub structural: Vec<String>,
    /// The branch was marked ready.
    pub ready: bool,
    /// Checked against a fresh main (not `offline`).
    pub certified: bool,
    /// `git diff --shortstat` of main → the merged tree.
    pub stat: String,
    /// Journal sessions named in the squash commit (`Spruce-Journal`).
    pub journals: Vec<String>,
    /// What auto-pull did (`updated`, `skipped`); `null` for a dry run.
    pub auto_pull: Value,
}

pub fn merge(repo: &Repo, branch: Option<String>, dry_run: bool, offline: bool) -> Result<Out> {
    merge_with(repo, branch, dry_run, offline, None)
}

/// `merge`, syncing the task's PR through `gh` first (see [`MergeOpts::gh`]).
pub fn merge_with(
    repo: &Repo,
    branch: Option<String>,
    dry_run: bool,
    offline: bool,
    gh: Option<crate::pr::Gh>,
) -> Result<Out> {
    let name = match branch {
        Some(b) => b,
        None => repo.require_branch()?,
    };
    merge_in(repo, name, &MergeOpts { dry_run, offline, gh, ..MergeOpts::default() })
}

pub fn merge_in(repo: &Repo, name: String, opts: &MergeOpts) -> Result<Out> {
    let (r, title, pulled) = land(repo, &name, opts)?;
    let Some(squash) = r.commit.clone() else {
        let human = format!(
            "{name} merges cleanly into {} ({}){}{}",
            repo.main,
            r.stat,
            if r.ready { ", ready" } else { ", not marked ready" },
            if r.certified { "" } else { " — uncertified (offline)" }
        );
        return Ok(Out::new(
            human,
            json!({ "mergeable": true, "certified": r.certified, "ready": r.ready, "tree": r.tree, "stat": r.stat,
                    "main": r.main_before, "head": r.head, "structural": r.structural }),
        )
        .next(format!("spruce merge {name}")));
    };
    Ok(Out::new(
        format!(
            "merged {name} into {} as {}: {title}{}{}",
            repo.main,
            short(&squash),
            if r.structural.is_empty() {
                String::new()
            } else {
                format!("\nmerged by declarations (structural merge): {}", r.structural.join(", "))
            },
            pulled.map(|p| p.human()).unwrap_or_default()
        ),
        json!({ "merged": name, "commit": squash, "was_ready": r.ready, "stat": r.stat, "journals": r.journals,
                "auto_pull": r.auto_pull, "structural": r.structural, "tree": r.tree, "main_before": r.main_before,
                "head": r.head }),
    )
    .next("spruce start \"<summary>\""))
}

/// A trailer git reads as one: a key of letters, digits and `-`; a value on one line.
fn check_trailers(t: &[(String, String)]) -> Result<()> {
    for (k, v) in t {
        let key_ok = !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !key_ok || v.trim().is_empty() || v.contains(['\n', '\r']) {
            return Err(Error::new(USAGE, "bad_trailer", format!("not a trailer: '{k}: {v}'")));
        }
    }
    Ok(())
}

fn main_moved(main: &str, tree: &str, opts: &MergeOpts) -> Error {
    Error::new(CONFLICT, "main_moved", "main is not what the caller expected; check the new merge and try again")
        .data(json!({ "main": main, "tree": tree, "expected_main": opts.expect_main,
                      "expected_tree": opts.expect_tree }))
}

fn delete_branch(name: &str, head: &str) -> RefUpdate {
    RefUpdate { src: None, dst: format!("refs/heads/{name}"), expect: Some(head.to_string()) }
}

/// The landing itself: the typed result, the description's first line and the auto-pull report.
pub(crate) fn land(
    repo: &Repo,
    name: &str,
    opts: &MergeOpts,
) -> Result<(Merged, String, Option<super::autopull::Report>)> {
    if name == repo.main {
        return Err(Error::new(USAGE, "usage", "name the branch to merge into main"));
    }
    if opts.local_only && !repo.is_local_main() {
        return Err(Error::new(USAGE, "remote_main", "a local landing needs a local main (`main = \"local\"`)"));
    }
    check_trailers(&opts.trailers)?;
    let name = name.to_string();
    repo.holding(|| land_now(repo, name, opts))
}

fn land_now(repo: &Repo, name: String, opts: &MergeOpts) -> Result<(Merged, String, Option<super::autopull::Report>)> {
    let no_fetch = opts.offline || opts.local_only;
    let current = repo.current_branch().as_deref() == Some(name.as_str());
    // the PR's last word goes into the record before it lands; GitHub out of reach changes nothing
    if let Some(gh) = opts.gh.as_ref().filter(|_| !opts.dry_run && !no_fetch)
        && meta::read(&repo.git, &name).ok().flatten().is_some_and(|(m, _)| m.pr.is_some() && m.status == Status::Open)
    {
        crate::safe::only_refusal(crate::pr::sync_quietly(repo, gh, &name))?;
    }
    let mut last = None;
    for _ in 0..3 {
        if !no_fetch {
            repo.fetch()?;
        }
        let (m, old) = meta::read(&repo.git, &name)?.ok_or_else(|| meta::not_found(&name))?;
        match m.status {
            Status::Open => {}
            Status::Merged => {
                return Err(Error::new(USAGE, "already_merged", format!("{name} is already merged")));
            }
            Status::Closed => {
                return Err(Error::new(USAGE, "closed", format!("{name} is closed"))
                    .next(format!("spruce branch reopen {name}")));
            }
        }
        if !m.conflicts.is_empty() {
            return Err(meta::unresolved(&m));
        }
        // a stacked branch lands its own changes: replayed from the parent head it last took in
        let replay_base = match crate::stack::parent(repo, &m)? {
            Some(p) if p.status == Status::Open => {
                return Err(Error::new(
                    USAGE,
                    "parent_open",
                    format!("{name} is stacked on {}, which is not merged yet", p.name),
                )
                .data(json!({ "parent": p.name }))
                .next(format!("spruce merge --stack {name}   # {} first, then {name}", p.name))
                .next(format!("spruce merge {}", p.name)));
            }
            Some(_) => m.parent_head.clone(),
            None => None,
        };
        let head = match &opts.head {
            Some(h) => repo
                .git
                .rev(&format!("{h}^{{commit}}"))
                .ok_or_else(|| Error::not_found("commit", format!("no commit {h}")))?,
            None => {
                let found = if opts.local_only {
                    repo.local_head(&name).or_else(|| repo.remote_head(&name))
                } else if opts.offline && current {
                    repo.head()
                } else {
                    repo.remote_head(&name)
                };
                found.ok_or_else(|| {
                    Error::new(USAGE, "unpublished", format!("{name} has no pushed commits")).next("spruce push")
                })?
            }
        };
        if current && !opts.dry_run && !opts.offline && opts.head.is_none() {
            if repo.is_dirty()? {
                return Err(Error::new(DIRTY, "dirty", "uncommitted changes would be left out of the merge")
                    .next("spruce commit --push"));
            }
            let local = repo.head().expect("HEAD");
            if !opts.local_only && !repo.git.is_ancestor(&local, &head) {
                return Err(Error::new(DIRTY, "unpushed", "local commits are not pushed").next("spruce push"));
            }
        }
        crate::locks::check(repo, &name, &crate::locks::branch_files(repo, &m, &head))?;
        let main_old = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "no main yet"))?;
        check_source(repo, &name, &head, &old, &main_old)?;
        let (tree, structural) = merged_tree(repo, &name, &main_old, &head, replay_base.as_deref(), !opts.offline)?;
        let main_tree = repo.git.run(&["rev-parse", &format!("{main_old}^{{tree}}")])?;
        if tree == main_tree {
            return Err(Error::new(USAGE, "empty", format!("{name} changes nothing relative to {}", repo.main))
                .next(format!("spruce close {name}")));
        }
        if opts.expect_main.as_ref().is_some_and(|e| *e != main_old)
            || opts.expect_tree.as_ref().is_some_and(|e| *e != tree)
        {
            return Err(main_moved(&main_old, &tree, opts));
        }
        let stat = repo.git.run(&["diff", "--shortstat", &main_old, &tree])?.trim().to_string();
        let mut r = Merged {
            branch: name.clone(),
            commit: None,
            tree: tree.clone(),
            main_before: main_old.clone(),
            head: head.clone(),
            structural: structural.clone(),
            ready: meta::is_ready(repo, &m),
            certified: !opts.offline,
            stat,
            journals: vec![],
            auto_pull: Value::Null,
        };
        let title = first_line(&m.description).to_string();
        if opts.dry_run {
            return Ok((r, title, None));
        }
        if m.description.trim().is_empty() {
            return Err(Error::new(USAGE, "no_description", format!("{name} has no description"))
                .next("spruce desc \"<what and why>\""));
        }
        if !opts.local_only {
            // the journals go to their remote right after the landing: refused, they stop it
            crate::journal_sync::check(repo)?;
        }
        // only sessions of the project's own journal are named in the commit
        let sessions = crate::journal_store::project_sessions(repo, &name);
        let landed =
            BranchMeta { ready_head: Some(head.clone()), merged_by: Some(repo.identity_string()), ..m.clone() };
        let mut msg = format!("{}\n\n{}", m.description.trim(), meta::trailers(&landed));
        for s in &sessions {
            msg.push_str(&format!("Spruce-Journal: {s}\n"));
        }
        if let Some(pr) = &m.pr {
            let d = crate::pr::discussion_at(repo, &old);
            let lander = crate::pr::email_of(&repo.identity_string());
            for (k, v) in crate::pr::trailers_of(pr, d.as_ref(), &lander) {
                if !opts.trailers.iter().any(|(ok, ov)| ok.eq_ignore_ascii_case(&k) && ov.trim() == v) {
                    msg.push_str(&format!("{k}: {v}\n"));
                }
            }
        }
        for (k, v) in &opts.trailers {
            msg.push_str(&format!("{k}: {}\n", v.trim()));
        }
        let squash = repo.git.commit_tree(&tree, std::slice::from_ref(&main_old), &msg)?;
        let mut nm = m.clone();
        nm.status = Status::Merged;
        nm.merged_as = Some(squash.clone());
        nm.merged_by = landed.merged_by.clone();
        nm.head = head.clone();
        nm.parent = None;
        nm.parent_head = None;
        nm.structural = structural;
        let new_meta = meta::write(&repo.git, &nm, &[old.clone(), head.clone()], &format!("merge {}", short(&squash)))?;
        let mut ups = vec![
            RefUpdate { src: Some(squash.clone()), dst: format!("refs/heads/{}", repo.main), expect: Some(main_old) },
            RefUpdate { src: Some(new_meta), dst: meta_ref(&name), expect: Some(old) },
        ];
        let written = if opts.local_only {
            // the local branch goes in the same transaction when it is the landed head and no worktree has it
            let checked_out = || super::worktree::all(repo).iter().any(|w| w.branch.as_deref() == Some(name.as_str()));
            if repo.local_head(&name).as_deref() == Some(head.as_str()) && !checked_out() {
                ups.push(delete_branch(&name, &head));
            }
            repo.update_local(&ups)
        } else {
            // the published branch is deleted when it is the landed head (a given head may be unpublished)
            match (&opts.head, repo.remote_head(&name)) {
                (None, _) => ups.push(delete_branch(&name, &head)),
                (Some(_), Some(published)) if published == head => ups.push(delete_branch(&name, &head)),
                _ => {}
            }
            repo.push(&ups)
        };
        match written {
            Ok(()) => {
                cleanup_local(repo, &name, &head);
                if !opts.local_only {
                    crate::locks::release(repo, &name);
                    journal::try_push_journals(repo)?;
                }
                let pulled = if opts.auto_pull {
                    super::autopull::after_merge(repo, &name)
                } else {
                    super::autopull::Report { updated: vec![], skipped: vec![] }
                };
                r.commit = Some(squash);
                r.journals = sessions;
                r.auto_pull = pulled.json();
                return Ok((r, title, Some(pulled)));
            }
            Err(e) if e.slug == "remote_moved" => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    let main = repo.main_head();
    Err(last
        .map(|e| {
            let mut data = e.0.data;
            if let Value::Object(o) = &mut data {
                o.insert("main".into(), json!(main));
            }
            Error::new(CONFLICT, "main_moved", "main kept moving; try again").data(data)
        })
        .expect("retried"))
}

/// Safe mode: every commit `head` has over `main`, and the records of the branch (their history too), are clean. What
/// was pushed before is looked at as well: the landing vouches for it, and a secret taken out before the tip is still
/// one.
fn check_source(repo: &Repo, name: &str, head: &str, record: &str, main: &str) -> Result<()> {
    let Some(g) = &repo.guard else { return Ok(()) };
    let mut batch = g.batch();
    let sources = [(format!("refs/heads/{name}"), head.to_string()), (meta_ref(name), record.to_string())];
    crate::safe::history::walk(&repo.git, &sources, &[main.to_string()], &mut batch)?;
    batch.done("landing")
}

/// The tree of `head` merged into `main` (`base`: the merge base to use, for a stacked branch) and the files the
/// structural driver merged; a conflict is an error with its paths and the main it was merged with.
fn merged_tree(
    repo: &Repo,
    name: &str,
    main: &str,
    head: &str,
    base: Option<&str>,
    certified: bool,
) -> Result<(String, Vec<String>)> {
    // the lock-file merge driver regenerates locks from this merge's two sides
    let mut mt = vec!["merge-tree".to_string(), "--write-tree".into(), "--name-only".into(), "--no-messages".into()];
    if let Some(b) = base {
        mt.push(format!("--merge-base={b}"));
    }
    mt.push(main.to_string());
    mt.push(head.to_string());
    let mt: Vec<&str> = mt.iter().map(String::as_str).collect();
    // the code merge driver lists the files it merged by declarations
    let log = crate::lockmerge::StructuralLog::new(repo);
    let git = repo
        .git
        .with_env(crate::lockmerge::OURS_ENV, main)
        .with_env(crate::lockmerge::THEIRS_ENV, head)
        .with_env(crate::lockmerge::STRUCTURAL_ENV, &log.path());
    let out = crate::safe::quarantine::merge_tree(&git, &mt, "merge")?;
    let structural = log.take();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines = text.lines();
    let tree = lines.next().unwrap_or("").to_string();
    match out.status.code() {
        Some(0) => Ok((tree, structural)),
        Some(1) => {
            let mut paths: Vec<String> = lines.filter(|l| !l.is_empty()).map(String::from).collect();
            paths.dedup();
            let data = json!({ "conflict_paths": paths, "certified": certified, "main": main });
            Err(Error::conflict(paths, format!("{name} conflicts with {}", repo.main))
                .data(data)
                .next(format!("spruce switch {name}"))
                .next("spruce pull")
                .next("spruce push"))
        }
        _ => Err(Error::new(GENERAL, "merge_tree", String::from_utf8_lossy(&out.stderr).trim().to_string())),
    }
}

/// `spruce merge --stack NAME`: land the open branches it is stacked on, bottom first, then NAME.
pub fn merge_stack(repo: &Repo, name: String) -> Result<Out> {
    let chain = crate::stack::chain(repo, &name)?;
    if repo.is_safe()
        && let Some(main) = repo.main_head()
    {
        // the whole stack before the first of it lands
        for b in &chain {
            let (m, old) = meta::read(&repo.git, b)?.ok_or_else(|| meta::not_found(b))?;
            check_source(repo, b, &crate::stack::head_of(repo, &m), &old, &main)?;
        }
    }
    let mut lines = vec![];
    let mut landed = vec![];
    for b in &chain {
        let out = merge_in(repo, b.clone(), &MergeOpts::default())?;
        lines.push(out.human.lines().next().unwrap_or_default().to_string());
        landed.push(json!({ "branch": b, "commit": out.data["commit"] }));
    }
    Ok(Out::new(lines.join("\n"), json!({ "merged": chain, "landings": landed })).next("spruce start \"<summary>\""))
}

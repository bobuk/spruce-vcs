use super::cleanup_local;
use crate::error::{CONFLICT, DIRTY, Error, GENERAL, Result, USAGE};
use crate::journal;
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::{first_line, short};
use serde_json::json;

pub fn merge(repo: &Repo, branch: Option<String>, dry_run: bool, offline: bool) -> Result<Out> {
    let name = match branch {
        Some(b) => b,
        None => repo.require_branch()?,
    };
    merge_in(repo, name, dry_run, offline)
}

pub fn merge_in(repo: &Repo, name: String, dry_run: bool, offline: bool) -> Result<Out> {
    if name == repo.main {
        return Err(Error::new(USAGE, "usage", "name the branch to merge into main"));
    }
    let current = repo.current_branch().as_deref() == Some(name.as_str());
    let mut last = None;
    for _ in 0..3 {
        if !offline {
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
                .next(format!("spruce merge --stack {name}   # {} first, then {name}", p.name))
                .next(format!("spruce merge {}", p.name)));
            }
            Some(_) => m.parent_head.clone(),
            None => None,
        };
        let head = if offline && current { repo.head() } else { repo.remote_head(&name) }.ok_or_else(|| {
            Error::new(USAGE, "unpublished", format!("{name} has no pushed commits")).next("spruce push")
        })?;
        if current && !offline && !dry_run {
            if repo.is_dirty()? {
                return Err(Error::new(DIRTY, "dirty", "uncommitted changes would be left out of the merge")
                    .next("spruce commit --push"));
            }
            let local = repo.head().expect("HEAD");
            if !repo.git.is_ancestor(&local, &head) {
                return Err(Error::new(DIRTY, "unpushed", "local commits are not pushed").next("spruce push"));
            }
        }
        crate::locks::check(repo, &name, &crate::locks::branch_files(repo, &m, &head))?;
        let main_old = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "no main yet"))?;
        // the lock-file merge driver regenerates locks from this merge's two sides
        let mut mt =
            vec!["merge-tree".to_string(), "--write-tree".into(), "--name-only".into(), "--no-messages".into()];
        if let Some(b) = &replay_base {
            mt.push(format!("--merge-base={b}"));
        }
        mt.push(main_old.clone());
        mt.push(head.clone());
        let mt: Vec<&str> = mt.iter().map(String::as_str).collect();
        // the code merge driver lists the files it merged by declarations
        let log = crate::lockmerge::StructuralLog::new(repo);
        let out = repo
            .git
            .with_env(crate::lockmerge::OURS_ENV, &main_old)
            .with_env(crate::lockmerge::THEIRS_ENV, &head)
            .with_env(crate::lockmerge::STRUCTURAL_ENV, &log.path())
            .output(&mt, None)?;
        let structural = log.take();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut lines = text.lines();
        let tree = lines.next().unwrap_or("").to_string();
        match out.status.code() {
            Some(0) => {}
            Some(1) => {
                let mut paths: Vec<String> = lines.filter(|l| !l.is_empty()).map(String::from).collect();
                paths.dedup();
                return Err(Error::new(CONFLICT, "conflict", format!("{name} conflicts with {}", repo.main))
                    .data(json!({ "conflict_paths": paths, "certified": !offline }))
                    .next(format!("spruce switch {name}"))
                    .next("spruce pull")
                    .next("spruce push"));
            }
            _ => {
                return Err(Error::new(GENERAL, "merge_tree", String::from_utf8_lossy(&out.stderr).trim().to_string()));
            }
        }
        let main_tree = repo.git.run(&["rev-parse", &format!("{main_old}^{{tree}}")])?;
        if tree == main_tree {
            return Err(Error::new(USAGE, "empty", format!("{name} changes nothing relative to {}", repo.main))
                .next(format!("spruce close {name}")));
        }
        let ready = meta::is_ready(repo, &m);
        let stat = repo.git.run(&["diff", "--shortstat", &main_old, &tree])?.trim().to_string();
        if dry_run {
            let human = format!(
                "{name} merges cleanly into {} ({stat}){}{}",
                repo.main,
                if ready { ", ready" } else { ", not marked ready" },
                if offline { " — uncertified (offline)" } else { "" }
            );
            return Ok(Out::new(
                human,
                json!({ "mergeable": true, "certified": !offline, "ready": ready, "tree": tree, "stat": stat }),
            )
            .next(format!("spruce merge {name}")));
        }
        if m.description.trim().is_empty() {
            return Err(Error::new(USAGE, "no_description", format!("{name} has no description"))
                .next("spruce desc \"<what and why>\""));
        }
        let sessions = journal::sessions_for_branch(repo, &name).unwrap_or_default();
        let landed =
            BranchMeta { ready_head: Some(head.clone()), merged_by: Some(repo.identity_string()), ..m.clone() };
        let mut msg = format!("{}\n\n{}", m.description.trim(), meta::trailers(&landed));
        for s in &sessions {
            msg.push_str(&format!("Spruce-Journal: {s}\n"));
        }
        let squash = repo.git.commit_tree(&tree, std::slice::from_ref(&main_old), &msg)?;
        let mut nm = m.clone();
        nm.status = Status::Merged;
        nm.merged_as = Some(squash.clone());
        nm.merged_by = landed.merged_by.clone();
        nm.head = head.clone();
        nm.parent = None;
        nm.parent_head = None;
        nm.structural = structural.clone();
        let new_meta = meta::write(&repo.git, &nm, &[old.clone(), head.clone()], &format!("merge {}", short(&squash)))?;
        let ups = [
            RefUpdate { src: Some(squash.clone()), dst: format!("refs/heads/{}", repo.main), expect: Some(main_old) },
            RefUpdate { src: Some(new_meta), dst: meta_ref(&name), expect: Some(old) },
            RefUpdate { src: None, dst: format!("refs/heads/{name}"), expect: Some(head.clone()) },
        ];
        match repo.push(&ups) {
            Ok(()) => {
                cleanup_local(repo, &name, &head);
                crate::locks::release(repo, &name);
                journal::push_journals(repo);
                let pulled = super::autopull::after_merge(repo, &name);
                return Ok(Out::new(
                    format!(
                        "merged {name} into {} as {}: {}{}{}",
                        repo.main,
                        short(&squash),
                        first_line(&m.description),
                        if structural.is_empty() {
                            String::new()
                        } else {
                            format!("\nmerged by declarations (structural merge): {}", structural.join(", "))
                        },
                        pulled.human()
                    ),
                    json!({ "merged": name, "commit": squash, "was_ready": ready, "stat": stat, "journals": sessions,
                            "auto_pull": pulled.json(), "structural": structural }),
                )
                .next("spruce start \"<summary>\""));
            }
            Err(e) if e.slug == "remote_moved" => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last
        .map(|e| Error::new(CONFLICT, "main_moved", "main kept moving; try again").data(e.0.data))
        .expect("retried"))
}

/// `spruce merge --stack NAME`: land the open branches it is stacked on, bottom first, then NAME.
pub fn merge_stack(repo: &Repo, name: String) -> Result<Out> {
    let chain = crate::stack::chain(repo, &name)?;
    let mut lines = vec![];
    let mut landed = vec![];
    for b in &chain {
        let out = merge_in(repo, b.clone(), false, false)?;
        lines.push(out.human.lines().next().unwrap_or_default().to_string());
        landed.push(json!({ "branch": b, "commit": out.data["commit"] }));
    }
    Ok(Out::new(lines.join("\n"), json!({ "merged": chain, "landings": landed })).next("spruce start \"<summary>\""))
}

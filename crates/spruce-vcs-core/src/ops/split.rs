//! `spruce split NAME --paths P... --name NEW "<summary>"`: move the changes a task makes to some paths into a new
//! task. NEW gets those changes on the same base; NAME keeps the rest (a checkpoint that puts the paths back as
//! they are on its base). Both stay open.

use crate::error::{CONFLICT, DIRTY, Error, Result, USAGE};
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::{now, rand_hex, short, slug};
use serde_json::json;

/// `onto`'s tree with `files` taken from `from` (a file `from` does not have is removed).
fn overlay(repo: &Repo, onto: &str, from: &str, files: &[String]) -> Result<String> {
    let idx = repo.git_dir.join(format!("spruce-split-{}.index", rand_hex(8)));
    let g = repo.git.with_env("GIT_INDEX_FILE", &idx.to_string_lossy());
    let res = (|| {
        g.run(&["read-tree", onto])?;
        let mut rm = vec!["rm", "--cached", "-q", "--ignore-unmatch", "--"];
        rm.extend(files.iter().map(String::as_str));
        g.run(&rm)?;
        let mut ls = vec!["ls-tree", "-z", "--full-tree", from, "--"];
        ls.extend(files.iter().map(String::as_str));
        let entries = g.run(&ls)?;
        if !entries.is_empty() {
            g.run_input(&["update-index", "-z", "--index-info"], Some(entries.as_bytes()))?;
        }
        crate::safe::stage::index_tree(&g, "split")
    })();
    let _ = std::fs::remove_file(&idx);
    res.map(|t| t.trim().to_string())
}

pub fn split(repo: &Repo, name: String, paths: Vec<String>, new: Option<String>, summary: String) -> Result<Out> {
    repo.holding(|| split_now(repo, name, paths, new, summary))
}

fn split_now(repo: &Repo, name: String, paths: Vec<String>, new: Option<String>, summary: String) -> Result<Out> {
    // (what safe mode asks before is part of the publication)
    let _publication = repo.publication();
    if paths.is_empty() {
        return Err(Error::new(USAGE, "no_paths", "name the paths to move with --paths"));
    }
    let _ = repo.fetch_soft();
    let (m, _) = meta::read(&repo.git, &name)?.ok_or_else(|| meta::not_found(&name))?;
    if m.status != Status::Open {
        return Err(Error::new(USAGE, "not_open", format!("{name} is {}", m.status.as_str())));
    }
    if !m.conflicts.is_empty() {
        return Err(meta::unresolved(&m));
    }
    let remote = repo.remote_head(&name);
    let local = repo.local_head(&name);
    let head = local.clone().or(remote.clone()).ok_or_else(|| meta::not_found(&name))?;
    if let Some(r) = &remote
        && !repo.git.is_ancestor(r, &head)
    {
        return Err(Error::new(DIRTY, "behind_remote", format!("{name} on the remote has commits this clone lacks"))
            .next(format!("spruce switch {name} && spruce pull")));
    }
    let base = crate::stack::diff_base(repo, &m, &head).unwrap_or_else(|| m.base.clone());
    // paths are relative to the current directory
    let rel: Vec<String> = paths
        .iter()
        .map(|p| {
            let abs = repo.cwd.join(p);
            abs.strip_prefix(&repo.root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone())
        })
        .map(|p| if p.is_empty() { ".".into() } else { p })
        .collect();
    let mut diff = vec!["diff", "--name-only", "--no-renames", &base, &head, "--"];
    diff.extend(rel.iter().map(String::as_str));
    let moved: Vec<String> = repo.git.run(&diff)?.lines().filter(|l| !l.is_empty()).map(String::from).collect();
    if moved.is_empty() {
        return Err(Error::new(USAGE, "nothing_to_split", format!("{name} changes nothing under {}", rel.join(", "))));
    }
    let all = repo.git.run(&["diff", "--name-only", "--no-renames", &base, &head])?;
    let kept: Vec<String> =
        all.lines().filter(|l| !l.is_empty() && !moved.iter().any(|m| m == l)).map(String::from).collect();

    let summary = if summary.trim().is_empty() { format!("Split from {name}: {}", moved.join(", ")) } else { summary };
    let user = repo.user();
    let explicit = new.is_some();
    let mut new = new.unwrap_or_else(|| slug(&summary));
    if new.is_empty() {
        new = format!("{name}-split");
    }
    super::check_name(repo, &new)?;
    if super::branch::taken(repo, &new) {
        if explicit {
            return Err(Error::new(USAGE, "branch_exists", format!("branch '{new}' already exists")));
        }
        new = format!("{new}-{}", rand_hex(4));
    }
    if let Some(other) = super::clash(repo, &new) {
        if explicit {
            return Err(super::clash_err(&new, &other));
        }
        new = format!("{new}-{}", rand_hex(4));
    }

    let msg = repo.config.checkpoint.message.clone();
    let new_head = repo.git.commit_tree(&overlay(repo, &base, &head, &moved)?, std::slice::from_ref(&base), &msg)?;
    let rest = repo.git.commit_tree(&overlay(repo, &head, &base, &moved)?, std::slice::from_ref(&head), &msg)?;

    let nm = BranchMeta {
        format: meta::FORMAT,
        name: new.clone(),
        author: user,
        created: now(),
        base: base.clone(),
        status: Status::Open,
        head: new_head.clone(),
        description: summary.trim().to_string(),
        parent: m.parent.clone(),
        parent_head: m.parent_head.clone(),
        split_from: Some(name.clone()),
        ..Default::default()
    };
    let c = meta::write(&repo.git, &nm, std::slice::from_ref(&new_head), &format!("split from {name}"))?;
    let name_ref = format!("refs/heads/{name}");
    let ups = [
        RefUpdate { src: Some(rest.clone()), dst: name_ref.clone(), expect: remote.clone() },
        RefUpdate { src: Some(new_head.clone()), dst: format!("refs/heads/{new}"), expect: None },
        RefUpdate { src: Some(c), dst: meta_ref(&new), expect: None },
    ];
    // refused before anything moves
    repo.check_push(&ups)?;
    meta::check_next(repo, &name, None)?;

    // NAME: move its branch (and the worktree it is checked out in) to the checkpoint without those paths
    match crate::oplog::checked_out_in(repo, &name_ref) {
        Some(dir) => {
            repo.git.at(&dir).run(&["reset", "-q", "--keep", &rest]).map_err(|e| {
                Error::new(
                    DIRTY,
                    "dirty",
                    format!("{name}'s worktree has uncommitted changes to these files: {}", e.0.message),
                )
                .next("spruce commit")
            })?;
            // the operation log sees local branch moves by itself
        }
        None if local.is_some() => repo.update_local(&[RefUpdate {
            src: Some(rest.clone()),
            dst: name_ref.clone(),
            expect: Some(head.clone()),
        }])?,
        None => {}
    }

    repo.git.run(&["branch", &new, &new_head])?;
    repo.git.run(&["config", &super::branch::summary_key(&new), summary.trim()])?;
    repo.push(&ups)
        .map_err(|e| if e.code() == CONFLICT { e.next(format!("spruce split {name} ...   # again")) } else { e })?;
    meta::mutate(repo, &name, &format!("split {} file(s) into {new}", moved.len()), |m| {
        m.head = rest.clone();
        Ok(())
    })?;

    let human = format!(
        "split {} file(s) from {name} into {new} ({}): {}\n{name} keeps {} file(s){}",
        moved.len(),
        short(&new_head),
        moved.join(", "),
        kept.len(),
        if kept.is_empty() { " (nothing left: close it, or keep working in it)" } else { "" }
    );
    Ok(Out::new(
        human,
        json!({ "branch": name, "new": new, "moved": moved, "kept": kept, "base": base, "head": rest, "new_head": new_head }),
    )
    .next(format!("spruce switch {new}"))
    .next(format!("spruce finish   # in {name}, when its part is done")))
}

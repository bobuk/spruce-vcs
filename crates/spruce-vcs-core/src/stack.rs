//! Stacked tasks: a branch started on top of another open branch (`spruce start --on PARENT`). It follows its
//! parent while the parent is open; once the parent lands (or is closed), its own changes are replayed onto main.

use crate::error::{Error, Result, USAGE};
use crate::meta::{self, BranchMeta, Conflict, Status};
use crate::repo::Repo;

/// The parent's metadata, when the branch is stacked.
pub fn parent(repo: &Repo, m: &BranchMeta) -> Result<Option<BranchMeta>> {
    match &m.parent {
        Some(p) => Ok(meta::read(&repo.git, p)?.map(|(pm, _)| pm)),
        None => Ok(None),
    }
}

/// Head of a branch as published (else as the metadata knows it).
pub fn head_of(repo: &Repo, m: &BranchMeta) -> String {
    repo.remote_head(&m.name).or_else(|| repo.local_head(&m.name)).unwrap_or_else(|| m.head.clone())
}

/// Where the branch's own changes start: its open parent's head (merge base with it), else main's.
pub fn diff_base(repo: &Repo, m: &BranchMeta, head: &str) -> Option<String> {
    if let Ok(Some(p)) = parent(repo, m)
        && p.status == Status::Open
    {
        return repo.git.run(&["merge-base", &head_of(repo, &p), head]).ok();
    }
    repo.main_head().and_then(|mh| repo.git.run(&["merge-base", &mh, head]).ok())
}

/// `merge --stack`: the chain of open parents below a branch, bottom first (the branch itself last).
pub fn chain(repo: &Repo, name: &str) -> Result<Vec<String>> {
    let mut out = vec![name.to_string()];
    let mut cur = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?.0;
    while let Some(p) = parent(repo, &cur)?.filter(|p| p.status == Status::Open) {
        if out.contains(&p.name) {
            return Err(Error::new(USAGE, "stack_cycle", format!("{} is stacked on itself", p.name)));
        }
        out.insert(0, p.name.clone());
        cur = p;
    }
    Ok(out)
}

/// Replay the changes `since..head` onto `onto`: a three-way merge with `since` as the base. Returns the tree
/// (conflicted files carry markers) and the conflicts.
pub fn replay(repo: &Repo, since: &str, onto: &str, head: &str, with: &str) -> Result<(String, Vec<Conflict>)> {
    let base = format!("--merge-base={since}");
    let args = ["merge-tree", "--write-tree", "--no-messages", &base, onto, head];
    let out = crate::safe::quarantine::merge_tree(&repo.git, &args, "restack")?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines = text.lines();
    let tree = lines.next().unwrap_or("").to_string();
    if tree.is_empty() || !matches!(out.status.code(), Some(0) | Some(1)) {
        return Err(Error::new(
            crate::error::GENERAL,
            "merge_tree",
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    // conflicted entries: "<mode> <blob> <stage>\t<path>"
    let mut conflicts: Vec<Conflict> = vec![];
    for l in lines.take_while(|l| !l.is_empty()) {
        let Some((info, path)) = l.split_once('\t') else { continue };
        let f: Vec<&str> = info.split_whitespace().collect();
        let (Some(blob), Some(stage)) = (f.get(1), f.get(2)) else { continue };
        let i = match conflicts.iter().position(|c| c.path == path) {
            Some(i) => i,
            None => {
                conflicts.push(Conflict { path: path.to_string(), with: with.to_string(), ..Default::default() });
                conflicts.len() - 1
            }
        };
        match *stage {
            "1" => conflicts[i].base = blob.to_string(),
            "2" => conflicts[i].ours = blob.to_string(),
            "3" => conflicts[i].theirs = blob.to_string(),
            _ => {}
        }
    }
    for c in &mut conflicts {
        c.markers = repo
            .git
            .show_file(&tree, &c.path)
            .is_some_and(|t| t.lines().any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> ")));
    }
    Ok((tree, conflicts))
}

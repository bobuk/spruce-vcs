pub mod autopull;
pub mod branch;
pub mod history;
pub mod merge;
pub mod paths;
pub mod revert;
pub mod review;
pub mod setup;
pub mod split;
pub mod throwaway;
pub mod undo;
pub mod work;
pub mod worktree;
pub mod worktree_gc;

use crate::error::{Error, Result, USAGE};
use crate::repo::Repo;

/// A name for a new branch: a valid git branch name (`/` is allowed: `cm/<ticket>`, `feature/x`), not main, not
/// shadowing a remote-tracking ref, and not clashing with an existing branch (see [`clash`]).
pub fn validate_name(repo: &Repo, name: &str) -> Result<()> {
    check_name(repo, name)?;
    match clash(repo, name) {
        Some(other) => Err(clash_err(name, &other)),
        None => Ok(()),
    }
}

/// `validate_name` without the clash check.
pub(crate) fn check_name(repo: &Repo, name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == repo.main
        || name == "HEAD"
        || name.starts_with("refs/")
        || name.starts_with(&format!("{}/", repo.remote))
        || name.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        || !repo.git.ok(&["check-ref-format", "--branch", name]);
    if bad {
        return Err(Error::new(USAGE, "bad_name", format!("invalid branch name '{name}'")));
    }
    Ok(())
}

/// An existing branch git cannot keep next to `name`: `cm` and `cm/x` cannot both exist, since a ref is a file and
/// a directory at once (`refs/heads/cm`, `refs/spruce/branches/cm`). Looks at local and remote branches, main, and
/// every branch spruce knows of, merged and closed ones too (their metadata ref stays).
pub(crate) fn clash(repo: &Repo, name: &str) -> Option<String> {
    let remote = format!("refs/remotes/{}/", repo.remote);
    let prefixes = ["refs/heads/", "refs/spruce/branches/", remote.as_str()];
    let out = repo.git.run(&["for-each-ref", "--format=%(refname)", "refs/heads/", "refs/spruce/branches/", &remote]);
    let mut names: Vec<String> = out
        .unwrap_or_default()
        .lines()
        .filter_map(|r| prefixes.iter().find_map(|p| r.strip_prefix(p)))
        .filter(|n| *n != "HEAD")
        .map(String::from)
        .collect();
    names.push(repo.main.clone());
    let under = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|r| r.starts_with('/'));
    names.sort();
    names.into_iter().find(|n| under(name, n) || under(n, name))
}

pub(crate) fn clash_err(name: &str, other: &str) -> Error {
    let (short, long) = if other.len() < name.len() { (other, name) } else { (name, other) };
    Error::new(
        USAGE,
        "name_clash",
        format!(
            "branch name '{name}' clashes with branch '{other}': git cannot keep '{short}' and '{long}' side by side \
             (a branch cannot also be a folder of branches)"
        ),
    )
    .data(serde_json::json!({ "clashes_with": other }))
}

/// After a branch was closed or merged: get off it if possible and drop the local copy.
pub fn cleanup_local(repo: &Repo, name: &str, final_head: &str) {
    if repo.current_branch().as_deref() == Some(name) {
        if repo.is_dirty().unwrap_or(true) {
            return;
        }
        if let Some(mh) = repo.main_head()
            && repo.git.run(&["switch", "-q", "--detach", &mh]).is_err()
        {
            return;
        }
    }
    if let Some(local) = repo.local_head(name)
        && (local == final_head || repo.git.is_ancestor(&local, final_head))
    {
        let _ = repo.git.run(&["branch", "-q", "-D", name]);
    }
}

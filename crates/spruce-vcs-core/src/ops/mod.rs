pub mod autopull;
pub mod branch;
pub mod history;
pub mod merge;
pub mod revert;
pub mod review;
pub mod setup;
pub mod split;
pub mod undo;
pub mod work;
pub mod worktree;

use crate::error::{Error, Result, USAGE};
use crate::repo::Repo;

pub fn validate_name(repo: &Repo, name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == repo.main
        || name.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '\\')
        || !repo.git.ok(&["check-ref-format", "--branch", name]);
    if bad {
        return Err(Error::new(USAGE, "bad_name", format!("invalid branch name '{name}'")));
    }
    Ok(())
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

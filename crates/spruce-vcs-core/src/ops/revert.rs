//! `spruce revert`: undo a task on main through a new task branch that lands like any other (by a person, or by an
//! agent where main allows it: see [`crate::agent_landing`]).

use super::{branch, work};
use crate::error::{CONFLICT, Error, Result, USAGE};
use crate::meta;
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{short, slug};
use serde_json::json;

pub fn revert(repo: &Repo, target: String, name: Option<String>) -> Result<Out> {
    let _ = repo.fetch_soft();
    let main_head = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "the remote has no main branch"))?;
    // a merged task branch, or a commit on main
    let sha = match meta::read(&repo.git, &target).ok().flatten().and_then(|(m, _)| m.merged_as) {
        Some(c) => c,
        None => repo.git.rev(&format!("{target}^{{commit}}")).ok_or_else(|| {
            Error::new(USAGE, "unknown", format!("'{target}' is neither a merged task nor a commit"))
                .next("spruce branch list --all")
        })?,
    };
    if !(sha == main_head || repo.git.is_ancestor(&sha, &main_head)) {
        return Err(Error::new(USAGE, "not_on_main", format!("{} is not on {}", short(&sha), repo.main)));
    }
    let title = repo.git.run(&["log", "-1", "--format=%s", &sha])?;
    let task = repo
        .git
        .run(&["log", "-1", "--format=%(trailers:key=Spruce-Branch,valueonly,separator=)", &sha])
        .ok()
        .filter(|s| !s.trim().is_empty());
    let desc = format!(
        "Revert \"{title}\"\n\nThis reverts {sha}{}.",
        task.as_ref().map(|t| format!(" (task {})", t.trim())).unwrap_or_default()
    );
    let name = name.unwrap_or_else(|| {
        let s = slug(task.as_deref().unwrap_or(&title));
        format!("revert-{}", s.chars().take(33).collect::<String>().trim_end_matches('-'))
    });
    if repo.is_safe() {
        // what the revert brings back, and the changes here that go into its commit, before the branch for it is made
        let texts = [("description.md", desc.as_str()), ("ref-name", name.as_str())];
        repo.safe_texts("revert", &texts)?;
        crate::safe::stage::check_changes(repo, "revert")?;
        let (base, onto) = (format!("--merge-base={sha}"), format!("{sha}^"));
        if repo.git.rev(&onto).is_some() {
            let args = ["merge-tree", "--write-tree", "--no-messages", &base, &main_head, &onto];
            crate::safe::quarantine::merge_check(&repo.git, &args, "revert")?;
        }
    }
    branch::start_in(repo, &format!("Revert \"{title}\""), Some(name.clone()), false, None)?;
    meta::mutate(repo, &name, "desc", |m| {
        m.description = desc.clone();
        Ok(())
    })?;
    if let Err(e) = crate::safe::stage::revert(repo, &sha) {
        let files = repo.conflicts();
        if files.is_empty() {
            return Err(e);
        }
        return Err(Error::new(
            CONFLICT,
            "conflict",
            format!("reverting {} conflicts with later work in {} file(s)", short(&sha), files.len()),
        )
        .data(json!({ "branch": name, "files": files }))
        .next("spruce conflict status")
        .next("spruce commit")
        .next("spruce finish"));
    }
    let commit = work::commit_after(repo, &[], false, true)?;
    Ok(Out::new(
        format!("{name}: reverts {} \"{title}\"; review it, then finish", short(&sha)),
        json!({ "branch": name, "reverts": sha, "commit": commit, "description": desc }),
    )
    .next("spruce diff")
    .next("spruce finish"))
}

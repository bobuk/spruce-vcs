//! `spruce revert`: undo a task on main through a new task branch that lands like any other (by a person, or by an
//! agent where main allows it: see [`crate::agent_landing`]).
//!
//! The record of that task names the landing it takes back ([`FILE`]). Preparing it says nothing about the landing; when
//! it lands itself, the same push writes [`BranchMeta::reverted`] into the record of the task that is taken back.

use super::{branch, work};
use crate::error::{CONFLICT, Error, Result, USAGE};
use crate::meta::{self, BranchMeta, Reverted, meta_ref};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::{short, slug};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The file in the record of a revert task that names what it reverts. (Its description does too, and anybody may write
/// another one.)
pub(crate) const FILE: &str = "revert.toml";

#[derive(Serialize, Deserialize)]
struct Reverts {
    #[serde(default)]
    format: u32,
    /// The commit on main.
    commit: String,
}

/// [`FILE`] for a task that reverts `commit`: (name, blob).
pub(crate) fn names(repo: &Repo, commit: &str) -> Result<(String, String)> {
    let text = toml::to_string(&Reverts { format: meta::FORMAT, commit: commit.into() })?;
    repo.check_record(FILE, text.as_bytes(), "")?;
    Ok((FILE.into(), repo.write_blob(text.as_bytes())?))
}

/// What the task whose record is the commit (or the ref) `record` reverts, if it is a revert. (Every landing asks: from the
/// files of git, with no process, where they tell.)
pub(crate) fn of(repo: &Repo, record: &str) -> Option<String> {
    let found = repo.git.read_commit_files(record, &[FILE], &[]).ok()??;
    let (_, text) = found.files.into_iter().next()??;
    let r: Reverts = toml::from_str(std::str::from_utf8(&text).ok()?).ok()?;
    Some(r.commit)
}

/// The revert of `commit` lands as `by`: the change of the record of the task that had landed as `commit`. `None`: there
/// is none, or it says so already.
pub(crate) fn note(repo: &Repo, commit: &str, by: &str) -> Result<Option<RefUpdate>> {
    let args = ["log", "-1", "--format=%(trailers:key=Spruce-Branch,valueonly,separator=)", commit, "--"];
    let task = repo.git.run(&args).unwrap_or_default().trim().to_string();
    if task.is_empty() {
        return Ok(None);
    }
    let Some((m, old)) = meta::read(&repo.git, &task)? else { return Ok(None) };
    if m.merged_as.as_deref() != Some(commit) || m.reverted.iter().any(|r| r.merged_as == commit) {
        return Ok(None);
    }
    let mut nm = m.clone();
    nm.reverted.push(Reverted { merged_as: commit.into(), reverted_by: by.into() });
    let c = meta::write(&repo.git, &nm, &[old.clone(), m.head.clone()], &format!("reverted by {}", short(by)))?;
    Ok(Some(RefUpdate { src: Some(c), dst: meta_ref(&task), expect: Some(old) }))
}

/// The task `name` was landed as `by` by another program and is recorded so: when it is a revert, say so of what it reverts.
/// The landing stands whatever happens here: a failure is a warning.
pub(crate) fn landed(repo: &Repo, name: &str, by: &str) {
    let Some(commit) = of(repo, &meta_ref(name)) else { return };
    crate::pr::close::cancel(repo, &commit, by);
    let noted = note(repo, &commit, by).and_then(|u| u.map_or(Ok(()), |u| repo.push(&[u])));
    if let Err(e) = noted {
        repo.journal_warning(format!("the record of what {name} reverts does not say so: {}", e.message));
    }
}

/// All that the record `after` has new over `before` is that the task was reverted by `by`: what [`note`] writes.
pub(crate) fn is_note(repo: &Repo, before: &str, after: &str, by: &str) -> bool {
    let read = |c: &str| meta::read_commit(&repo.git, c).ok();
    let text = |m: &BranchMeta| toml::to_string(m).unwrap_or_default();
    let (Some(b), Some(mut a)) = (read(before), read(after)) else { return false };
    let noted = a.reverted.pop().is_some_and(|r| r.reverted_by == by);
    noted && text(&a) == text(&b)
}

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
    let reverts = |m: &mut BranchMeta, _: &(), _: &[(String, String)]| {
        m.description = desc.clone();
        Ok(vec![names(repo, &sha)?])
    };
    meta::change_files(repo, &name, || Ok(()), |_| "desc".into(), reverts)?;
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

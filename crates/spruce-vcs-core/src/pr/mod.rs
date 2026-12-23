//! GitHub pull requests as part of a task (`spruce pr`), through the user's `gh` login.
//!
//! The task's metadata (`branch.toml`) names its PR (`pr = {host, repo, number, ...}`). `pr sync` keeps the whole
//! discussion in `pr.toml` next to `review.toml` in the task's meta commit, with downloaded attachments as blobs
//! `pr-file-<sha256>.<ext>` beside it, so it travels with the other records. A review that requests changes (or
//! approves) also becomes a spruce review comment by `github:@login`. Threads on lines go both ways (`threads.rs`).

pub mod cmd;
mod data;
pub(crate) mod gh;
mod ops;
mod sync;
mod threads;

pub use data::{
    Attachment, Discussion, LineComment, PrCheck, PrComment, PrCommit, PrEvent, PrMessage, PrReview, PrThread,
};
pub use gh::{Gh, GhRepo, parse_pr_url, parse_remote_url};
pub use sync::{FILE_CAP, TASK_CAP};
pub(crate) use threads::describe;

use crate::error::Result;
use crate::meta;
use crate::repo::Repo;
use serde::{Deserialize, Serialize};

/// The file in the meta commit that keeps the discussion.
pub const FILE: &str = "pr.toml";
/// Attachment blobs in the meta commit: `pr-file-<sha256>.<ext>`.
pub const FILE_PREFIX: &str = "pr-file-";

/// The pull request of a task, as its metadata keeps it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrRef {
    /// `github.com`, or a GitHub Enterprise host.
    pub host: String,
    /// `owner/name` of the repository the PR is in.
    pub repo: String,
    pub number: u64,
    pub url: String,
    /// GitHub login of who opened it.
    pub author: String,
    /// `owner/name` the PR's branch lives in (a fork), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_repo: Option<String>,
    /// Where `spruce push` also pushes the task's code (a remote name, or the fork's URL: `pr open` adds no
    /// remote); `None` or the task remote: nothing more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The PR's branch name in `head_repo`, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_branch: Option<String>,
}

impl PrRef {
    /// `owner/name#n`, the `PR:` trailer's value.
    pub fn key(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    #[default]
    Open,
    Draft,
    Merged,
    Closed,
}

impl PrState {
    pub fn as_str(&self) -> &'static str {
        match self {
            PrState::Open => "open",
            PrState::Draft => "draft",
            PrState::Merged => "merged",
            PrState::Closed => "closed",
        }
    }
}

/// A task made for (or found with) a PR.
#[derive(Serialize, Clone, Debug)]
pub struct PrTask {
    pub branch: String,
    pub head: String,
    pub pr: PrRef,
}

/// What `pr open` sends; `None` fields default from the task (title: the description's first line, body: the
/// rest; base: main).
#[derive(Clone, Debug, Default)]
pub struct OpenPr {
    /// The git remote of the repository the PR goes to (default: the task remote, `origin`).
    pub remote: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub base: Option<String>,
    pub draft: bool,
}

/// A message, or the state of a thread, that GitHub does not have.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Unsent {
    /// The id of the thread in the review.
    pub thread: String,
    /// The id of the message (the thread's own for its first one), or `resolution`.
    pub message: String,
    pub reason: String,
}

/// What a sync brought: counts of new items and the PR's state.
#[derive(Serialize, Clone, Debug, Default)]
pub struct PrSynced {
    pub branch: String,
    pub pr: PrRef,
    pub state: PrState,
    pub comments: usize,
    pub reviews: usize,
    pub line_comments: usize,
    pub events: usize,
    pub checks: usize,
    pub commits: usize,
    /// Attachments downloaded now.
    pub files: usize,
    /// Attachments kept only as a URL (too big, or not downloadable).
    pub files_skipped: usize,
    /// GitHub reviews turned into spruce review comments (request changes, approve).
    pub verdicts: usize,
    /// GitHub's review decision: `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED` (`None`: no review required,
    /// or GitHub did not say).
    pub review_decision: Option<String>,
    /// The PR's head commit.
    pub head: String,
    /// Threads on lines that came from GitHub.
    pub threads: usize,
    /// Messages and resolutions sent to GitHub.
    pub sent: usize,
    /// What GitHub does not have, and why.
    pub unsent: Vec<Unsent>,
    /// Changes are requested on the task, as `spruce review` and the merge policy see it.
    pub changes_requested: bool,
}

/// The discussion kept in meta commit `commit` (`None`: none there).
pub(crate) fn discussion_at(repo: &Repo, commit: &str) -> Option<Discussion> {
    repo.git.show_file(commit, FILE).and_then(|t| toml::from_str(&t).ok())
}

/// `spruce push` of a task whose PR branch lives on another remote (a fork): push only the code there too.
/// `None` when the PR's branch is on the task's own remote; else `{remote, pushed, error}`.
pub(crate) fn push_to_pr_remote(
    repo: &Repo,
    pr: &PrRef,
    branch: &str,
    head: &str,
    force: bool,
) -> Result<Option<serde_json::Value>> {
    let Some(remote) = pr.remote.as_deref().filter(|r| *r != repo.remote) else { return Ok(None) };
    let dst = pr.head_branch.as_deref().unwrap_or(branch);
    crate::safe::only_refusal(check_pr_push(repo, pr, branch, head))?;
    let spec = format!("{}{head}:refs/heads/{dst}", if force { "+" } else { "" });
    let args = ["push", "--quiet", "--no-follow-tags", "--recurse-submodules=no", remote, &spec];
    let r = repo.git.vetted().run(&args);
    let error = r.as_ref().err().map(|e| e.message.clone());
    Ok(Some(serde_json::json!({ "remote": remote, "pushed": r.is_ok(), "error": error })))
}

/// Safe mode: [`push_to_pr_remote`] may publish `head` there. Nothing when the PR is on the task's own remote.
pub(crate) fn check_pr_push(repo: &Repo, pr: &PrRef, branch: &str, head: &str) -> Result<()> {
    let Some(remote) = pr.remote.as_deref().filter(|r| *r != repo.remote) else { return Ok(()) };
    let dst = format!("refs/heads/{}", pr.head_branch.as_deref().unwrap_or(branch));
    let up = crate::repo::RefUpdate { src: Some(head.to_string()), dst, expect: None };
    crate::safe::history::publish(repo, Some(remote), &[up], "push to the PR's branch")
}

/// The PR of every task that has one, by task name (no fetch).
pub fn by_task(repo: &Repo) -> std::collections::HashMap<String, PrRef> {
    by_task_in(meta::list(&repo.git).unwrap_or_default().iter().map(|(m, _)| m))
}

/// [`by_task`] among branch records that are read already.
pub(crate) fn by_task_in<'a>(
    metas: impl Iterator<Item = &'a meta::BranchMeta>,
) -> std::collections::HashMap<String, PrRef> {
    metas.filter_map(|m| Some((m.name.clone(), m.pr.clone()?))).collect()
}

/// A task's PR and its discussion (no fetch).
pub fn of_task(repo: &Repo, branch: &str) -> Option<(PrRef, Option<Discussion>)> {
    let (m, commit) = meta::read(&repo.git, branch).ok()??;
    Some((m.pr?, discussion_at(repo, &commit)))
}

/// The line comments of `d` on line `line` of `path` (as the PR's diff numbered it, then or now).
pub fn comments_on(d: &Discussion, path: &str, line: usize) -> Vec<LineComment> {
    let n = Some(line as u64);
    d.line_comments
        .iter()
        .filter(|c| c.path == path && c.side != "LEFT" && (c.line == n || c.original_line == n))
        .cloned()
        .collect()
}

/// `pr sync` inside another operation (the landing's last sync).
pub(crate) fn sync_quietly(repo: &Repo, gh: &Gh, branch: &str) -> Result<PrSynced> {
    sync::sync(repo, gh, branch)
}

/// The commit a task's metadata is at now (no fetch).
fn meta_commit(repo: &Repo, branch: &str) -> Result<String> {
    repo.git.rev(&meta::meta_ref(branch)).ok_or_else(|| meta::not_found(branch))
}

/// `Co-authored-by` values for the authors of the PR's commits: one per distinct email, without `skip_email` (the
/// one who lands it). A hidden or missing email becomes GitHub's `<id>+<login>@users.noreply.github.com`.
pub fn co_authors(d: &Discussion, skip_email: &str) -> Vec<String> {
    let mut seen: Vec<String> = vec![skip_email.trim().to_lowercase()];
    let mut out = vec![];
    for c in &d.commits {
        let email = match (&c.login, c.user_id) {
            _ if c.email.contains('@') => c.email.trim().to_string(),
            (Some(login), Some(id)) => format!("{id}+{login}@users.noreply.github.com"),
            (Some(login), None) => format!("{login}@users.noreply.github.com"),
            (None, _) => continue,
        };
        let key = email.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let name = if c.name.trim().is_empty() { c.login.clone().unwrap_or_default() } else { c.name.clone() };
        out.push(format!("{} <{email}>", name.trim()));
    }
    out
}

/// The trailers a landing of a task with PR `pr` (discussion `d`) carries: `PR: owner/name#n` and
/// `Co-authored-by` per author of its commits but the lander (`lander_email`).
pub fn trailers_of(pr: &PrRef, d: Option<&Discussion>, lander_email: &str) -> Vec<(String, String)> {
    let mut t = vec![("PR".to_string(), pr.key())];
    if let Some(d) = d {
        t.extend(co_authors(d, lander_email).into_iter().map(|a| ("Co-authored-by".to_string(), a)));
    }
    t
}

/// The email part of `Name <email>`.
pub(crate) fn email_of(ident: &str) -> String {
    ident.rsplit_once('<').map(|(_, e)| e.trim_end_matches('>').trim().to_string()).unwrap_or_default()
}

impl Repo {
    /// Make PR `number` of `remote` (default: the task remote) a task: its head becomes branch `name` (default
    /// `pr-<n>`), adopted and published like `branch_adopt`, with `pr` in its metadata; then synced.
    pub fn pr_adopt(&self, gh: &Gh, number: u64, remote: Option<&str>, name: Option<&str>) -> Result<PrTask> {
        let args = vec!["pr_adopt".to_string(), number.to_string()];
        self.op_noted("pr adopt", &args, || ops::adopt(self, gh, number, remote, name))
    }

    /// Push task `branch` (to its remote, or to a fork when the user cannot push there) and open a PR for it.
    pub fn pr_open(&self, gh: &Gh, branch: &str, o: &OpenPr) -> Result<PrRef> {
        let args = vec!["pr_open".to_string(), branch.to_string()];
        self.op_noted("pr open", &args, || ops::open(self, gh, branch, o))
    }

    /// Bring the PR's discussion into the task's metadata (`pr.toml`, attachments, verdicts); only what is new.
    pub fn pr_sync(&self, gh: &Gh, branch: &str) -> Result<PrSynced> {
        let args = vec!["pr_sync".to_string(), branch.to_string()];
        self.op_noted("pr sync", &args, || sync::sync(self, gh, branch))
    }

    /// The PR of a task (no fetch); `None`: it has none.
    pub fn pr_of(&self, branch: &str) -> Result<Option<PrRef>> {
        Ok(self.branch(branch)?.pr)
    }

    /// The discussion kept for a task's PR (no fetch); `None`: never synced.
    pub fn pr_discussion(&self, branch: &str) -> Result<Option<Discussion>> {
        Ok(discussion_at(self, &meta_commit(self, branch)?))
    }

    /// The trailers a landing of `branch` carries for its PR (`PR`, `Co-authored-by`), for a program that lands a
    /// copy of the branch itself; empty when the task has no PR.
    pub fn pr_trailers(&self, branch: &str) -> Result<Vec<(String, String)>> {
        let Some(pr) = self.pr_of(branch)? else { return Ok(vec![]) };
        let d = self.pr_discussion(branch)?;
        Ok(trailers_of(&pr, d.as_ref(), &email_of(&self.identity_string())))
    }

    /// Answer on the PR: a comment, or with `to` a reply to that comment (in its thread for a line comment); then
    /// sync. The new comment's URL.
    pub fn pr_reply(&self, gh: &Gh, branch: &str, to: Option<u64>, body: &str) -> Result<String> {
        let args = vec!["pr_reply".to_string(), branch.to_string()];
        self.op_noted("pr reply", &args, || ops::reply(self, gh, branch, to, body))
    }

    /// Keep the discussion of PR `pr` (a number of the task remote's repository, or a URL) for `commit`, landed
    /// on main before or outside `spruce pr`: in the task that landed it, else in a new merged task for it.
    pub fn pr_attach(&self, gh: &Gh, commit: &str, pr: &str) -> Result<PrTask> {
        let args = vec!["pr_attach".to_string(), commit.to_string(), pr.to_string()];
        self.op_noted("pr attach", &args, || ops::attach(self, gh, commit, pr))
    }
}

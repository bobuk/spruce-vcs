//! `pr.toml`: a PR's discussion as spruce keeps it, and how GitHub's REST answers map onto it.

use super::PrState;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Format of `pr.toml` this build writes.
pub const FORMAT: u32 = 1;

/// The whole discussion of a PR (`pr.toml`). Text went through `redact` before it was stored.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Discussion {
    #[serde(default)]
    pub format: u32,
    pub host: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    pub author: String,
    /// GitHub's id of the author: with the login it makes the address that credits them when their email is hidden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_id: Option<u64>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: PrState,
    /// Branch it merges into.
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub head_branch: String,
    #[serde(default)]
    pub head_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_repo: Option<String>,
    /// GitHub's review decision as last synced: `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_decision: Option<String>,
    #[serde(default)]
    pub created: String,
    /// When spruce last synced it.
    #[serde(default)]
    pub synced: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, rename = "comment", skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<PrComment>,
    #[serde(default, rename = "review", skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<PrReview>,
    #[serde(default, rename = "line_comment", skip_serializing_if = "Vec::is_empty")]
    pub line_comments: Vec<LineComment>,
    /// Which thread of `review.toml` is which on GitHub.
    #[serde(default, rename = "thread", skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<PrThread>,
    #[serde(default, rename = "event", skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<PrEvent>,
    #[serde(default, rename = "check", skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<PrCheck>,
    #[serde(default, rename = "commit", skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<PrCommit>,
    #[serde(default, rename = "file", skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Attachment>,
}

/// A comment on the PR's conversation.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrComment {
    pub id: u64,
    pub author: String,
    /// GitHub's type of the author: `User`, `Bot`, `Organization`, ...
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author_type: String,
    pub time: String,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub url: String,
}

/// A review: `state` is `approved`, `changes_requested`, `commented` or `dismissed`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrReview {
    pub id: u64,
    pub author: String,
    /// GitHub's type of the author: `User`, `Bot`, `Organization`, ...
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author_type: String,
    pub time: String,
    pub state: String,
    #[serde(default)]
    pub body: String,
    /// The PR head it reviewed.
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub url: String,
}

/// A comment on a line of the diff; `reply_to`: the comment it answers in its thread.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct LineComment {
    pub id: u64,
    pub author: String,
    /// GitHub's type of the author: `User`, `Bot`, `Organization`, ...
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author_type: String,
    pub time: String,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub body: String,
    pub path: String,
    /// The line in the PR's current diff (`None`: outdated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    /// The line where it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_line: Option<u64>,
    /// The first line of a range, in the current diff and where it was made (`None`: one line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_start_line: Option<u64>,
    /// `RIGHT` (the new file) or `LEFT` (the old one).
    #[serde(default)]
    pub side: String,
    /// The side of the first line of a range.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub start_side: String,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub original_commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u64>,
    /// The review it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<u64>,
    #[serde(default)]
    pub url: String,
}

impl LineComment {
    /// The comment that starts its thread (GitHub replies only to that one).
    pub fn thread(&self, all: &[LineComment]) -> u64 {
        let mut id = self.id;
        let mut to = self.reply_to;
        while let Some(t) = to {
            id = t;
            to = all.iter().find(|c| c.id == t).and_then(|c| c.reply_to);
        }
        id
    }
}

/// A thread of `review.toml` on GitHub.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrThread {
    /// Its id in `review.toml`.
    pub id: String,
    /// GitHub's id of its first comment; `None`: it is not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<u64>,
    /// GitHub's id of the thread (GraphQL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Resolved on GitHub, as of the last sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<bool>,
    /// Why it is not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsent: Option<String>,
    /// GitHub refused it for this head of the PR: it is not asked again before the head changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsent_head: Option<String>,
    /// Why GitHub does not have its resolution as it is in `review.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_unsent: Option<String>,
    /// Its replies.
    #[serde(default, rename = "message", skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<PrMessage>,
}

/// A reply of a [`PrThread`]; the fields as there.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrMessage {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsent_head: Option<String>,
}

/// Something that happened to the PR: `kind` is GitHub's event (`labeled`, `assigned`, `review_requested`,
/// `closed`, `merged`, ...), `detail` what it was about (the label, the person, ...).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrEvent {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub actor: String,
    pub time: String,
    #[serde(default)]
    pub detail: String,
}

/// A CI result on a head of the PR: a check run or a commit status (latest state kept).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrCheck {
    /// `run:<id>` or `status:<id>`.
    pub id: String,
    pub name: String,
    /// `queued`, `in_progress`, `completed` (check runs); `pending`, `success`, `failure`, `error` (statuses).
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: String,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub time: String,
}

/// A commit of the PR, with its author as git and GitHub know them.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PrCommit {
    pub sha: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<u64>,
    #[serde(default)]
    pub title: String,
}

/// An image or file linked from the PR's text. `path`: its blob in the meta commit when `fetched`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Attachment {
    pub url: String,
    /// Where it was linked from: `body`, `comment:<id>`, `review:<id>`, `line_comment:<id>`.
    #[serde(default)]
    pub from: String,
    pub fetched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Why it was not fetched: `too_big`, `over_task_cap`, or what the download said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

pub(crate) fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

fn login(v: &Value) -> String {
    v["login"].as_str().map(|l| l.to_string()).unwrap_or_else(|| "ghost".into())
}

pub(crate) fn state_of(pr: &Value) -> PrState {
    if pr["merged"].as_bool() == Some(true) || pr["merged_at"].is_string() {
        PrState::Merged
    } else if pr["state"] == "closed" {
        PrState::Closed
    } else if pr["draft"].as_bool() == Some(true) {
        PrState::Draft
    } else {
        PrState::Open
    }
}

pub(crate) fn comment_of(v: &Value) -> Option<PrComment> {
    Some(PrComment {
        id: v["id"].as_u64()?,
        author: login(&v["user"]),
        author_type: s(&v["user"], "type"),
        time: s(v, "created_at"),
        updated: s(v, "updated_at"),
        body: s(v, "body"),
        url: s(v, "html_url"),
    })
}

pub(crate) fn review_of(v: &Value) -> Option<PrReview> {
    let state = v["state"].as_str()?.to_lowercase();
    if state == "pending" {
        return None; // not submitted: only its author sees it
    }
    Some(PrReview {
        id: v["id"].as_u64()?,
        author: login(&v["user"]),
        author_type: s(&v["user"], "type"),
        time: s(v, "submitted_at"),
        state,
        body: s(v, "body"),
        commit: s(v, "commit_id"),
        url: s(v, "html_url"),
    })
}

pub(crate) fn line_comment_of(v: &Value) -> Option<LineComment> {
    Some(LineComment {
        id: v["id"].as_u64()?,
        author: login(&v["user"]),
        author_type: s(&v["user"], "type"),
        time: s(v, "created_at"),
        updated: s(v, "updated_at"),
        body: s(v, "body"),
        path: s(v, "path"),
        line: v["line"].as_u64(),
        original_line: v["original_line"].as_u64(),
        start_line: v["start_line"].as_u64(),
        original_start_line: v["original_start_line"].as_u64(),
        side: s(v, "side"),
        start_side: s(v, "start_side"),
        commit: s(v, "commit_id"),
        original_commit: s(v, "original_commit_id"),
        reply_to: v["in_reply_to_id"].as_u64(),
        review: v["pull_request_review_id"].as_u64(),
        url: s(v, "html_url"),
    })
}

/// A timeline event worth keeping (labels, assignments, review requests, state changes); `None` for the others
/// (comments, reviews and commits are kept on their own).
pub(crate) fn event_of(v: &Value) -> Option<PrEvent> {
    let kind = v["event"].as_str()?;
    let detail = match kind {
        "labeled" | "unlabeled" => s(&v["label"], "name"),
        "assigned" | "unassigned" => login(&v["assignee"]),
        "review_requested" | "review_request_removed" => match v["requested_team"]["name"].as_str() {
            Some(t) => format!("team {t}"),
            None => login(&v["requested_reviewer"]),
        },
        "renamed" => format!("{} → {}", s(&v["rename"], "from"), s(&v["rename"], "to")),
        "milestoned" | "demilestoned" => s(&v["milestone"], "title"),
        "review_dismissed" => s(&v["dismissed_review"], "state"),
        "closed"
        | "reopened"
        | "merged"
        | "ready_for_review"
        | "convert_to_draft"
        | "head_ref_force_pushed"
        | "head_ref_deleted"
        | "head_ref_restored"
        | "locked"
        | "unlocked" => s(v, "commit_id"),
        _ => return None,
    };
    let id = match (&v["id"], v["node_id"].as_str()) {
        (Value::Number(n), _) => n.to_string(),
        (_, Some(n)) => n.to_string(),
        _ => return None,
    };
    Some(PrEvent { id, kind: kind.to_string(), actor: login(&v["actor"]), time: s(v, "created_at"), detail })
}

pub(crate) fn check_run_of(v: &Value, commit: &str) -> Option<PrCheck> {
    Some(PrCheck {
        id: format!("run:{}", v["id"].as_u64()?),
        name: s(v, "name"),
        status: s(v, "status"),
        conclusion: s(v, "conclusion"),
        commit: commit.to_string(),
        url: s(v, "html_url"),
        time: v["completed_at"].as_str().or(v["started_at"].as_str()).unwrap_or_default().to_string(),
    })
}

pub(crate) fn status_of(v: &Value, commit: &str) -> Option<PrCheck> {
    Some(PrCheck {
        id: format!("status:{}", v["id"].as_u64()?),
        name: s(v, "context"),
        status: s(v, "state"),
        conclusion: s(v, "description"),
        commit: commit.to_string(),
        url: s(v, "target_url"),
        time: s(v, "updated_at"),
    })
}

pub(crate) fn commit_of(v: &Value) -> Option<PrCommit> {
    let a = &v["commit"]["author"];
    Some(PrCommit {
        sha: v["sha"].as_str()?.to_string(),
        name: s(a, "name"),
        email: s(a, "email"),
        login: v["author"]["login"].as_str().map(String::from),
        user_id: v["author"]["id"].as_u64(),
        title: v["commit"]["message"].as_str().unwrap_or_default().lines().next().unwrap_or_default().to_string(),
    })
}

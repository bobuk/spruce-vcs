//! The merge policy: what a task branch must have before spruce lands it on main, wherever the landing was asked for
//! (the CLI, `Repo::branch_merge`, a stack, the viewer, Python). At exactly the commit that would land:
//!
//! - it is marked ready (`not_ready`);
//! - the last verdict is not a change request (`changes_requested`);
//! - `[merge] required_approvals` different reviewers approve it (`missing_approvals`).
//!
//! Every attempt of a landing asks again, on the metadata it is about to replace. `--override <reason>` lands past these
//! three and nothing else; the reason and what it bypassed stay in the record of the landing ([`PolicyOverride`]).
//! `Repo::branch_merged` only records a landing made elsewhere: who moves main without spruce asks
//! [`Repo::merge_blockers`](crate::Repo::merge_blockers) first.

use crate::error::{Error, ErrorKind, Result, USAGE};
use crate::meta::{BranchMeta, Status};
use crate::repo::Repo;
use crate::review::{self, Review};
use crate::util::short;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The slug of the error (the JSON `error.kind`).
pub const SLUG: &str = "merge_policy";

/// A condition of the merge policy that is not met. The names are stable: they are in JSON output and in records.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BlockerKind {
    NotReady,
    ChangesRequested,
    MissingApprovals,
}

impl BlockerKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            BlockerKind::NotReady => "not_ready",
            BlockerKind::ChangesRequested => "changes_requested",
            BlockerKind::MissingApprovals => "missing_approvals",
        }
    }
}

/// Why a branch may not land now.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Blocker {
    pub kind: BlockerKind,
    pub branch: String,
    /// The commit that would land.
    pub head: String,
    /// The commit the branch was marked ready at.
    pub ready_head: Option<String>,
    /// Reviewers whose last verdict at `head` is an approval.
    pub approvals: u64,
    pub required_approvals: u64,
    /// For people.
    pub message: String,
    /// What removes this blocker.
    pub next: Vec<String>,
}

/// In the record of a landing: the policy did not allow it, and someone landed it anyway.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct PolicyOverride {
    pub reason: String,
    /// The conditions that were not met: [`BlockerKind::as_str`] of each (names, so that a later version may add some).
    #[serde(default)]
    pub bypassed: Vec<String>,
}

impl PolicyOverride {
    /// `not_ready, missing_approvals: hotfix`.
    pub fn human(&self) -> String {
        format!("{}: {}", self.bypassed.join(", "), self.reason)
    }
}

/// What keeps the branch `m` from landing at `head`: every condition that is not met.
pub fn blockers(m: &BranchMeta, review: &Review, head: &str, required: u64) -> Vec<Blocker> {
    let (b, at) = (&m.name, short(head));
    let approvals = review.approvals(head);
    let blocker = |kind, message: String, next: &[String]| Blocker {
        kind,
        branch: b.clone(),
        head: head.to_string(),
        ready_head: m.ready_head.clone(),
        approvals,
        required_approvals: required,
        message,
        next: next.to_vec(),
    };
    let mut found = vec![];
    if m.ready_head.as_deref() != Some(head) {
        let message = match &m.ready_head {
            None => format!("{b} is not marked ready at {at}"),
            Some(old) => format!("{b} was marked ready at {}, not at {at}", short(old)),
        };
        found.push(blocker(BlockerKind::NotReady, message, &[format!("spruce ready   # on {b}")]));
    }
    if let Some(c) = review.standing_request(head) {
        found.push(blocker(
            BlockerKind::ChangesRequested,
            format!("{} requested changes on {b} at {at}", c.author),
            &[format!("spruce review {b}"), format!("spruce finish   # on {b}, after the fixes")],
        ));
    }
    if approvals < required {
        found.push(blocker(
            BlockerKind::MissingApprovals,
            format!("{b} has {approvals} of {required} required approval(s) at {at}"),
            &[format!("spruce review {b} --approve   # by a reviewer")],
        ));
    }
    found
}

/// [`blockers`] with the reviews of the metadata commit `m` was read from, and the threshold of now.
pub(crate) fn blockers_at(repo: &Repo, m: &BranchMeta, commit: &str, head: &str, main: Option<&str>) -> Vec<Blocker> {
    blockers(m, &review::read_at(&repo.git, commit), head, required_approvals(repo, main))
}

/// Approvals a landing needs: `[merge] required_approvals` of the config this repository was opened with (the personal
/// one can only raise it), and not less than what main's own `.spruce/config.toml` says: a branch that lowers it does
/// not land by its own rule. A config on main that cannot be read does not count, else its fix could never land.
pub(crate) fn required_approvals(repo: &Repo, main: Option<&str>) -> u64 {
    let on_main = main
        .and_then(|c| repo.git.show_file(c, crate::config::PATH))
        .and_then(|t| toml::from_str::<toml::Value>(&t).ok())
        .and_then(|v| crate::config::required_approvals(&v, crate::config::PATH).ok().flatten());
    repo.config.merge.required_approvals.max(on_main.unwrap_or(0))
}

/// For what is shown of an open branch: what keeps its published head from landing.
pub fn of_branch(repo: &Repo, m: &BranchMeta, commit: &str) -> Vec<Blocker> {
    if m.status != Status::Open {
        return vec![];
    }
    blockers_at(repo, m, commit, &review::head_of(repo, m), repo.main_head().as_deref())
}

/// What to run after a command left the branch `name` ready or approved: `spruce merge`, or what it still needs.
pub(crate) fn next_steps(repo: &Repo, name: &str) -> Vec<String> {
    let found = crate::meta::read(&repo.git, name).ok().flatten();
    let found = found.map(|(m, commit)| of_branch(repo, &m, &commit)).unwrap_or_default();
    match found.is_empty() {
        true => vec![format!("spruce merge {name}   # usually done by a human")],
        false => hints(&found),
    }
}

/// The hints of every blocker, each once.
pub(crate) fn hints(found: &[Blocker]) -> Vec<String> {
    let mut next: Vec<String> = vec![];
    for n in found.iter().flat_map(|b| &b.next) {
        if !next.contains(n) {
            next.push(n.clone());
        }
    }
    next
}

/// The refusal of a landing (exit 9).
pub(crate) fn refusal(found: Vec<Blocker>) -> Error {
    let message = found.iter().map(|b| b.message.as_str()).collect::<Vec<_>>().join("; ");
    let (data, next) = (json!({ "blockers": found }), hints(&found));
    let mut e = Error::of(ErrorKind::MergePolicy { blockers: found }, SLUG, message).data(data);
    e.next = next;
    e
}

/// The landing may go on: nothing is in its way, or `reason` is given for what is (`Some`: to be recorded).
pub(crate) fn settle(found: Vec<Blocker>, reason: Option<&str>) -> Result<Option<PolicyOverride>> {
    match reason {
        _ if found.is_empty() => Ok(None),
        None => Err(refusal(found)),
        Some(r) => Ok(Some(PolicyOverride {
            reason: r.trim().to_string(),
            bypassed: found.iter().map(|b| b.kind.as_str().to_string()).collect(),
        })),
    }
}

/// A reason someone can read later: words, on one line; and safe mode lets it into the record.
pub(crate) fn check_reason(repo: &Repo, reason: Option<&str>) -> Result<()> {
    let Some(r) = reason else { return Ok(()) };
    let bad = |what: &str| Err(Error::new(USAGE, "bad_override", format!("the reason of an override {what}")));
    if r.trim().is_empty() {
        return bad("is empty");
    }
    if r.contains(['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}']) {
        return bad("must be one line");
    }
    repo.safe_values("merge", &[r.trim()], || Ok(vec!["branch.toml#policy_override.reason".into()]))
}

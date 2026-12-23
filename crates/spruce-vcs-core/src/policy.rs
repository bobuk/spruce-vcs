//! The merge policy: what a task branch must have before spruce lands it on main, wherever the landing was asked for
//! (the CLI, `Repo::branch_merge`, a stack, the viewer, Python). At exactly the commit that would land:
//!
//! - it is marked ready (`not_ready`);
//! - the last verdict is not a change request (`changes_requested`);
//! - `[merge] required_approvals` different reviewers approve it (`missing_approvals`).
//!
//! And of what the landing changes on main: the owners `.spruce/owners` names approve it (`missing_owner_approvals`, see
//! [`crate::owners`]), by rules that can be used (`invalid_owner_rules`).
//!
//! Every attempt of a landing asks again, on the metadata it is about to replace. `--override <reason>` lands past the
//! first three and nothing else; the reason and what it bypassed stay in the record of the landing ([`PolicyOverride`]).
//! A landing by an agent ([`crate::agent_landing`]) has to be allowed by main besides (`agent_landing_off`,
//! `agent_not_registered`, `no_sponsor`), and nothing is let past.
//! `Repo::branch_merged` only records a landing made elsewhere: who moves main without spruce asks
//! [`Repo::merge_blockers`](crate::Repo::merge_blockers) first.

use crate::error::{Error, ErrorKind, Result, USAGE};
use crate::meta::{BranchMeta, Status};
use crate::owners::{PathOwners, Trouble};
use crate::repo::Repo;
use crate::review::{self, Own, Review};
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
    /// Owners of files the landing changes have not approved them. No override lets it past.
    MissingOwnerApprovals,
    /// The rules in `.spruce/owners` cannot be used. No override lets it past.
    InvalidOwnerRules,
    /// Main does not let agents land (`merge.agent`). This and the two below are only about landings by an agent.
    AgentLandingOff,
    /// Nobody with the agent's address is registered as an agent.
    AgentNotRegistered,
    /// No person listed answers for the agent.
    NoSponsor,
}

impl BlockerKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            BlockerKind::NotReady => "not_ready",
            BlockerKind::ChangesRequested => "changes_requested",
            BlockerKind::MissingApprovals => "missing_approvals",
            BlockerKind::MissingOwnerApprovals => "missing_owner_approvals",
            BlockerKind::InvalidOwnerRules => "invalid_owner_rules",
            BlockerKind::AgentLandingOff => "agent_landing_off",
            BlockerKind::AgentNotRegistered => "agent_not_registered",
            BlockerKind::NoSponsor => "no_sponsor",
        }
    }

    /// `--override` lets it past.
    pub fn can_override(&self) -> bool {
        matches!(self, BlockerKind::NotReady | BlockerKind::ChangesRequested | BlockerKind::MissingApprovals)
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
    /// The protected files and their approvals; only of the two kinds about path owners.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_owners: Option<PathOwners>,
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
        path_owners: None,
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

/// What the path owners have against landing `m` at `head`; `commit`: its metadata commit, when it has one.
pub(crate) fn owner_blockers(
    repo: &Repo,
    m: &BranchMeta,
    commit: Option<&str>,
    head: &str,
    owners: Option<&PathOwners>,
) -> Vec<Blocker> {
    let Some(o) = owners.filter(|o| !o.satisfied) else { return vec![] };
    let b = &m.name;
    let approvals = commit.map(|c| review::read_at(&repo.git, c).approvals(head)).unwrap_or_default();
    let required = required_approvals(repo, repo.main_head().as_deref());
    let blocker = |kind, message, next: String| Blocker {
        kind,
        branch: b.clone(),
        head: head.to_string(),
        ready_head: m.ready_head.clone(),
        approvals,
        required_approvals: required,
        message,
        next: vec![next],
        path_owners: Some(o.clone()),
    };
    let mut found = vec![];
    if let (Some(t), Some(e)) = (o.trouble, &o.error) {
        found.push(match t {
            Trouble::Main => blocker(
                BlockerKind::InvalidOwnerRules,
                format!("nothing can land on {}: its path owner rules cannot be used: {e}", repo.main),
                format!("git show {}:{}", repo.main_ref(), crate::owners::PATH),
            ),
            Trouble::Branch => {
                blocker(BlockerKind::InvalidOwnerRules, e.clone(), format!("spruce finish   # on {b}, after the fix"))
            }
            Trouble::Unknown => blocker(
                BlockerKind::MissingOwnerApprovals,
                format!("whether path owners must approve {b} cannot be told: {e}"),
                format!("spruce pull   # on {b}"),
            ),
        });
    }
    let missing = o.missing();
    if !missing.is_empty() {
        const NAMED: usize = 5;
        let mut files: Vec<String> =
            missing.iter().take(NAMED).map(|p| format!("{} ({})", p.path, p.wants())).collect();
        if missing.len() > NAMED {
            files.push(format!("{} more", missing.len() - NAMED));
        }
        found.push(blocker(
            BlockerKind::MissingOwnerApprovals,
            format!("{b} lacks approvals of path owners for {}", files.join(", ")),
            format!("{}   # by an owner", o.approve_with),
        ));
    }
    found
}

/// [`blockers`] with the reviews of the metadata commit `m` was read from, and the threshold of now.
pub(crate) fn blockers_at(repo: &Repo, m: &BranchMeta, commit: &str, head: &str, main: Option<&str>) -> Vec<Blocker> {
    blockers(m, &review::read_at(&repo.git, commit), head, required_approvals(repo, main))
}

/// [`blockers_at`], but for the approvals of `own`: they do not count, and end no change request.
pub(crate) fn blockers_without(
    repo: &Repo,
    m: &BranchMeta,
    commit: &str,
    head: &str,
    main: Option<&str>,
    own: &Own,
) -> Result<Vec<Blocker>> {
    if own.is_nobody() {
        return Ok(blockers_at(repo, m, commit, head, main));
    }
    let all = review::read_at(&repo.git, commit);
    let left = review::without(&repo.git, commit, &all, own)?;
    let mut found = blockers(m, &left, head, required_approvals(repo, main));
    if left.approvals(head) < all.approvals(head) {
        for b in found.iter_mut().filter(|b| b.kind == BlockerKind::MissingApprovals) {
            b.message.push_str(
                "; for a landing by an agent, approvals given as the agent, the task's author or this clone's own \
                 identity do not count",
            );
        }
    }
    Ok(found)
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

/// Where an open branch stands: what [`standing`] found.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Standing {
    /// What keeps its published head from landing.
    pub blockers: Vec<Blocker>,
    /// What path owners say to it, also when nothing is missing; `None`: main has no `.spruce/owners`.
    pub path_owners: Option<PathOwners>,
}

/// For what is shown of an open branch; nothing for another one.
pub fn standing(repo: &Repo, m: &BranchMeta, commit: &str) -> Standing {
    standing_without(repo, m, commit, &Own::default())
}

/// [`standing`], but for the approvals of `own`.
pub(crate) fn standing_without(repo: &Repo, m: &BranchMeta, commit: &str, own: &Own) -> Standing {
    if m.status != Status::Open {
        return Standing::default();
    }
    let head = review::head_of(repo, m);
    let main = repo.main_head();
    let mut blockers = blockers_without(repo, m, commit, &head, main.as_deref(), own)
        .unwrap_or_else(|_| blockers(m, &Review::default(), &head, required_approvals(repo, main.as_deref())));
    let path_owners = crate::ops::merge::owners_ahead(repo, m, commit, &head, own)
        .unwrap_or_else(|e| Some(PathOwners::unknown(&m.name, e.0.message)));
    blockers.extend(owner_blockers(repo, m, Some(commit), &head, path_owners.as_ref()));
    Standing { blockers, path_owners }
}

/// The blockers of [`standing`].
pub fn of_branch(repo: &Repo, m: &BranchMeta, commit: &str) -> Vec<Blocker> {
    standing(repo, m, commit).blockers
}

/// What to run after a command left the branch `name` ready or approved: `spruce merge`, or what it still needs.
pub(crate) fn next_steps(repo: &Repo, name: &str) -> Vec<String> {
    let Some((m, commit)) = crate::meta::read(&repo.git, name).ok().flatten() else {
        return vec![by_a_human(name)];
    };
    let found = of_branch(repo, &m, &commit);
    let task = crate::agent_landing::Task { meta: &m, record: &commit, blockers: &found, other: vec![] };
    let mode = crate::agent_landing::mode(repo, Some(task));
    landing_steps(&mode, name, &review::head_of(repo, &m), &found)
}

fn by_a_human(name: &str) -> String {
    format!("spruce merge {name}   # usually done by a human")
}

/// Who lands `name`, which is ready at `head`, with what command; or what it still needs.
pub(crate) fn landing_steps(
    mode: &crate::agent_landing::LandingMode,
    name: &str,
    head: &str,
    found: &[Blocker],
) -> Vec<String> {
    if !found.is_empty() {
        return hints(found);
    }
    match mode.eligible {
        true => vec![mode.command(name, head)],
        false => vec![by_a_human(name)],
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

/// The landing may go on: nothing is in its way, or `reason` is given for what is (`Some`: to be recorded). What no
/// reason lets past is the refusal then.
pub(crate) fn settle(found: Vec<Blocker>, reason: Option<&str>) -> Result<Option<PolicyOverride>> {
    let firm: Vec<Blocker> = found.iter().filter(|b| !b.kind.can_override()).cloned().collect();
    match reason {
        _ if found.is_empty() => Ok(None),
        Some(_) if !firm.is_empty() => Err(refusal(firm)),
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

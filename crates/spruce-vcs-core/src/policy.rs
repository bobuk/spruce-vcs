//! The merge policy: what a task branch must have before spruce lands it on main, wherever the landing was asked for
//! (the CLI, `Repo::branch_merge`, a stack, the viewer, Python). At exactly the commit that would land:
//!
//! - it is marked ready (`not_ready`);
//! - the last verdict is not a change request, and no thread on its lines waits for a requested fix
//!   (`changes_requested`, see [`Review::requests`]);
//! - `[merge] required_approvals` different reviewers approve it (`missing_approvals`);
//! - the last recorded result of each of `[merge] required_checks` is a success (`missing_checks`, `failed_checks`, see
//!   [`crate::checks`]). Nothing is run for it, and what a pull request says of its checks is no such result.
//!
//! And of what the landing changes on main: the owners `.spruce/owners` names approve it (`missing_owner_approvals`, see
//! [`crate::owners`]), by rules that can be used (`invalid_owner_rules`).
//!
//! Every attempt of a landing asks again, on the metadata it is about to replace. `--override <reason>` lands past the
//! first four and nothing else; the reason and what it bypassed stay in the record of the landing ([`PolicyOverride`]).
//! A landing by an agent ([`crate::agent_landing`]) has to be allowed by main besides (`agent_landing_off`,
//! `agent_not_registered`, `no_sponsor`), and nothing is let past.
//! `Repo::branch_merged` only records a landing made elsewhere: who moves main without spruce asks
//! [`Repo::merge_blockers`](crate::Repo::merge_blockers) first.

use crate::checks;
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
    /// Required checks have no result at the commit.
    MissingChecks,
    /// The last result of required checks at the commit is a failure.
    FailedChecks,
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
            BlockerKind::MissingChecks => "missing_checks",
            BlockerKind::FailedChecks => "failed_checks",
        }
    }

    /// `--override` lets it past.
    pub fn can_override(&self) -> bool {
        !matches!(self, BlockerKind::MissingOwnerApprovals | BlockerKind::InvalidOwnerRules)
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
    /// The threads whose requested fix is not resolved; only of `changes_requested`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<String>,
    /// The names of the checks; only of `missing_checks` and `failed_checks`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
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

/// What keeps the branch `m` from landing at `head`, by its record and its review: every condition that is not met.
/// Checks and path owners are not among them ([`of_branch`] has all).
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
        threads: vec![],
        checks: vec![],
    };
    let mut found = vec![];
    if m.ready_head.as_deref() != Some(head) {
        let message = match &m.ready_head {
            None => format!("{b} is not marked ready at {at}"),
            Some(old) => format!("{b} was marked ready at {}, not at {at}", short(old)),
        };
        found.push(blocker(BlockerKind::NotReady, message, &[format!("spruce ready   # on {b}")]));
    }
    let asked = review.requests(head);
    if !asked.is_empty() {
        let (mut messages, mut next) = (vec![], vec![format!("spruce review {b}")]);
        if let Some(c) = asked.general {
            messages.push(format!("{} requested changes on {b} at {at}", c.author));
            next.push(format!("spruce finish   # on {b}, after the fixes"));
        }
        for t in &asked.fixes {
            messages.push(format!("{} requested a fix of {b} at {} ({})", t.author, t.place(), t.id));
        }
        if let [first, ..] = asked.fixes[..] {
            next.push(resolve_hint(b, &first.id));
        }
        let threads = asked.fixes.iter().map(|t| t.id.clone()).collect();
        found.push(Blocker { threads, ..blocker(BlockerKind::ChangesRequested, messages.join("; "), &next) });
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

fn resolve_hint(name: &str, thread: &str) -> String {
    format!("spruce review {name} --resolve {thread}   # when it is fixed")
}

/// How many approve `head` by the metadata commit `commit`, not counting `own`.
fn approvals_at(repo: &Repo, commit: Option<&str>, head: &str, own: &Own) -> u64 {
    let Some(c) = commit else { return 0 };
    let all = review::read_at(&repo.git, c);
    match own.is_nobody() {
        true => all.approvals(head),
        false => review::without(&repo.git, c, &all, own, head).map(|r| r.approvals(head)).unwrap_or_default(),
    }
}

/// What the path owners have against landing `m` at `head`; `commit`: its metadata commit, when it has one. `owners`
/// were asked without `own`.
pub(crate) fn owner_blockers(
    repo: &Repo,
    m: &BranchMeta,
    commit: Option<&str>,
    head: &str,
    owners: Option<&PathOwners>,
    own: &Own,
) -> Vec<Blocker> {
    let Some(o) = owners.filter(|o| !o.satisfied) else { return vec![] };
    let b = &m.name;
    let approvals = approvals_at(repo, commit, head, own);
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
        threads: vec![],
        checks: vec![],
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

/// What the required checks have against landing `m` at `head`; `commit`: its metadata commit, when it has one. A record
/// of checks that cannot be read has no results. (`own` are not counted among those who approve. Results count whoever
/// recorded them: running the checks is an agent's part of its landing.)
pub(crate) fn check_blockers(
    repo: &Repo,
    m: &BranchMeta,
    commit: Option<&str>,
    head: &str,
    main: Option<&str>,
    own: &Own,
) -> Vec<Blocker> {
    let required = required_checks(repo, main);
    if required.is_empty() {
        return vec![];
    }
    let (b, at) = (&m.name, short(head));
    let (all, trouble) = match commit.map(|c| checks::read_at(&repo.git, c)).transpose() {
        Ok(all) => (all.unwrap_or_default(), None),
        Err(e) => (vec![], Some(e.message.clone())),
    };
    let lack = checks::lack(&all, b, head, &required);
    let blocker = |kind, message: String, names: Vec<String>| Blocker {
        kind,
        branch: b.clone(),
        head: head.to_string(),
        ready_head: m.ready_head.clone(),
        approvals: approvals_at(repo, commit, head, own),
        required_approvals: required_approvals(repo, main),
        message,
        next: names.iter().map(|n| checks::remedy(n, b)).collect(),
        path_owners: None,
        threads: vec![],
        checks: names,
    };
    let mut found = vec![];
    if !lack.missing.is_empty() {
        let named = |n: &String| match lack.stale.iter().find(|c| &c.name == n) {
            Some(c) => format!("{n} (the last result, {}, is of {})", c.outcome.as_str(), short(&c.commit)),
            None => n.clone(),
        };
        let names = lack.missing.iter().map(named).collect::<Vec<_>>().join(", ");
        let why = trouble.map(|t| format!(": {t}")).unwrap_or_default();
        let message = format!("{b} has no result of the required check(s) {names} at {at}{why}");
        found.push(blocker(BlockerKind::MissingChecks, message, lack.missing.clone()));
    }
    if !lack.failed.is_empty() {
        let names: Vec<String> = lack.failed.iter().map(|c| c.name.clone()).collect();
        let message = format!("the required check(s) {} of {b} failed at {at}", names.join(", "));
        found.push(blocker(BlockerKind::FailedChecks, message, names));
    }
    found
}

/// [`blockers`] with the reviews of the metadata commit `m` was read from and the threshold of now, and
/// [`check_blockers`].
pub(crate) fn blockers_at(repo: &Repo, m: &BranchMeta, commit: &str, head: &str, main: Option<&str>) -> Vec<Blocker> {
    let mut found = blockers(m, &review::read_at(&repo.git, commit), head, required_approvals(repo, main));
    found.extend(check_blockers(repo, m, Some(commit), head, main, &Own::default()));
    found
}

/// [`blockers_at`], but `own` have no say ([`review::without`]): their approvals do not count and end no change request,
/// and a fix is not done because they say so.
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
    const OWN: &str = "the agent, the task's author or this clone's own identity";
    let all = review::read_at(&repo.git, commit);
    let left = review::without(&repo.git, commit, &all, own, head)?;
    let mut found = blockers(m, &left, head, required_approvals(repo, main));
    let done = |id: &String| all.thread(id).is_some_and(|t| t.resolved.is_some());
    for b in &mut found {
        if b.kind == BlockerKind::MissingApprovals && left.approvals(head) < all.approvals(head) {
            b.message.push_str(&format!("; for a landing by an agent, approvals given as {OWN} do not count"));
        }
        if let Some(id) = b.threads.iter().find(|id| done(id)) {
            b.message.push_str(&format!(
                "; for a landing by an agent, a fix that was resolved as {OWN}, or by someone unknown, counts once \
                 something was committed since it was requested ({id})"
            ));
            let resolved: Vec<String> =
                b.threads.iter().filter(|id| done(id)).map(|id| resolve_hint(&m.name, id)).collect();
            for n in b.next.iter_mut().filter(|n| resolved.contains(n)) {
                *n = format!("spruce finish   # on {}, after the fix; or a reviewer reopens and resolves {id}", m.name);
            }
        }
    }
    found.extend(check_blockers(repo, m, Some(commit), head, main, own));
    Ok(found)
}

/// Approvals a landing needs: `[merge] required_approvals` of the config this repository was opened with (the personal
/// one can only raise it), and not less than what main's own `.spruce/config.toml` says: a branch that lowers it does
/// not land by its own rule. A config on main that cannot be read does not count, else its fix could never land.
pub(crate) fn required_approvals(repo: &Repo, main: Option<&str>) -> u64 {
    let on_main =
        config_on(repo, main).and_then(|v| crate::config::required_approvals(&v, crate::config::PATH).ok().flatten());
    repo.config.merge.required_approvals.max(on_main.unwrap_or(0))
}

fn config_on(repo: &Repo, main: Option<&str>) -> Option<toml::Value> {
    toml::from_str(&repo.git.show_file(main?, crate::config::PATH)?).ok()
}

/// The checks a landing needs: `[merge] required_checks` of this repository's config and of main's own, for the reasons
/// of [`required_approvals`].
pub(crate) fn required_checks(repo: &Repo, main: Option<&str>) -> Vec<String> {
    let mut names = repo.config.merge.required_checks.clone();
    let on_main = config_on(repo, main).and_then(|v| crate::config::required_checks(&v, crate::config::PATH).ok());
    for n in on_main.unwrap_or_default() {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// Where an open branch stands: what [`standing`] found.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Standing {
    /// What keeps its published head from landing.
    pub blockers: Vec<Blocker>,
    /// What path owners say to it, also when nothing is missing; `None`: main has no `.spruce/owners`,
    /// and no open branch it is stacked on brings it.
    pub path_owners: Option<PathOwners>,
}

/// For what is shown of an open branch; nothing for another one.
pub fn standing(repo: &Repo, m: &BranchMeta, commit: &str) -> Standing {
    if m.status != Status::Open {
        return Standing::default();
    }
    let head = review::head_of(repo, m);
    let blockers = blockers_at(repo, m, commit, &head, repo.main_head().as_deref());
    and_owners(repo, m, commit, &head, &Own::default(), blockers)
}

/// [`standing`] of an open branch for a landing in which `own` have no say ([`blockers_without`]).
pub(crate) fn standing_without(repo: &Repo, m: &BranchMeta, commit: &str, own: &Own) -> Result<Standing> {
    let head = review::head_of(repo, m);
    let blockers = blockers_without(repo, m, commit, &head, repo.main_head().as_deref(), own)?;
    Ok(and_owners(repo, m, commit, &head, own, blockers))
}

fn and_owners(
    repo: &Repo,
    m: &BranchMeta,
    commit: &str,
    head: &str,
    own: &Own,
    mut blockers: Vec<Blocker>,
) -> Standing {
    let path_owners = crate::ops::merge::owners_ahead(repo, m, commit, head, own)
        .unwrap_or_else(|e| Some(PathOwners::unknown(&m.name, e.0.message)));
    blockers.extend(owner_blockers(repo, m, Some(commit), head, path_owners.as_ref(), own));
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

/// For people, below the message of a refusal: every protected file of the branches that path owners keep from landing,
/// also those with all their approvals, with the approvals that count and those that do not. What to run is in the
/// blockers' `next`.
pub fn owner_lines(blockers: &[Blocker]) -> Vec<String> {
    let mut of: Vec<(&str, Vec<String>)> = vec![];
    for b in blockers {
        // (both kinds about path owners carry the same files)
        let files = b.path_owners.as_ref().map(PathOwners::files).unwrap_or_default();
        if !files.is_empty() && !of.iter().any(|(name, _)| *name == b.branch) {
            of.push((&b.branch, files));
        }
    }
    let several = of.len() > 1;
    of.into_iter().flat_map(|(name, files)| several.then(|| format!("{name}:")).into_iter().chain(files)).collect()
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

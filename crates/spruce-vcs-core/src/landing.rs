//! Landings on main: `log` lists them, `verify` checks them against the branch metadata and `.spruce/people.toml`
//! (and checks the marks, see `marks::verify`); `.spruce/verify.toml` accepts reviewed exceptions (`accept`). When
//! main has no such file, its local copy in the common git dir (`<git dir>/spruce/people.toml`, `.../verify.toml`)
//! is the policy.
//!
//! Every landing is judged by the policy main had right before it, not by the one of now: what was allowed then stays
//! allowed, and nobody allows it later. A change of the policy counts from the landing after it on, and only when the one
//! that brought it passed (`trust.rs`). That holds for what main has; a local people file has no past, and says what it says
//! today. Someone with a `signing_key` in the people file has to have signed the landing (`signature.rs`).

use crate::accept;
use crate::agent_landing::Rules;
use crate::error::{Error, GENERAL, INTEGRITY, Result};
use crate::git::Git;
use crate::meta::{self, Status};
use crate::owners::{self, Change};
use crate::people::{self, Role};
use crate::repo::Repo;
use crate::signature::{self, Signature};
use crate::trust::{self, History, Trust};
use crate::util::short;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// The trailer of a landing that changes protected files (`.spruce/owners`): the commit of the branch's metadata whose
/// reviews it went by. What is said after the landing is in later ones.
pub const REVIEW: &str = "Spruce-Review";

/// One first-parent commit of main.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Landing {
    pub commit: String,
    pub title: String,
    pub time: String,
    /// `Spruce-Branch`: the task branch it lands (None: not a spruce landing).
    pub branch: Option<String>,
    /// `Spruce-Head`: the branch head that was landed.
    pub head: Option<String>,
    /// `Spruce-Author`: who started the branch.
    pub author: Option<String>,
    /// Who landed it: `Spruce-Merged-By`, else the committer (`Name <email>`).
    pub merged_by: String,
    /// Where `merged_by` came from: `trailer` or `committer`.
    pub merged_by_source: String,
    /// `Spruce-Journal` sessions.
    pub journals: Vec<String>,
    /// `Spruce-Review`: the metadata commit whose reviews path owners were counted by (None: no protected file changed,
    /// or nobody asked).
    pub review: Option<String>,
}

/// What a landing says of how it was made and for whom (not in [`Landing`], which programs may build themselves).
#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attribution {
    /// `Spruce-Landed-Via`: `agent` for a landing with `spruce merge --agent` (None: in the usual way).
    pub landed_via: Option<String>,
    /// `Spruce-Sponsor`: the person that agent landed for.
    pub sponsor: Option<String>,
}

/// A [`Landing`], or a [`Checked`] one, with its [`Attribution`]; in JSON one object.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attributed<T> {
    #[serde(flatten)]
    pub landing: T,
    #[serde(flatten)]
    pub by: Attribution,
}

/// A landing checked against the policy.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    #[serde(flatten)]
    pub landing: Landing,
    /// Role of the lander in `.spruce/people.toml` (None: not listed, or no file).
    pub role: Option<String>,
    /// For an external agent, and an agent that landed with `spruce merge --agent`: the person it acts for.
    pub on_behalf_of: Option<String>,
    pub violations: Vec<Violation>,
    /// The reason from `.spruce/verify.toml` when some of `violations` are accepted (None: none are).
    pub accepted: Option<String>,
    /// A local landing (local main) not on the remote's main yet, whose record here is missing or still open: a
    /// fetch brought the remote's copy of a record that is not published yet. Not a violation.
    pub record_pending: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// `no_trailers`, `no_meta`, `meta_not_merged`, `meta_other_commit`, `agent_landed`, `unknown_lander`,
    /// `no_sponsor`; about protected files: `owner_approvals_missing`, `owner_evidence_missing`, `owner_rules_invalid`;
    /// about the signature of a lander with a signing key (see [`Signature`]): `signature_missing`, `signature_wrong_key`,
    /// `signature_invalid`, `signature_unavailable`, `signature_revoked`; `policy_malformed`: a policy file that cannot be
    /// used (since repaired: one that main has now is an error).
    pub kind: String,
    pub message: String,
    /// The files, for the three about protected ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Accepted by `.spruce/verify.toml`: reported, not counted.
    pub accepted: bool,
}

/// An entry of `.spruce/verify.toml` that accepts nothing (stale), or a policy file of main that is not in force: reported,
/// not a violation.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// `accept_not_checked` (the commit is not a checked commit of main), `accept_nothing` (the commit has no
    /// violations), `accept_unused_kind` (the commit has no violation of a kind the entry lists); `policy_not_trusted`
    /// (the commit changed the policy and did not pass: main's file is not the one landings are judged by).
    pub kind: String,
    pub commit: String,
    pub message: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Report {
    pub checked: Vec<Checked>,
    /// Commits older than the first spruce landing: history from before spruce, not checked.
    pub before_spruce: usize,
    /// Whether `.spruce/people.toml` exists, on main or locally (without it landers are not checked).
    pub people: bool,
    /// The people file read: `.spruce/people.toml` (main's), or the path of the local one; None: neither.
    pub people_file: Option<String>,
    /// The accepted-exceptions file read: `.spruce/verify.toml` (main's), or the path of the local one.
    pub verify_file: Option<String>,
    /// Every mark (and every `refs/marks/*` without metadata), with its violations.
    pub marks: Vec<crate::marks::Checked>,
    /// Violations of landings and of marks, not counting the accepted ones.
    pub violations: usize,
    /// Violations accepted by `.spruce/verify.toml` (listed, not counted in `violations`).
    pub accepted: usize,
    /// Stale entries of `.spruce/verify.toml`, and policy files that are not in force.
    pub warnings: Vec<Warning>,
}

/// What a landing changed of the policy: `.spruce/people.toml`, `.spruce/verify.toml`, `merge.agent`.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PolicyChange {
    pub files: Vec<String>,
    /// It passed the policy before it, so later landings are judged by the change. `false`: they are not.
    pub trusted: bool,
}

/// What [`verify_signed`] says of a landing, next to its [`Checked`].
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Judged {
    #[serde(flatten)]
    pub by: Attribution,
    pub signature: Signature,
    /// Whose word decided who may land it: the commit of main that brought the people file then in force, `local` (the
    /// local file, as it is today); `None`: there was no people file.
    pub judged_by: Option<String>,
    /// `None`: it changed nothing of the policy.
    pub policy_change: Option<PolicyChange>,
}

/// [`verify_signed`]'s answer.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Verified {
    pub report: Report,
    /// One for each of [`Report::checked`], in the same order.
    pub judged: Vec<Judged>,
    /// The commit right below the first spruce landing: the policy it had is trusted as it was. `None`: nothing is there.
    pub boundary: Option<String>,
}

/// Fields and records end with NUL: git shows none of a message's own, so no commit can pass for more or fewer than one.
const FMT: &str = "%H%x00%s%x00%aI%x00%cn <%ce>%x00%(trailers:key=Spruce-Branch,valueonly,separator=)%x00\
%(trailers:key=Spruce-Head,valueonly,separator=)%x00%(trailers:key=Spruce-Author,valueonly,separator=)%x00\
%(trailers:key=Spruce-Merged-By,valueonly,separator=)%x00%(trailers:key=Spruce-Journal,valueonly,separator=%x2C)%x00\
%(trailers:key=Spruce-Review,valueonly,separator=%x2C)%x00\
%(trailers:key=Spruce-Landed-Via,valueonly,separator=%x2C)%x00\
%(trailers:key=Spruce-Sponsor,valueonly,separator=%x2C)";
const FIELDS: usize = 12;

/// First-parent commits of main, newest first (`limit`: at most that many).
pub fn log(repo: &Repo, limit: Option<usize>) -> Result<Vec<Landing>> {
    Ok(log_attributed(repo, limit)?.into_iter().map(|a| a.landing).collect())
}

/// [`log`], and how each of them was landed.
pub fn log_attributed(repo: &Repo, limit: Option<usize>) -> Result<Vec<Attributed<Landing>>> {
    let Some(main) = repo.main_head() else { return Ok(vec![]) };
    log_from(&repo.git, &main, limit)
}

/// Who landed `commit`, as [`log`] says it.
pub(crate) fn lander_of(git: &Git, commit: &str) -> Result<Option<String>> {
    Ok(log_from(git, commit, Some(1))?.pop().map(|a| a.landing.merged_by))
}

/// `log` from commit `main`.
fn log_from(git: &Git, main: &str, limit: Option<usize>) -> Result<Vec<Attributed<Landing>>> {
    let fmt = format!("--format={FMT}");
    let mut args = vec!["log", "-z", "--first-parent", "--no-show-signature", "--encoding=UTF-8", &fmt];
    let n;
    if let Some(l) = limit {
        n = format!("--max-count={l}");
        args.push(&n);
    }
    args.push(main);
    let out = git.run(&args)?;
    let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    let f: Vec<&str> = out.split_terminator('\0').collect();
    if !f.len().is_multiple_of(FIELDS) {
        return Err(Error::new(GENERAL, "git", format!("git log answered {} fields", f.len())));
    }
    Ok(f.chunks(FIELDS)
        .map(|f| {
            let (merged_by, source) = match opt(f[7]) {
                Some(m) => (m, "trailer"),
                None => (f[3].to_string(), "committer"),
            };
            let by = Attribution { landed_via: opt(f[10]), sponsor: opt(f[11]) };
            let landing = Landing {
                commit: f[0].into(),
                title: f[1].into(),
                time: f[2].into(),
                branch: opt(f[4]),
                head: opt(f[5]),
                author: opt(f[6]),
                merged_by,
                merged_by_source: source.into(),
                journals: f[8].split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
                review: opt(f[9]),
            };
            Attributed { landing, by }
        })
        .collect())
}

pub(crate) fn violation(kind: &str, message: String) -> Violation {
    Violation { kind: kind.into(), message, paths: vec![], accepted: false }
}

/// Which of the landings `checked` (newest first; `before`: the commit below the last one) changed protected files
/// without their owners: each by the rules of the commit it went onto, by what it changed on main, and by the reviews of
/// the metadata commit it names. `metas`: the branches and their metadata commits; `copies`: the landings of which only a
/// public copy of the record is here, which has no reviews.
fn owner_violations(
    repo: &Repo,
    checked: &[Landing],
    before: Option<&Landing>,
    metas: &HashMap<String, (meta::BranchMeta, String)>,
    copies: &HashMap<&str, &meta::BranchMeta>,
) -> Result<HashMap<String, Violation>> {
    let git = &repo.git;
    let mut found = HashMap::new();
    let below = checked.iter().skip(1).chain(before);
    let pairs: Vec<(&Landing, &str)> = checked.iter().zip(below).map(|(l, p)| (l, p.commit.as_str())).collect();
    // the versions of the rules, in one process; most landings share one
    let ids = blob_ids(repo, pairs.iter().flat_map(|(_, p)| [(*p, owners::PATH), (*p, owners::CODEOWNERS)]))?;
    let version = |i: usize| (ids[2 * i].as_deref(), ids[2 * i + 1].as_deref());
    let ruled: Vec<usize> = (0..pairs.len()).filter(|i| version(*i).0.is_some()).collect();
    let mut rules = HashMap::new();
    for &i in &ruled {
        if let std::collections::hash_map::Entry::Vacant(e) = rules.entry(version(i)) {
            e.insert(owners::Source::of(git, pairs[i].1)?.rules(git)?);
        }
    }
    let list: Vec<(&str, &str)> = ruled.iter().map(|&i| (pairs[i].0.commit.as_str(), pairs[i].1)).collect();
    let changes = owners::changes_of(git, &list)?;
    // the metadata commits of a branch
    let mut records: HashMap<&str, HashSet<String>> = HashMap::new();
    for i in ruled {
        let (l, parent) = pairs[i];
        let Some(changes) = changes.get(&l.commit) else { continue };
        let mut report = |kind: &str, paths: Vec<String>, why: String| {
            let v = Violation { paths: paths.clone(), ..violation(kind, format!("{}: {why}", some(&paths))) };
            found.insert(l.commit.clone(), v);
        };
        let rules = match &rules[&version(i)] {
            Ok(r) => r,
            Err(e) => {
                let why = format!("landed while the path owner rules could not be used ({e})");
                report("owner_rules_invalid", changes.iter().map(Change::name).collect(), why);
                continue;
            }
        };
        let protected: Vec<String> = changes.iter().filter(|c| c.is_protected(rules)).map(Change::name).collect();
        if protected.is_empty() {
            continue;
        }
        let evidence = "owner_evidence_missing";
        let Some(review) = l.review.as_deref().filter(|r| owners::is_id(r)) else {
            report(
                evidence,
                protected,
                format!("protected, and the landing names no reviews ({REVIEW}): it went round spruce"),
            );
            continue;
        };
        let Some((name, (m, record))) = l.branch.as_deref().and_then(|b| metas.get_key_value(b)) else {
            let why = match copies.contains_key(l.commit.as_str()) {
                true => "the record here is a public copy, which has no reviews: verify it in the clone that landed it",
                false => "the branch with the reviews has no metadata",
            };
            report(evidence, protected, format!("protected, and {why}"));
            continue;
        };
        if !records.contains_key(name.as_str()) {
            records.insert(name, meta::chain(git, record)?.into_iter().map(|w| w.commit).collect());
        }
        let other = m.merged_as.as_ref() == Some(&l.commit) && m.landed_review.as_ref().is_some_and(|r| r != review);
        if other || !records[name.as_str()].contains(review) {
            let why =
                format!("protected, and the reviews it names ({}) are not in the metadata of {name}", short(review));
            report(evidence, protected, why);
            continue;
        }
        let judged = owners::judge(git, rules, changes, parent, Some(review), &Default::default())?;
        let missing: Vec<String> = judged.into_iter().filter(|p| !p.satisfied).map(|p| p.path).collect();
        if !missing.is_empty() {
            let why =
                format!("landed without the approvals of path owners, by the reviews it names ({})", short(review));
            report("owner_approvals_missing", missing, why);
        }
    }
    Ok(found)
}

/// Whether the agent of the landing `l` was allowed to make it: its role, its sponsor and what is wrong.
fn by_agent(
    repo: &Repo,
    l: &Landing,
    a: &Attribution,
    rules: Option<&Rules>,
) -> (Option<String>, Option<String>, Vec<Violation>) {
    let no = |kind: &str, why: String| violation(kind, format!("{}: {why}", l.merged_by));
    let Some(rules) = rules else {
        return (None, None, vec![no("agent_landed", "no policy before it allowed agents to land".into())]);
    };
    let mut found = vec![];
    if let Err(e) = rules.allowed(&repo.main) {
        found.push(no("agent_landed", format!("the policy before it did not let agents land ({})", e.message)));
    }
    if !rules.knows_people() {
        return (None, None, found); // as for every lander
    }
    let agent = Some(Role::Agent.as_str().to_string());
    match rules.registered(&people::split_ident(&l.merged_by).1) {
        Ok(then) => {
            let address = |s: &str| people::split_ident(s).1.to_lowercase();
            if a.sponsor.as_deref().map(address) != Some(address(&then.sponsor)) {
                let said = a.sponsor.as_deref().unwrap_or("nobody");
                let why = format!("the landing names {said} as its sponsor, the policy before it {}", then.sponsor);
                found.push(no("no_sponsor", why));
            }
            (agent, Some(then.sponsor), found)
        }
        Err(e) if e.kind == crate::BlockerKind::NoSponsor => {
            found.push(no("no_sponsor", e.message));
            (agent, None, found)
        }
        Err(e) => {
            found.push(no("unknown_lander", e.message));
            (None, None, found)
        }
    }
}

/// The first few of `paths`, for a message.
fn some(paths: &[String]) -> String {
    let more = if paths.len() > 5 { format!(" and {} more", paths.len() - 5) } else { String::new() };
    paths.iter().take(5).cloned().collect::<Vec<_>>().join(", ") + &more
}

/// The ids of files of commits (`None`: the commit has no such file), in one process.
fn blob_ids<'a>(repo: &Repo, files: impl Iterator<Item = (&'a str, &'a str)>) -> Result<Vec<Option<String>>> {
    let input: Vec<String> = files.map(|(c, p)| format!("{c}:{p}\n")).collect();
    if input.is_empty() {
        return Ok(vec![]);
    }
    let out = repo.git.run_bytes(&["cat-file", "--batch-check=%(objectname)"], Some(input.concat().as_bytes()))?;
    let ids: Vec<Option<String>> =
        String::from_utf8_lossy(&out).lines().map(|l| Some(l.to_string()).filter(|l| owners::is_id(l))).collect();
    if ids.len() != input.len() {
        return Err(Error::new(GENERAL, "git", format!("git cat-file answered {} of {}", ids.len(), input.len())));
    }
    Ok(ids)
}

/// Mark the violations `.spruce/verify.toml` accepts; report its entries that accept nothing.
fn apply_accepts(accepts: &accept::Accepts, checked: &mut [Checked], before: &[Landing]) -> Vec<Warning> {
    let mut warnings = vec![];
    let warn =
        |kind: &str, commit: &str, message: String| Warning { kind: kind.into(), commit: commit.into(), message };
    for a in &accepts.accept {
        let Some(c) = checked.iter_mut().find(|c| c.landing.commit == a.commit) else {
            let why = if before.iter().any(|l| l.commit == a.commit) {
                "is from before the first spruce landing (not checked)"
            } else {
                "is not a first-parent commit of main"
            };
            warnings.push(warn("accept_not_checked", &a.commit, format!("{} {why}", short(&a.commit))));
            continue;
        };
        if c.violations.is_empty() {
            warnings.push(warn("accept_nothing", &a.commit, format!("{} has no violations", short(&a.commit))));
            continue;
        }
        for k in a.kinds.iter().flatten() {
            if !c.violations.iter().any(|v| &v.kind == k) {
                warnings.push(warn(
                    "accept_unused_kind",
                    &a.commit,
                    format!("{} has no {k} violation", short(&a.commit)),
                ));
            }
        }
        let mut any = false;
        for v in c.violations.iter_mut().filter(|v| a.covers(&v.kind)) {
            v.accepted = true;
            any = true;
        }
        if any {
            c.accepted = Some(a.reason.clone());
        }
    }
    warnings
}

/// Check every landing on main since the first spruce landing.
pub fn verify(repo: &Repo) -> Result<Report> {
    Ok(verify_attributed(repo)?.0)
}

/// [`verify`], and how each of [`Report::checked`] was landed, in the same order.
pub fn verify_attributed(repo: &Repo) -> Result<(Report, Vec<Attribution>)> {
    let v = verify_signed(repo)?;
    Ok((v.report, v.judged.into_iter().map(|j| j.by).collect()))
}

/// [`verify`], and for each landing how it was landed, whose signature it has and which policy it was judged by.
pub fn verify_signed(repo: &Repo) -> Result<Verified> {
    let main = repo.main_head();
    // history as main has it: `git replace` and grafts are of this clone alone
    let git = &repo.git.with_env("GIT_NO_REPLACE_OBJECTS", "1").with_env("GIT_GRAFT_FILE", "/dev/null");
    let all = match &main {
        Some(m) => log_from(git, m, None)?,
        None => vec![],
    };
    let (all, by): (Vec<Landing>, Vec<Attribution>) = all.into_iter().map(|a| (a.landing, a.by)).unzip();
    trust::whole(repo, &all)?;
    let metas: HashMap<String, (meta::BranchMeta, String)> =
        meta::list(&repo.git)?.into_iter().map(|(m, c)| (m.name.clone(), (m, c))).collect();
    // a record that only came as a public copy has another name: it is the one that says it landed as this commit
    let copies: HashMap<&str, &meta::BranchMeta> = metas
        .values()
        .map(|(m, _)| m)
        .filter(|m| crate::anonymous::is_id(crate::anonymous::Kind::Task, &m.name))
        .flat_map(|m| {
            let as_was = m.reverted.iter().map(|r| r.merged_as.as_str());
            m.merged_as.as_deref().into_iter().chain(as_was).map(move |c| (c, m))
        })
        .collect();
    // newest first; everything after the oldest spruce landing is checked
    let first = all.iter().rposition(|l| l.branch.is_some());
    let (checked_part, before) = match first {
        Some(i) => (&all[..=i], all.len() - i - 1),
        None => (&all[..0], all.len()),
    };
    // with a local main, the landings not on the remote's main yet are local: their records may be too
    let published = match repo.is_local_main() && repo.has_remote() {
        true => Some(repo.git.rev(&format!("refs/remotes/{}/{}", repo.remote, repo.main))),
        false => None,
    };
    let local_only = |c: &str| match &published {
        Some(Some(p)) => !repo.git.is_ancestor(c, p),
        Some(None) => true,
        None => false,
    };
    let below = all.get(checked_part.len());
    let mut unowned = owner_violations(repo, checked_part, below, &metas, &copies)?;
    let history = History::read(git, checked_part, below)?;
    let mut trust = Trust::start(repo, &history, below)?;
    let mut commits = None;
    let (mut checked, mut judged) = (vec![], vec![]);
    // oldest first: each landing is judged by what the ones before it left
    for (at, (l, a)) in checked_part.iter().zip(&by).enumerate().rev() {
        let mut v = vec![];
        let mut pending = false;
        match &l.branch {
            None => v.push(violation("no_trailers", "a commit on main that is not a spruce landing".into())),
            Some(b) => match metas.get(b).map(|(m, _)| m).or_else(|| copies.get(l.commit.as_str()).copied()) {
                None if local_only(&l.commit) => pending = true,
                None => v.push(violation("no_meta", format!("no metadata for branch {b}"))),
                // a landing that was reverted later (`spruce op undo`): the branch was reopened or closed since
                Some(m) if m.reverted.iter().any(|r| r.merged_as == l.commit) => {}
                Some(m) if m.status == Status::Open && local_only(&l.commit) => pending = true,
                Some(m) if m.status != Status::Merged => {
                    v.push(violation("meta_not_merged", format!("{b} is {} in its metadata", m.status.as_str())))
                }
                Some(m) if m.merged_as.as_deref() != Some(l.commit.as_str()) => v.push(violation(
                    "meta_other_commit",
                    format!("{b} says it was merged as {}", m.merged_as.as_deref().unwrap_or("nothing")),
                )),
                Some(_) => {}
            },
        }
        v.extend(unowned.remove(&l.commit));
        v.extend(trust.broken());
        let judges = trust.judges()?;
        let (mut role, mut sponsor, mut who) = (None, None, None);
        if trust::is_by_agent(a) {
            // the first commit of all has no main before it
            let rules = if at + 1 < all.len() { Some(trust.rules()?) } else { None };
            let (r, s, found) = by_agent(repo, l, a, rules.as_ref());
            (role, sponsor) = (r, s);
            v.extend(found);
            who = judges.as_ref().and_then(|j| signature::agent(j.people, &l.merged_by));
        } else if let Some(j) = &judges {
            who = j.people.find(&l.merged_by, None);
            match who {
                None => v.push(violation("unknown_lander", format!("{} is not in {}", l.merged_by, j.file))),
                Some(who) => {
                    role = Some(who.role.as_str().to_string());
                    match who.role {
                        Role::Person => {}
                        Role::Agent => v.push(violation(
                            "agent_landed",
                            format!(
                                "{} is an agent: agents work on branches, people land them (an agent only with \
                                 `spruce merge --agent`, where main allows it)",
                                l.merged_by
                            ),
                        )),
                        Role::ExternalAgent => match j.people.sponsor(who) {
                            Some(s) => sponsor = Some(format!("{} <{}>", s.name, s.email)),
                            None => v.push(violation(
                                "no_sponsor",
                                format!("{} acts for nobody listed as a person (on_behalf_of)", l.merged_by),
                            )),
                        },
                    }
                }
            }
        }
        let signature = signature::judge(who, judges.as_ref().map_or(&Default::default(), |j| j.keys), || {
            let cat = match &mut commits {
                Some(c) => c,
                none => none.insert(git.cat(true)?),
            };
            let gone = || Error::new(INTEGRITY, "incomplete_history", format!("the commit {} is missing", l.commit));
            let raw = cat.read(&l.commit, "commit")?.ok_or_else(gone)?;
            signature::verify_commit(&raw, l.commit.len() == 64, git.envs())
        })?;
        v.extend(signature.violation().map(|kind| violation(&kind, signature.message.clone())));
        let judged_by = trust.judged_by()?;
        let policy_change = trust.pass(l, &mut v);
        judged.push(Judged { by: a.clone(), signature, judged_by, policy_change });
        checked.push(Checked {
            landing: l.clone(),
            role,
            on_behalf_of: sponsor,
            violations: v,
            accepted: None,
            record_pending: pending,
        });
    }
    checked.reverse();
    judged.reverse();
    let people_file = trust.judges()?.map(|j| j.file.to_string());
    let (accepts, verify_file) = trust.accepted()?.unzip();
    let mut warnings = match &accepts {
        Some(a) => apply_accepts(a, &mut checked, &all[checked_part.len()..]),
        None => vec![],
    };
    warnings.extend(trust.untrusted());
    let marks = crate::marks::verify(repo)?;
    let landing_violations = checked.iter().flat_map(|c| &c.violations);
    let accepted = landing_violations.clone().filter(|v| v.accepted).count();
    let violations =
        landing_violations.filter(|v| !v.accepted).count() + marks.iter().map(|m| m.violations.len()).sum::<usize>();
    let boundary = below.filter(|_| !checked.is_empty()).map(|l| l.commit.clone());
    let report = Report {
        checked,
        before_spruce: before,
        people: people_file.is_some(),
        people_file,
        verify_file,
        marks,
        violations,
        accepted,
        warnings,
    };
    Ok(Verified { report, judged, boundary })
}

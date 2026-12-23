//! Landings on main: `log` lists them, `verify` checks them against the branch metadata and `.spruce/people.toml`
//! (and checks the marks, see `marks::verify`); `.spruce/verify.toml` accepts reviewed exceptions (`accept`). When
//! main has no such file, its local copy in the common git dir (`<git dir>/spruce/people.toml`, `.../verify.toml`)
//! is the policy.

use crate::accept;
use crate::error::Result;
use crate::meta::{self, Status};
use crate::people::{self, People, Role};
use crate::repo::Repo;
use crate::util::short;
use serde::Serialize;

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
}

/// A landing checked against the policy.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    #[serde(flatten)]
    pub landing: Landing,
    /// Role of the lander in `.spruce/people.toml` (None: not listed, or no file).
    pub role: Option<String>,
    /// For an external agent: the person it acts for.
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
    /// `no_sponsor`.
    pub kind: String,
    pub message: String,
    /// Accepted by `.spruce/verify.toml`: reported, not counted.
    pub accepted: bool,
}

/// An entry of `.spruce/verify.toml` that accepts nothing (stale): reported, not a violation.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// `accept_not_checked` (the commit is not a checked commit of main), `accept_nothing` (the commit has no
    /// violations), `accept_unused_kind` (the commit has no violation of a kind the entry lists).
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
    /// Stale entries of `.spruce/verify.toml`.
    pub warnings: Vec<Warning>,
}

const FMT: &str = "%H%x1f%s%x1f%aI%x1f%cn <%ce>%x1f%(trailers:key=Spruce-Branch,valueonly,separator=)%x1f\
%(trailers:key=Spruce-Head,valueonly,separator=)%x1f%(trailers:key=Spruce-Author,valueonly,separator=)%x1f\
%(trailers:key=Spruce-Merged-By,valueonly,separator=)%x1f%(trailers:key=Spruce-Journal,valueonly,separator=%x2C)%x1e";

/// First-parent commits of main, newest first (`limit`: at most that many).
pub fn log(repo: &Repo, limit: Option<usize>) -> Result<Vec<Landing>> {
    let Some(main) = repo.main_head() else { return Ok(vec![]) };
    log_from(repo, &main, limit)
}

/// `log` from commit `main`.
fn log_from(repo: &Repo, main: &str, limit: Option<usize>) -> Result<Vec<Landing>> {
    let fmt = format!("--format={FMT}");
    let mut args = vec!["log", "--first-parent", &fmt];
    let n;
    if let Some(l) = limit {
        n = format!("--max-count={l}");
        args.push(&n);
    }
    args.push(main);
    let out = repo.git.run(&args)?;
    let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(out
        .split('\x1e')
        .map(|r| r.trim_matches('\n'))
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let f: Vec<&str> = r.split('\x1f').collect();
            if f.len() < 9 {
                return None;
            }
            let (merged_by, source) = match opt(f[7]) {
                Some(m) => (m, "trailer"),
                None => (f[3].to_string(), "committer"),
            };
            Some(Landing {
                commit: f[0].into(),
                title: f[1].into(),
                time: f[2].into(),
                branch: opt(f[4]),
                head: opt(f[5]),
                author: opt(f[6]),
                merged_by,
                merged_by_source: source.into(),
                journals: f[8].split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
            })
        })
        .collect())
}

fn violation(kind: &str, message: String) -> Violation {
    Violation { kind: kind.into(), message, accepted: false }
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
    // main, its landings and the two files on it: three git processes
    let main = repo.main_head();
    let all = match &main {
        Some(m) => log_from(repo, m, None)?,
        None => vec![],
    };
    let files = match &main {
        Some(m) => repo.git.read_many(&[format!("{m}:{}", people::PATH), format!("{m}:{}", accept::PATH)])?,
        None => vec![],
    };
    let text = |i: usize| files.get(i).cloned().flatten().map(|b| String::from_utf8_lossy(&b).into_owned());
    // main's file wins; without one, the local file in the common git dir
    let people_file = people::policy_file(repo, text(0), people::PATH, people::LOCAL)?;
    let verify_file = people::policy_file(repo, text(1), accept::PATH, accept::LOCAL)?;
    let people = people_file.as_ref().map(|(t, f)| People::parse_file(t, f)).transpose()?;
    let accepts = verify_file.as_ref().map(|(t, f)| accept::Accepts::parse_file(t, f)).transpose()?;
    let (people_file, verify_file) = (people_file.map(|(_, f)| f), verify_file.map(|(_, f)| f));
    let metas: std::collections::HashMap<String, meta::BranchMeta> =
        meta::list(&repo.git)?.into_iter().map(|(m, _)| (m.name.clone(), m)).collect();
    // a record that only came as a public copy has another name: it is the one that says it landed as this commit
    let copies: std::collections::HashMap<&str, &meta::BranchMeta> = metas
        .values()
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
    let mut checked = vec![];
    for l in checked_part {
        let mut v = vec![];
        let mut pending = false;
        match &l.branch {
            None => v.push(violation("no_trailers", "a commit on main that is not a spruce landing".into())),
            Some(b) => match metas.get(b).or_else(|| copies.get(l.commit.as_str()).copied()) {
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
        let (mut role, mut sponsor) = (None, None);
        if let (Some(p), Some(file)) = (&people, &people_file) {
            match p.find(&l.merged_by, None) {
                None => v.push(violation("unknown_lander", format!("{} is not in {file}", l.merged_by))),
                Some(who) => {
                    role = Some(who.role.as_str().to_string());
                    match who.role {
                        Role::Person => {}
                        Role::Agent => v.push(violation(
                            "agent_landed",
                            format!("{} is an agent: agents work on branches, people land them", l.merged_by),
                        )),
                        Role::ExternalAgent => match p.sponsor(who) {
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
        checked.push(Checked {
            landing: l.clone(),
            role,
            on_behalf_of: sponsor,
            violations: v,
            accepted: None,
            record_pending: pending,
        });
    }
    let warnings = match &accepts {
        Some(a) => apply_accepts(a, &mut checked, &all[checked_part.len()..]),
        None => vec![],
    };
    let marks = crate::marks::verify(repo)?;
    let landing_violations = checked.iter().flat_map(|c| &c.violations);
    let accepted = landing_violations.clone().filter(|v| v.accepted).count();
    let violations =
        landing_violations.filter(|v| !v.accepted).count() + marks.iter().map(|m| m.violations.len()).sum::<usize>();
    Ok(Report {
        checked,
        before_spruce: before,
        people: people.is_some(),
        people_file,
        verify_file,
        marks,
        violations,
        accepted,
        warnings,
    })
}

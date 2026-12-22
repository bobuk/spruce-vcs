//! `spruce safe check`: what a commit and a journal snapshot would take now, or everything the refs here reach, looked
//! at with the policy of the repository whether safe mode is on or not. It only reads: no object, ref, index, file or
//! cache entry changes (the cache of earlier checks is used, not added to).

use super::stage::Stage;
use super::{BLOCKED, Batch, Guard, NOT_INSPECTED, Policy, Report, Stats, Status, history};
use crate::error::{Error, GENERAL, INTEGRITY, Result};
use crate::git::Git;
use crate::repo::Repo;
use serde_json::json;
use std::path::PathBuf;

/// What [`Repo::safe_check`] found.
#[derive(Clone, Debug)]
pub struct Audit {
    pub report: Report,
    /// The history was walked, not the worktree.
    pub history: bool,
    /// Refs walked (`HEAD` with them); 0 for the worktree.
    pub refs: usize,
    pub stats: Stats,
}

impl Audit {
    /// `{safe: {status, findings, failures, history, refs, bytes_inspected, contents_inspected, checks_reused}}`
    pub fn json(&self) -> serde_json::Value {
        let mut v = self.report.json();
        if let (Some(o), Ok(serde_json::Value::Object(stats))) = (v.as_object_mut(), serde_json::to_value(self.stats)) {
            o.insert("history".into(), json!(self.history));
            o.insert("refs".into(), json!(self.refs));
            o.extend(stats);
        }
        json!({ "safe": v })
    }

    /// As the CLI reports it: an output when clean, else an error with everything found.
    pub fn out(&self) -> Result<crate::Out> {
        let what = if self.history { format!("the history of {} refs", self.refs) } else { "the worktree".into() };
        let (found, failed) = (self.report.findings.len(), self.report.failures.len());
        let (slug, code, head) = match self.report.status() {
            Status::Clean => return Ok(crate::Out::new(format!("clean: {what}"), self.json())),
            Status::Findings => (BLOCKED, GENERAL, format!("{found} finding(s) in {what}")),
            Status::InspectionFailed => {
                (NOT_INSPECTED, INTEGRITY, format!("{failed} thing(s) in {what} not inspected, {found} finding(s)"))
            }
        };
        let lines: Vec<String> = self.report.lines().into_iter().map(|l| format!("  {l}")).collect();
        Err(Error::new(code, slug, format!("{head}\n{}", lines.join("\n"))).data(self.json()))
    }
}

/// A file made outside the repository, removed when the check ends.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(format!("{}.lock", self.0.display()));
    }
}

impl Repo {
    /// Look for what safe mode forbids: in what a commit or a snapshot would take now, or (`history`) in everything
    /// `HEAD`, the branches, the tags, the remote-tracking refs and spruce's own refs here reach. Works with safe mode
    /// off, and changes nothing.
    pub fn safe_check(&self, history: bool) -> Result<Audit> {
        let guard = Guard::new(Policy::from_config(&self.config)?, &self.common_dir, false);
        let git = history::plain(&self.git.vetted());
        let mut batch = guard.batch();
        let refs = if history { all_history(&git, &mut batch)? } else { candidates(self, &git, &mut batch)? };
        let report = batch.report();
        Ok(Audit { report, history, refs, stats: guard.stats() })
    }
}

/// The files of the index and of the worktree.
fn candidates(repo: &Repo, git: &Git, batch: &mut Batch<'_>) -> Result<usize> {
    // staged now, whatever the file says since: a commit of other paths takes it
    super::stage::check_index(git, batch)?;
    // git add passes over entries marked assume-unchanged or skip-worktree, a snapshot does not: looked at through
    // a copy of the index without the marks
    let flagged = flagged(repo, git)?;
    let mut seen = git.clone();
    let mut _temp = None;
    if !flagged.is_empty() {
        let index = PathBuf::from(git.run(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?);
        let copy = Temp(std::env::temp_dir().join(super::hold::unique("spruce-safe-index")));
        std::fs::copy(&index, &copy.0)?;
        seen = git.with_env("GIT_INDEX_FILE", &copy.0.to_string_lossy());
        let list = flagged.join(&0);
        for mark in ["--no-assume-unchanged", "--no-skip-worktree"] {
            seen.run_bytes(&["update-index", mark, "-z", "--stdin"], Some(&list))?;
        }
        _temp = Some(copy);
    }
    Stage::collect(&seen, &repo.root, &seen, &[], batch)?;
    Ok(0)
}

/// Entries with a mark that makes git pass over them, whose files are there.
fn flagged(repo: &Repo, git: &Git) -> Result<Vec<Vec<u8>>> {
    let out = git.run_bytes(&["ls-files", "-v", "-z"], None)?;
    let marked = out.split(|&b| b == 0).filter_map(|l| match l {
        [tag, b' ', path @ ..] if tag.is_ascii_lowercase() || *tag == b'S' => Some(path.to_vec()),
        _ => None,
    });
    Ok(marked.filter(|p| std::fs::symlink_metadata(repo.root.join(super::stage::os(p))).is_ok()).collect())
}

fn all_history(git: &Git, batch: &mut Batch<'_>) -> Result<usize> {
    let args = [
        "for-each-ref",
        "--format=%(objectname) %(refname)",
        "refs/heads",
        "refs/tags",
        "refs/remotes",
        "refs/spruce",
        "refs/marks",
    ];
    let out = git.output(&args, None)?;
    if !out.status.success() || !out.stderr.is_empty() {
        // a broken ref is named on stderr and left out of the list
        batch.failed(b"refs", "git could not read every ref");
    }
    let mut sources: Vec<(String, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(id, name)| (name.to_string(), id.to_string()))
        .collect();
    for (name, _) in &sources {
        batch.text("ref-name", name);
    }
    match git.run(&["rev-parse", "--verify", "-q", "HEAD"]) {
        Ok(id) => sources.push(("HEAD".into(), id)),
        // a branch with no commit yet has no history; anything else is a HEAD that cannot be followed
        Err(_) => {
            let branch = git.run(&["symbolic-ref", "-q", "HEAD"]).ok();
            if branch.is_none_or(|b| {
                git.run(&["rev-parse", "--path-format=absolute", "--git-path", &b])
                    .is_ok_and(|f| PathBuf::from(f).exists())
            }) {
                batch.failed(b"HEAD", "it names nothing that is here");
            }
        }
    }
    history::walk(git, &sources, &[], batch)?;
    Ok(sources.len())
}

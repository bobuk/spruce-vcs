//! Revisions of a task (like Gerrit patchsets): every time a branch is marked ready at a new head, that head is
//! revision N. An interdiff shows what changed between two revisions, without what came in from main when the
//! branch was synced in between.

use crate::error::{Error, Result, USAGE};
use crate::meta::{self, BranchMeta, Revision};
use crate::output::Out;
use crate::repo::Repo;
use crate::review::{self, Verdict};
use crate::util::{now, short};
use serde::Serialize;
use serde_json::json;

/// FNV-1a of the description: tells whether it changed between revisions.
pub fn desc_hash(d: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in d.trim().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Merge base of a head with main now (the head itself when there is no main).
fn base_of(repo: &Repo, head: &str) -> String {
    // no process when main is behind the head (the loose commits show it); no main, no merge base → the head
    repo.git.merge_base(&repo.main_ref(), head).unwrap_or_else(|| head.to_string())
}

/// Append revision N+1 for `head` unless the last revision is that head already.
pub(crate) fn record(repo: &Repo, m: &mut BranchMeta, head: &str) {
    if m.revisions.last().is_some_and(|r| r.head == head) {
        return;
    }
    let n = m.revisions.last().map(|r| r.n + 1).unwrap_or(1);
    m.revisions.push(Revision {
        n,
        head: head.to_string(),
        base: base_of(repo, head),
        time: now(),
        desc: desc_hash(&m.description),
    });
}

/// One side of an interdiff.
#[derive(Serialize, Clone, Debug)]
pub struct Side {
    /// Revision number; `None`: not a recorded revision (the current head, or a reviewed head).
    pub n: Option<u64>,
    pub head: String,
    pub base: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Interdiff {
    pub branch: String,
    pub from: Side,
    pub to: Side,
    /// `from` was replayed onto `to`'s base first (main moved in between).
    pub rebased: bool,
    /// Replaying `from` onto the new base conflicted: the comparison is approximate around the markers.
    pub approximate: bool,
    pub stat: String,
    pub files: Vec<String>,
    pub diff: String,
}

/// The head the last review verdict (request changes / approve) was given at.
pub fn reviewed_head(repo: &Repo, name: &str) -> Option<String> {
    let r = review::read(&repo.git, name);
    r.comments.iter().rev().find(|c| c.verdict != Verdict::Comment).map(|c| c.head.clone())
}

fn current(repo: &Repo, m: &BranchMeta) -> String {
    repo.remote_head(&m.name).or_else(|| repo.local_head(&m.name)).unwrap_or_else(|| m.head.clone())
}

/// Resolve a side: a revision number (`3`), `reviewed`, `head`, or a commit.
fn side(repo: &Repo, m: &BranchMeta, spec: &str) -> Result<Side> {
    if let Ok(n) = spec.trim_start_matches('#').parse::<u64>()
        && let Some(r) = m.revisions.iter().find(|r| r.n == n)
    {
        return Ok(Side { n: Some(r.n), head: r.head.clone(), base: r.base.clone() });
    }
    let head = match spec {
        "head" => current(repo, m),
        "reviewed" => reviewed_head(repo, &m.name)
            .ok_or_else(|| Error::new(USAGE, "not_reviewed", format!("{} has no review yet", m.name)))?,
        c => repo.git.rev(&format!("{c}^{{commit}}")).ok_or_else(|| {
            Error::new(USAGE, "unknown_revision", format!("{} has no revision or commit '{c}'", m.name))
                .next(format!("spruce branch revisions {}", m.name))
        })?,
    };
    let n = m.revisions.iter().find(|r| r.head == head).map(|r| r.n);
    let base =
        m.revisions.iter().find(|r| r.head == head).map(|r| r.base.clone()).unwrap_or_else(|| base_of(repo, &head));
    Ok(Side { n, head, base })
}

/// What changed in the branch between `from` and `to` (default: the last reviewed head, else the previous
/// revision → the current head).
pub fn interdiff(repo: &Repo, name: &str, from: Option<&str>, to: Option<&str>) -> Result<Interdiff> {
    let (m, _) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
    let to = side(repo, &m, to.unwrap_or("head"))?;
    let from = match from {
        Some(f) => side(repo, &m, f)?,
        None => {
            let reviewed = reviewed_head(repo, name).filter(|h| *h != to.head);
            match reviewed {
                Some(h) => side(repo, &m, &h)?,
                None => {
                    let prev = m.revisions.iter().rev().find(|r| r.head != to.head).ok_or_else(|| {
                        Error::new(USAGE, "one_revision", format!("{name} has no earlier revision to compare with"))
                            .next(format!("spruce branch revisions {name}"))
                    })?;
                    Side { n: Some(prev.n), head: prev.head.clone(), base: prev.base.clone() }
                }
            }
        }
    };
    // replay `from`'s own changes onto `to`'s base, so main's changes in between do not show
    // (with safe mode on the replayed tree stays in quarantine, only to be compared)
    let quarantine = repo.guard.as_ref().map(|_| crate::safe::quarantine::Quarantine::new(&repo.git)).transpose()?;
    let git = quarantine.as_ref().map_or(&repo.git, |q| q.git());
    let (old_tree, rebased, approximate) = if from.base == to.base || repo.git.is_ancestor(&to.base, &from.head) {
        (from.head.clone(), false, false)
    } else {
        let out = git.output(
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                &format!("--merge-base={}", from.base),
                &to.base,
                &from.head,
            ],
            None,
        )?;
        let tree = String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").to_string();
        if tree.is_empty() { (from.head.clone(), false, true) } else { (tree, true, out.status.code() == Some(1)) }
    };
    let diff = git.run(&["diff", "--no-color", &old_tree, &to.head])?;
    let stat = git.run(&["diff", "--shortstat", &old_tree, &to.head])?.trim().to_string();
    let files: Vec<String> =
        git.run(&["diff", "--name-only", &old_tree, &to.head])?.lines().map(String::from).collect();
    Ok(Interdiff { branch: name.to_string(), from, to, rebased, approximate, stat, files, diff })
}

fn label(s: &Side) -> String {
    match s.n {
        Some(n) => format!("#{n} ({})", short(&s.head)),
        None => short(&s.head).to_string(),
    }
}

/// `spruce branch revisions [NAME]`.
pub fn revisions_cmd(repo: &Repo, name: String) -> Result<Out> {
    let _ = repo.fetch_to_read();
    let (m, _) = meta::read(&repo.git, &name)?.ok_or_else(|| meta::not_found(&name))?;
    let reviewed = reviewed_head(repo, &name);
    let mut human = String::new();
    let mut prev_desc = None;
    for r in &m.revisions {
        human.push_str(&format!(
            "#{:<3} {}  {}{}{}\n",
            r.n,
            short(&r.head),
            r.time.get(..16).unwrap_or(&r.time).replace('T', " "),
            if prev_desc.is_some_and(|d| d != r.desc.as_str()) { "  description changed" } else { "" },
            if reviewed.as_deref() == Some(r.head.as_str()) { "  ← last review" } else { "" }
        ));
        prev_desc = Some(r.desc.as_str());
    }
    if m.revisions.is_empty() {
        human = format!("{name} has no revisions yet: one is recorded each time it is marked ready at a new head");
    }
    let data = json!({ "branch": name, "revisions": m.revisions, "reviewed_head": reviewed,
                       "fetched_secs_ago": crate::fetched::secs_ago(repo, None) });
    let out = Out::new(human, data);
    Ok(if m.revisions.len() > 1 || reviewed.is_some() {
        out.next(format!("spruce branch interdiff {name}"))
    } else {
        out
    })
}

/// `spruce branch interdiff [NAME] [FROM] [TO]`.
pub fn interdiff_cmd(repo: &Repo, name: String, from: Option<String>, to: Option<String>, stat: bool) -> Result<Out> {
    let _ = repo.fetch_to_read();
    let d = interdiff(repo, &name, from.as_deref(), to.as_deref())?;
    let mut human = format!(
        "{name}: {} → {}{}{}\n{}\n",
        label(&d.from),
        label(&d.to),
        if d.rebased { ", replayed onto the new base" } else { "" },
        if d.approximate { " (approximate: replaying conflicted)" } else { "" },
        if d.stat.is_empty() { "no changes" } else { &d.stat }
    );
    if !stat {
        human.push('\n');
        human.push_str(&d.diff);
    }
    let mut data = serde_json::to_value(&d)?;
    data["fetched_secs_ago"] = crate::fetched::secs_ago(repo, None);
    Ok(Out::new(human, data))
}

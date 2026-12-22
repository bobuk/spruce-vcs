//! Early warning about parallel tasks stepping on each other: which open branches change the same files,
//! and whether those changes actually conflict. Used by `spruce status`, `spruce branch list` and the viewer.
//!
//! Cost: one merge-base + one `diff --name-only` per branch, and one `merge-tree` per pair of branches that
//! share a changed file (pairs with nothing in common are skipped).

use crate::error::Result;
use crate::meta::{self, Status};
use crate::repo::Repo;
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

/// What one branch changes since its base (its merge-base with main).
pub struct Changes {
    pub name: String,
    pub head: String,
    pub files: BTreeSet<String>,
    /// Paths this branch conflicts in with main, computed only when needed.
    main_conflicts: OnceCell<Vec<String>>,
}

impl Changes {
    fn main_conflicts(&self, repo: &Repo) -> &[String] {
        self.main_conflicts
            .get_or_init(|| repo.main_head().map(|mh| conflicts(repo, &mh, &self.head)).unwrap_or_default())
    }
}

/// Another branch that changes some of the same files.
#[derive(Clone, Debug)]
pub struct Overlap {
    pub branch: String,
    /// Files both branches change.
    pub files: Vec<String>,
    /// Merging both would conflict.
    pub conflict: bool,
    /// The shared files that would conflict.
    pub conflict_files: Vec<String>,
}

impl Overlap {
    pub fn json(&self) -> Value {
        json!({ "branch": self.branch, "files": self.files, "conflict": self.conflict, "conflict_files": self.conflict_files })
    }

    /// "conflicts in a, b" / "also changes a, b"
    pub fn describe(&self) -> String {
        if self.conflict {
            format!("conflicts in {}", list(&self.conflict_files, 4))
        } else {
            format!("also changes {}", list(&self.files, 4))
        }
    }
}

fn list(files: &[String], max: usize) -> String {
    let mut s = files.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > max {
        s.push_str(&format!(" and {} more", files.len() - max));
    }
    s
}

pub fn to_json(overlaps: &[Overlap]) -> Value {
    Value::Array(overlaps.iter().map(Overlap::json).collect())
}

/// Files `head` changes since its merge-base with main (or since `fallback_base` when main is unknown).
pub fn changes(repo: &Repo, name: &str, head: &str, fallback_base: Option<&str>) -> Option<Changes> {
    let base = repo
        .main_head()
        .and_then(|mh| repo.git.run(&["merge-base", &mh, head]).ok())
        .filter(|b| !b.is_empty())
        .or_else(|| fallback_base.map(String::from))?;
    let out = repo.git.output(&["diff", "--name-only", "--no-renames", "-z", &base, head], None).ok()?;
    if !out.status.success() {
        return None;
    }
    let files =
        out.stdout.split(|&b| b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned());
    Some(Changes {
        name: name.to_string(),
        head: head.to_string(),
        files: files.collect(),
        main_conflicts: OnceCell::new(),
    })
}

/// Open branches (ready ones included) with a pushed head: (name, remote head, base from metadata).
pub fn open_branches(repo: &Repo) -> Result<Vec<(String, String, String)>> {
    let mut v: Vec<(String, String, String)> = meta::list(&repo.git)?
        .into_iter()
        .map(|(m, _)| m)
        .filter(|m| m.status == Status::Open)
        .filter_map(|m| repo.remote_head(&m.name).map(|h| (m.name, h, m.base)))
        .collect();
    v.sort();
    Ok(v)
}

/// How `a` and `b` overlap, seen from `a`; None when they share no changed file.
pub fn pair(repo: &Repo, a: &Changes, b: &Changes) -> Option<Overlap> {
    let files: Vec<String> = a.files.intersection(&b.files).cloned().collect();
    if files.is_empty() || a.head == b.head {
        return None;
    }
    // one stacked on the other (`spruce start --on`): sharing the parent's changes is the point
    if repo.git.is_ancestor(&a.head, &b.head) || repo.git.is_ancestor(&b.head, &a.head) {
        return None;
    }
    let mut conflict_files: Vec<String> =
        conflicts(repo, &a.head, &b.head).into_iter().filter(|f| files.contains(f)).collect();
    if !conflict_files.is_empty() {
        // a side that already conflicts with main in a file (e.g. the other one pulled main in) is a conflict
        // with main, reported at `spruce pull`/`merge` time, not one between these two tasks
        conflict_files.retain(|f| !a.main_conflicts(repo).contains(f) && !b.main_conflicts(repo).contains(f));
    }
    Some(Overlap { branch: b.name.clone(), conflict: !conflict_files.is_empty(), conflict_files, files })
}

/// Paths that conflict when merging `a` and `b` (empty when they merge cleanly).
pub fn conflicts(repo: &Repo, a: &str, b: &str) -> Vec<String> {
    try_conflicts(repo, a, b).ok().flatten().unwrap_or_default()
}

/// [`conflicts`]; `None` when they merge cleanly (or git cannot merge them at all).
pub fn try_conflicts(repo: &Repo, a: &str, b: &str) -> Result<Option<Vec<String>>> {
    let args = ["merge-tree", "--write-tree", "--name-only", "--no-messages", a, b];
    let out = crate::safe::quarantine::merge_preview(&repo.git, &args)?;
    if out.status.code() != Some(1) {
        return Ok(None);
    }
    let mut paths: Vec<String> =
        String::from_utf8_lossy(&out.stdout).lines().skip(1).filter(|l| !l.is_empty()).map(String::from).collect();
    paths.dedup();
    Ok(Some(paths))
}

/// Overlaps of branch `name` at `head` (e.g. the local HEAD, with unpushed checkpoints) with every other open branch.
pub fn against(repo: &Repo, name: &str, head: &str) -> Result<Vec<Overlap>> {
    let base = meta::read(&repo.git, name)?.map(|(m, _)| m.base);
    let Some(me) = changes(repo, name, head, base.as_deref()) else { return Ok(vec![]) };
    if me.files.is_empty() {
        return Ok(vec![]);
    }
    let mut res = vec![];
    for (other, h, b) in open_branches(repo)? {
        if other == name {
            continue;
        }
        if let Some(c) = changes(repo, &other, &h, Some(&b))
            && let Some(o) = pair(repo, &me, &c)
        {
            res.push(o);
        }
    }
    Ok(sorted(res))
}

/// Overlaps between all open branches: branch → the other branches it overlaps with.
/// Branches without overlaps are absent.
pub fn all(repo: &Repo) -> Result<BTreeMap<String, Vec<Overlap>>> {
    let ch: Vec<Changes> =
        open_branches(repo)?.into_iter().filter_map(|(n, h, b)| changes(repo, &n, &h, Some(&b))).collect();
    let mut map: BTreeMap<String, Vec<Overlap>> = BTreeMap::new();
    for (i, a) in ch.iter().enumerate() {
        for b in &ch[i + 1..] {
            if let Some(o) = pair(repo, a, b) {
                // the merge-tree result is symmetric: reuse it for the other side
                let back = Overlap { branch: a.name.clone(), ..o.clone() };
                map.entry(a.name.clone()).or_default().push(o);
                map.entry(b.name.clone()).or_default().push(back);
            }
        }
    }
    Ok(map.into_iter().map(|(k, v)| (k, sorted(v))).collect())
}

/// Conflicts first, then by branch name.
fn sorted(mut v: Vec<Overlap>) -> Vec<Overlap> {
    v.sort_by(|a, b| b.conflict.cmp(&a.conflict).then_with(|| a.branch.cmp(&b.branch)));
    v
}

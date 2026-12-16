//! Branch metadata lives in `refs/spruce/branches/<name>`: one commit per event,
//! tree = branch.toml + description.md (+ review.toml, see `review.rs`), parents = [previous meta, branch head].

use crate::error::{Error, INTEGRITY, Result, USAGE};
use crate::git::Git;
use crate::repo::{RefUpdate, Repo};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Open,
    Closed,
    Merged,
}

impl Status {
    pub fn as_str(&self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Closed => "closed",
            Status::Merged => "merged",
        }
    }
}

/// Format of `branch.toml` this build writes. 0: written before formats were versioned (no `format` key).
/// Readers accept every version up to this one; a newer one is an integrity error (upgrade spruce).
pub const FORMAT: u32 = 1;

/// A landing of the branch that was reverted (`spruce op undo` of its merge); the branch was reopened or closed.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Reverted {
    pub merged_as: String,
    pub reverted_by: String,
}

/// A file a merge into the branch left conflicted (`spruce pull`): committed with conflict markers, to be
/// resolved later (`spruce resolve`). Blob ids of the three sides; empty when that side has no such file.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Conflict {
    pub path: String,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub ours: String,
    #[serde(default)]
    pub theirs: String,
    /// The file got conflict markers (a text conflict); otherwise (binary, deleted on one side) it must be
    /// resolved by name.
    #[serde(default)]
    pub markers: bool,
    /// What was merged in: `main`, `origin/<branch>`, or the parent branch.
    #[serde(default)]
    pub with: String,
}

/// The journal step a branch was started from (`spruce start --from-step`).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ForkedFrom {
    pub session: String,
    pub step: u64,
}

/// A revision of the task: a head it was marked ready at (`spruce branch revisions`).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Revision {
    pub n: u64,
    pub head: String,
    /// Merge base with main when it was recorded.
    pub base: String,
    pub time: String,
    /// Hash of the description then (tells whether it changed).
    pub desc: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BranchMeta {
    #[serde(default)]
    pub format: u32,
    pub name: String,
    pub author: String,
    pub created: String,
    pub base: String,
    pub status: Status,
    pub head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_as: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_reason: Option<String>,
    /// Who landed it (`Name <email>`): spruce's merge, or the program that reported it with `branch_merged`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_by: Option<String>,
    /// Id of the task in the program that made the branch (`branch_adopt`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    /// Stacked on this branch (`spruce start --on`), while it is not restacked onto main.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The parent's head this branch last took in (start or pull).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_head: Option<String>,
    /// Files its landing merged by declarations (the structural merge driver).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structural: Vec<String>,
    /// Split off from this branch (`spruce split`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_from: Option<String>,
    /// Started from the working tree of a journal step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    /// Heads it was marked ready at, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revisions: Vec<Revision>,
    /// Files left conflicted by a merge into the branch, not resolved yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<Conflict>,
    /// Landings of this branch that were reverted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reverted: Vec<Reverted>,
    #[serde(skip)]
    pub description: String,
}

/// Trailers a landing commit on main carries: `Spruce-Branch`, `Spruce-Head` (the head that was landed: the ready
/// head, else the last known head), `Spruce-Author`, and `Spruce-Merged-By` when `merged_by` is set. A program that
/// lands a branch itself appends them to its commit message (after a blank line).
pub fn trailers(m: &BranchMeta) -> String {
    let head = m.ready_head.as_deref().unwrap_or(&m.head);
    let mut t = format!("Spruce-Branch: {}\nSpruce-Head: {head}\nSpruce-Author: {}\n", m.name, m.author);
    if let Some(by) = &m.merged_by {
        t.push_str(&format!("Spruce-Merged-By: {by}\n"));
    }
    t
}

/// Exit 5 when a branch still has conflicted files.
pub fn unresolved(m: &BranchMeta) -> Error {
    let paths: Vec<&str> = m.conflicts.iter().map(|c| c.path.as_str()).collect();
    Error::new(
        crate::error::CONFLICT,
        "unresolved_conflicts",
        format!("{} has {} conflicted file(s): {}", m.name, paths.len(), paths.join(", ")),
    )
    .data(serde_json::json!({ "conflict_paths": paths }))
    .next("spruce resolve <path>")
}

pub fn meta_ref(name: &str) -> String {
    format!("refs/spruce/branches/{name}")
}

pub fn not_found(name: &str) -> Error {
    Error::new(USAGE, "unknown_branch", format!("no spruce branch named '{name}'")).next("spruce branch list --all")
}

pub fn read_commit(git: &Git, commit: &str) -> Result<BranchMeta> {
    let t = git
        .show_file(commit, "branch.toml")
        .ok_or_else(|| Error::new(INTEGRITY, "bad_meta", format!("meta commit {commit} has no branch.toml")))?;
    let mut m: BranchMeta = toml::from_str(&t)?;
    crate::util::check_format("branch metadata", commit, m.format, FORMAT)?;
    m.description = git.show_file(commit, "description.md").unwrap_or_default();
    Ok(m)
}

pub fn read(git: &Git, name: &str) -> Result<Option<(BranchMeta, String)>> {
    match git.rev(&meta_ref(name)) {
        Some(c) => Ok(Some((read_commit(git, &c)?, c))),
        None => Ok(None),
    }
}

/// Every branch's metadata: one `for-each-ref` and one `cat-file --batch` for all of them.
pub fn list(git: &Git) -> Result<Vec<(BranchMeta, String)>> {
    let out = git.run(&["for-each-ref", "--format=%(objectname)", "refs/spruce/branches/"])?;
    let commits: Vec<&str> = out.lines().filter(|l| !l.is_empty()).collect();
    let specs: Vec<String> =
        commits.iter().flat_map(|c| [format!("{c}:branch.toml"), format!("{c}:description.md")]).collect();
    let blobs = git.read_many(&specs)?;
    let text = |i: usize| blobs.get(i).cloned().flatten().map(|b| String::from_utf8_lossy(&b).into_owned());
    commits
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let t = text(2 * i)
                .ok_or_else(|| Error::new(INTEGRITY, "bad_meta", format!("meta commit {c} has no branch.toml")))?;
            let mut m: BranchMeta = toml::from_str(&t)?;
            crate::util::check_format("branch metadata", c, m.format, FORMAT)?;
            m.description = text(2 * i + 1).unwrap_or_default();
            Ok((m, c.to_string()))
        })
        .collect()
}

pub fn write(git: &Git, m: &BranchMeta, parents: &[String], event: &str) -> Result<String> {
    write_with(git, m, parents, event, &[])
}

/// `write` plus extra files (name, blob id). With parents = [previous meta, head], files of the previous meta
/// commit other than branch.toml/description.md (e.g. review.toml) are carried over unless replaced.
pub fn write_with(
    git: &Git,
    m: &BranchMeta,
    parents: &[String],
    event: &str,
    extra: &[(String, String)],
) -> Result<String> {
    let m = &BranchMeta { format: FORMAT, ..m.clone() };
    let toml = toml::to_string(m)?;
    let files: [(String, &[u8]); 2] =
        [("branch.toml".into(), toml.as_bytes()), ("description.md".into(), m.description.as_bytes())];
    let mut entries: Vec<(String, String)> = extra.to_vec();
    if parents.len() >= 2 {
        for line in git.run(&["ls-tree", &parents[0]])?.lines() {
            let Some((info, name)) = line.split_once('\t') else { continue };
            let mut f = info.split_whitespace();
            if let (Some(_), Some("blob"), Some(sha)) = (f.next(), f.next(), f.next())
                && !entries.iter().any(|(n, _)| n == name)
                && !files.iter().any(|(n, _)| n == name)
            {
                entries.push((name.to_string(), sha.to_string()));
            }
        }
    }
    // straight into the object store when the repository allows it (no git process), else through git
    git.write_files_commit(&files, &entries, parents, event)
}

/// Ready means: marked ready at exactly the commit the remote branch points to now.
pub fn is_ready(repo: &Repo, m: &BranchMeta) -> bool {
    m.status == Status::Open && m.ready_head.is_some() && m.ready_head == repo.remote_head(&m.name)
}

/// Fetch, change the metadata, push it with compare-and-swap; retry if someone raced us.
pub fn mutate(repo: &Repo, name: &str, event: &str, f: impl Fn(&mut BranchMeta) -> Result<()>) -> Result<BranchMeta> {
    let mut last = None;
    for _ in 0..3 {
        repo.fetch()?;
        let (mut m, old) = read(&repo.git, name)?.ok_or_else(|| not_found(name))?;
        f(&mut m)?;
        let head = repo.remote_head(name).unwrap_or_else(|| m.head.clone());
        m.head = head.clone();
        let new = write(&repo.git, &m, &[old.clone(), head], event)?;
        match repo.push(&[RefUpdate { src: Some(new), dst: meta_ref(name), expect: Some(old) }]) {
            Ok(()) => return Ok(m),
            Err(e) if e.slug == "remote_moved" => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("retried"))
}

/// Metadata events of a branch, newest first: (time, who, event).
/// Stops where the meta history ends (the first meta commit's parent is a code commit).
pub fn events(git: &Git, name: &str) -> Result<Vec<(String, String, String)>> {
    let out = git.run(&["log", "--first-parent", "--format=%H%x1f%aI%x1f%an%x1f%s", &meta_ref(name)])?;
    let rows: Vec<Vec<String>> = out.lines().map(|l| l.splitn(4, '\x1f').map(String::from).collect()).collect();
    let specs: Vec<String> = rows.iter().map(|r| format!("{}:branch.toml", r[0])).collect();
    let blobs = git.read_many(&specs)?;
    Ok(rows
        .into_iter()
        .zip(blobs)
        .take_while(|(_, b)| b.is_some())
        .filter(|(r, _)| r.len() == 4)
        .map(|(r, _)| (r[1].clone(), r[2].clone(), r[3].clone()))
        .collect())
}

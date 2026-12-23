//! Branch metadata lives in `refs/spruce/branches/<name>`: one commit per event,
//! tree = branch.toml + description.md (+ review.toml, see `review.rs`; pr.toml and its attachments, see `pr`),
//! parents = [previous meta, branch head].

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
    /// Its GitHub pull request (`spruce pr`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<crate::pr::PrRef>,
    /// Its landing was let past the merge policy (`spruce merge --override`): why, and past what.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_override: Option<crate::policy::PolicyOverride>,
    /// Its landing changed protected files (`.spruce/owners`): the metadata commit whose reviews it went by, the same as
    /// in the `Spruce-Review` trailer of the landing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landed_review: Option<String>,
    /// Its landing was made by an agent (`spruce merge --agent`): how, and for whom. The same is in the trailers
    /// `Spruce-Landed-Via` and `Spruce-Sponsor` of the landing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_landing: Option<crate::agent_landing::AgentLanding>,
    #[serde(skip)]
    pub description: String,
}

/// Trailers a landing commit on main carries: `Spruce-Branch`, `Spruce-Head` (the head that was landed: the ready
/// head, else the last known head), `Spruce-Author`, `Spruce-Merged-By` when `merged_by` is set, and `Spruce-Landed-Via`
/// and `Spruce-Sponsor` when `agent_landing` is. A program that lands a branch itself appends them to its commit message
/// (after a blank line).
pub fn trailers(m: &BranchMeta) -> String {
    let head = m.ready_head.as_deref().unwrap_or(&m.head);
    let mut t = format!("Spruce-Branch: {}\nSpruce-Head: {head}\nSpruce-Author: {}\n", m.name, m.author);
    if let Some(by) = &m.merged_by {
        t.push_str(&format!("Spruce-Merged-By: {by}\n"));
    }
    if let Some(a) = &m.agent_landing {
        let (via, sponsor) = (crate::agent_landing::VIA, crate::agent_landing::SPONSOR);
        t.push_str(&format!("{via}: {}\n{sponsor}: {}\n", a.method, a.sponsor));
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
    Ok(read_with(git, name, &[])?.map(|r| (r.meta, r.commit)))
}

/// A branch's metadata as [`read_with`] reads it.
pub(crate) struct Read {
    pub meta: BranchMeta,
    /// The metadata commit.
    pub commit: String,
    /// Files of the commit besides branch.toml and description.md (e.g. review.toml): (name, blob id).
    pub carried: Vec<(String, String)>,
    /// Commit ids of the revisions asked for with it (`None`: not a commit).
    pub more: Vec<Option<String>>,
}

/// A branch's metadata, with the commit ids of `more` (revisions, e.g. the branch's remote head), at once: from the
/// ref files and loose objects, else one `git cat-file` (`Git::read_commit_files`). `None` when the branch has no
/// metadata.
pub(crate) fn read_with(git: &Git, name: &str, more: &[&str]) -> Result<Option<Read>> {
    let Some(found) = git.read_commit_files(&meta_ref(name), &["branch.toml", "description.md", ""], more)? else {
        return Ok(None);
    };
    let (commit, objs) = (found.commit, found.files);
    let text = |i: usize| objs[i].as_ref().map(|(_, b)| String::from_utf8_lossy(b).into_owned());
    let t =
        text(0).ok_or_else(|| Error::new(INTEGRITY, "bad_meta", format!("meta commit {commit} has no branch.toml")))?;
    let mut m: BranchMeta = toml::from_str(&t)?;
    crate::util::check_format("branch metadata", &commit, m.format, FORMAT)?;
    // as `read_commit` reads it (`show_file`): trailing line breaks dropped
    m.description = text(1).map(|d| d.trim_end_matches('\n').to_string()).unwrap_or_default();
    let carried = objs[2]
        .as_ref()
        .map(|(_, tree)| blobs_of_tree(tree, commit.len() / 2))
        .unwrap_or_default()
        .into_iter()
        .filter(|(n, _)| n != "branch.toml" && n != "description.md")
        .collect();
    Ok(Some(Read { meta: m, commit, carried, more: found.more }))
}

/// The blobs of a raw tree object (`<mode> <name>\0<id>` entries; ids of `hash_len` bytes): (name, id), what
/// `ls-tree` lists as blobs.
fn blobs_of_tree(raw: &[u8], hash_len: usize) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut i = 0;
    while i < raw.len() {
        let Some(sp) = raw[i..].iter().position(|&b| b == b' ') else { break };
        let Some(nul) = raw[i + sp..].iter().position(|&b| b == 0) else { break };
        let mode = &raw[i..i + sp];
        let name = String::from_utf8_lossy(&raw[i + sp + 1..i + sp + nul]).into_owned();
        let start = i + sp + nul + 1;
        let Some(id) = raw.get(start..start + hash_len) else { break };
        // 40000: a tree, 160000: a submodule's commit
        if mode != b"40000" && mode != b"160000" {
            out.push((name, id.iter().map(|b| format!("{b:02x}")).collect()));
        }
        i = start + hash_len;
    }
    out
}

/// A metadata commit and who wrote it.
#[derive(Clone, Debug)]
pub(crate) struct Written {
    pub commit: String,
    pub name: String,
    pub email: String,
}

/// The history of a branch's metadata from `commit` back to its first one, newest first. The first one has a single
/// parent, the code the branch began with: what comes after it is not metadata, whatever files it has.
pub(crate) fn chain(git: &Git, commit: &str) -> Result<Vec<Written>> {
    let mut most = 256;
    loop {
        let (n, format) = (format!("--max-count={most}"), "--format=%H%x1f%P%x1f%ae%x1f%an");
        let args = ["rev-list", "--first-parent", "--no-commit-header", "--encoding=UTF-8", &n, format, commit, "--"];
        let out = git.run(&args)?;
        let mut found = vec![];
        for l in out.lines() {
            let f: Vec<&str> = l.splitn(4, '\x1f').collect();
            let [id, parents, email, name] = f[..] else { continue };
            found.push(Written { commit: id.into(), name: name.into(), email: email.into() });
            if !parents.contains(' ') {
                return Ok(found);
            }
        }
        if found.len() < most {
            return Ok(found);
        }
        most *= 8;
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

/// Safe mode: this metadata may be written, with the files it carries (name, id).
pub(crate) fn check(git: &Git, m: &BranchMeta, carried: &[(String, String)]) -> Result<()> {
    let Some(g) = git.guard() else { return Ok(()) };
    let mut batch = g.batch();
    batch.record("branch.toml", toml::to_string(m)?.as_bytes());
    batch.record("description.md", m.description.as_bytes());
    crate::safe::history::carried(git, carried.iter(), &mut batch)?;
    batch.done("record")
}

/// Safe mode: the metadata of `name` as it is may be written again, with `desc` as the description when there is one.
/// Asked before an operation that ends with a change of it writes anything else.
pub(crate) fn check_next(repo: &Repo, name: &str, desc: Option<&str>) -> Result<()> {
    if !repo.is_safe() {
        return Ok(());
    }
    let Some(mut r) = read_with(&repo.git, name, &[])? else { return Ok(()) };
    if let Some(d) = desc {
        r.meta.description = d.trim().to_string();
    }
    check(&repo.git, &r.meta, &r.carried)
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

/// `write` of a change: the files of the previous metadata commit besides branch.toml and description.md are
/// `carried` (as [`read_with`] found them) instead of listed with `ls-tree` again.
pub(crate) fn write_carried(
    git: &Git,
    m: &BranchMeta,
    parents: &[String],
    event: &str,
    carried: &[(String, String)],
) -> Result<String> {
    let m = &BranchMeta { format: FORMAT, ..m.clone() };
    let toml = toml::to_string(m)?;
    let files: [(String, &[u8]); 2] =
        [("branch.toml".into(), toml.as_bytes()), ("description.md".into(), m.description.as_bytes())];
    // straight into the object store when the repository allows it (no git process), else through git
    git.write_files_commit(&files, carried, parents, event)
}

/// Fetch, change the metadata, push it with compare-and-swap; retry if someone raced us.
pub fn mutate(repo: &Repo, name: &str, event: &str, f: impl Fn(&mut BranchMeta) -> Result<()>) -> Result<BranchMeta> {
    change(repo, name, || Ok(()), |_| event.to_string(), |m, _| f(m))
}

/// [`mutate`] right after a fetch of the same operation: another one only when someone moved the metadata since.
pub(crate) fn mutate_fetched(
    repo: &Repo,
    name: &str,
    event: &str,
    f: impl Fn(&mut BranchMeta) -> Result<()>,
) -> Result<BranchMeta> {
    let event = |_: &()| event.to_string();
    change_from(repo, name, true, || Ok(()), event, |m, _, _| f(m).map(|_| vec![]))
}

/// `mutate` with a check: one fetch of what the change needs (main, the branch and its metadata: see
/// `Repo::fetch_branch`), then `check` (its value goes to `f` and to the event's text), then the metadata is read,
/// changed and pushed with compare-and-swap. Three tries when someone else moved the metadata meanwhile.
pub(crate) fn change<T>(
    repo: &Repo,
    name: &str,
    check: impl Fn() -> Result<T>,
    event: impl Fn(&T) -> String,
    f: impl Fn(&mut BranchMeta, &T) -> Result<()>,
) -> Result<BranchMeta> {
    change_files(repo, name, check, event, |m, v, _| f(m, v).map(|_| vec![]))
}

/// `change` that also writes files of the meta commit: `f` gets the files the commit carries now (name, blob id)
/// and returns the ones to add or replace.
pub(crate) fn change_files<T>(
    repo: &Repo,
    name: &str,
    check: impl Fn() -> Result<T>,
    event: impl Fn(&T) -> String,
    f: impl Fn(&mut BranchMeta, &T, &[(String, String)]) -> Result<Vec<(String, String)>>,
) -> Result<BranchMeta> {
    change_from(repo, name, false, check, event, f)
}

/// `change_files`; `fetched`: the caller has just fetched, so the first try does not.
fn change_from<T>(
    repo: &Repo,
    name: &str,
    fetched: bool,
    check: impl Fn() -> Result<T>,
    event: impl Fn(&T) -> String,
    f: impl Fn(&mut BranchMeta, &T, &[(String, String)]) -> Result<Vec<(String, String)>>,
) -> Result<BranchMeta> {
    let mut last = None;
    let attempt = |fetched: bool| {
        if !fetched {
            repo.fetch_branch(name)?;
        }
        let v = check()?;
        let r = read_with(&repo.git, name, &[&repo.published_ref(name)])?.ok_or_else(|| not_found(name))?;
        let (mut m, old) = (r.meta, r.commit);
        let files = f(&mut m, &v, &r.carried)?;
        let mut carried: Vec<(String, String)> =
            r.carried.into_iter().filter(|(n, _)| !files.iter().any(|(f, _)| f == n)).collect();
        carried.extend(files);
        let head = r.more[0].clone().unwrap_or_else(|| m.head.clone());
        m.head = head.clone();
        let new = write_carried(&repo.git, &m, &[old.clone(), head], &event(&v), &carried)?;
        repo.push(&[RefUpdate { src: Some(new), dst: meta_ref(name), expect: Some(old) }])?;
        Ok(m)
    };
    let _publication = repo.publication();
    for n in 0..3 {
        match repo.holding(|| attempt(fetched && n == 0)) {
            Ok(m) => return Ok(m),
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

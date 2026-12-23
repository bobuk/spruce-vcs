//! Review comments on a task branch. They live in `review.toml` in the branch's meta commit
//! (`refs/spruce/branches/<name>`) next to branch.toml; every later meta commit carries the file over.
//!
//! A verdict (a change request or an approval) is about the head it was given at. A change request is open while the
//! branch head is still that one and no approval came after it: neither a comment nor `spruce ready` ends it, the next
//! push does. The merge policy (`policy.rs`) asks the same.

use crate::error::{Error, Result, USAGE};
use crate::git::Git;
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::repo::{RefUpdate, Repo};
use crate::util::{now, ts_ms};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "review.toml";

/// Before the login in the author of a verdict that came with a sync of the task's pull request.
pub(crate) const SYNCED: &str = "github:@";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Comment,
    RequestChanges,
    Approve,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Comment => "comment",
            Verdict::RequestChanges => "request_changes",
            Verdict::Approve => "approve",
        }
    }

    /// The meta event name, as shown in the branch activity.
    pub fn event(&self) -> &'static str {
        match self {
            Verdict::Comment => "comment",
            Verdict::RequestChanges => "request changes",
            Verdict::Approve => "approve",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Comment {
    pub time: String,
    pub author: String,
    pub verdict: Verdict,
    /// Branch head the comment was made at.
    pub head: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Review {
    #[serde(default, rename = "comment")]
    pub comments: Vec<Comment>,
}

impl Review {
    /// Indexes of the verdicts given at `head`, in the order they were given. That is the order of the record, but for
    /// a pull request's reviews: a sync appends them when it sees them, so an old approval may stand after a change
    /// request made here since. Those go by their time.
    fn verdicts(&self, head: &str) -> Vec<usize> {
        let mut order: Vec<usize> = vec![];
        for (i, c) in self.comments.iter().enumerate() {
            if c.verdict == Verdict::Comment || c.head != head {
                continue;
            }
            let at = match c.author.starts_with(SYNCED) {
                true => {
                    order.iter().rposition(|&k| ts_ms(&self.comments[k].time) <= ts_ms(&c.time)).map_or(0, |p| p + 1)
                }
                false => order.len(),
            };
            order.insert(at, i);
        }
        order
    }

    /// The change request that stands at `head`: the last verdict there, when it is one.
    pub fn standing_request(&self, head: &str) -> Option<&Comment> {
        self.standing(head).map(|i| &self.comments[i])
    }

    fn standing(&self, head: &str) -> Option<usize> {
        self.verdicts(head).pop().filter(|&i| self.comments[i].verdict == Verdict::RequestChanges)
    }

    /// How many authors approve `head`: each by the last verdict they gave there.
    pub fn approvals(&self, head: &str) -> u64 {
        let mut last: std::collections::HashMap<&str, Verdict> = Default::default();
        for i in self.verdicts(head) {
            last.insert(&self.comments[i].author, self.comments[i].verdict);
        }
        last.values().filter(|v| **v == Verdict::Approve).count() as u64
    }

    /// Index of the change request still open for `m` at `head`.
    pub fn open_request(&self, m: &BranchMeta, head: &str) -> Option<usize> {
        self.standing(head).filter(|_| m.status == Status::Open)
    }

    /// The open change request and the comments made after it.
    pub fn open_items(&self, m: &BranchMeta, head: &str) -> &[Comment] {
        self.open_request(m, head).map(|i| &self.comments[i..]).unwrap_or(&[])
    }
}

pub fn read_at(git: &Git, meta_commit: &str) -> Review {
    git.show_file(meta_commit, FILE).and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
}

pub fn read(git: &Git, name: &str) -> Review {
    git.rev(&meta_ref(name)).map(|c| read_at(git, &c)).unwrap_or_default()
}

/// The head a review of `m` looks at: the pushed branch, or the last known head.
pub fn head_of(repo: &Repo, m: &BranchMeta) -> String {
    repo.remote_head(&m.name).unwrap_or_else(|| m.head.clone())
}

/// Open change request and the comments after it, for the branch as it is now.
pub fn open_items(repo: &Repo, m: &BranchMeta) -> Vec<Comment> {
    read(&repo.git, &m.name).open_items(m, &head_of(repo, m)).to_vec()
}

pub fn changes_requested(repo: &Repo, m: &BranchMeta) -> bool {
    m.status == Status::Open && read(&repo.git, &m.name).open_request(m, &head_of(repo, m)).is_some()
}

/// Fetch just this branch's metadata, quietly (offline is fine), so a fresh review shows up in `spruce status`. Not
/// when it was fetched moments ago (`git.fetch_fresh_secs`).
pub fn refresh(repo: &Repo, name: &str) {
    let r = meta_ref(name);
    if repo.has_remote() && !repo.local_records() && !crate::fetched::is_fresh(repo, Some(name)) {
        let since = crate::fetched::now_ms();
        if repo.fetch_record(&r) {
            crate::fetched::note(repo, Some(name), since);
        }
    }
}

/// Add a review comment (fetch, append, push the meta ref with compare-and-swap; retry on races).
/// A change request also takes back "ready".
pub fn add(repo: &Repo, name: &str, verdict: Verdict, text: &str) -> Result<(BranchMeta, Review)> {
    let text = text.trim();
    if verdict == Verdict::Comment && text.is_empty() {
        return Err(Error::new(USAGE, "empty_comment", "the comment is empty"));
    }
    if verdict == Verdict::RequestChanges && text.is_empty() {
        return Err(Error::new(USAGE, "empty_comment", "say what to change"));
    }
    repo.safe_values("review", &[text], || {
        let _ = repo.fetch_soft();
        Ok(vec![format!("{FILE}#comment[{}].text", read(&repo.git, name).comments.len())])
    })?;
    let mut last = None;
    let attempt = || {
        repo.fetch()?;
        let (mut m, old) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
        if verdict != Verdict::Comment && m.status != Status::Open {
            return Err(Error::new(USAGE, "not_open", format!("{name} is {}", m.status.as_str())));
        }
        let head = head_of(repo, &m);
        m.head = head.clone();
        let mut r = read_at(&repo.git, &old);
        r.comments.push(Comment {
            time: now(),
            author: repo.user(),
            verdict,
            head: head.clone(),
            text: text.to_string(),
        });
        if verdict == Verdict::RequestChanges {
            m.ready_head = None;
        }
        let record = toml::to_string(&r)?;
        repo.check_record(FILE, record.as_bytes(), verdict.event())?;
        let blob = repo.git.hash_blob(record.as_bytes())?;
        let new = meta::write_with(&repo.git, &m, &[old.clone(), head], verdict.event(), &[(FILE.into(), blob)])?;
        repo.push(&[RefUpdate { src: Some(new), dst: meta_ref(name), expect: Some(old) }])?;
        Ok((m, r))
    };
    let _publication = repo.publication();
    for _ in 0..3 {
        match repo.holding(attempt) {
            Ok(done) => return Ok(done),
            Err(e) if e.slug == "remote_moved" => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("retried"))
}

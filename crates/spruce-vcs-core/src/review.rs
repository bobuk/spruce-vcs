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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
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
    /// Indexes of the verdicts given at `head`, in the order they were given.
    fn verdicts(&self, head: &str) -> Vec<usize> {
        self.ordered(|c| c.head == head)
    }

    /// Indexes of the verdicts among the comments `of`, in the order they were given. That is the order of the record,
    /// but for a pull request's reviews: a sync appends them when it sees them, so an old approval may stand after a
    /// change request made here since. Those go by their time.
    fn ordered(&self, of: impl Fn(&Comment) -> bool) -> Vec<usize> {
        let mut order: Vec<usize> = vec![];
        for (i, c) in self.comments.iter().enumerate() {
            if c.verdict == Verdict::Comment || !of(c) {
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

/// Who gave a verdict. A comment has the name alone; the address is that of the metadata commit that brought it.
#[derive(Clone, Debug)]
pub(crate) struct Reviewer {
    pub name: String,
    pub email: Option<String>,
    /// The review came with a sync of the pull request: its author on GitHub.
    pub login: Option<String>,
}

impl Reviewer {
    fn of(c: &Comment, by: &meta::Written) -> Reviewer {
        // git leaves these out at the ends of a name
        let bare = |s: &str| s.trim_matches(|k: char| k.is_whitespace() || ".,:;<>\"\\'".contains(k)).to_string();
        let own = bare(&c.author) == bare(&by.name);
        let login = c.author.strip_prefix(SYNCED).filter(|_| !own).map(String::from);
        let email = Some(by.email.clone()).filter(|e| own && !e.is_empty());
        Reviewer { name: c.author.clone(), email, login }
    }

    pub(crate) fn login_key(login: &str) -> String {
        format!("{SYNCED}{}", login.to_lowercase())
    }

    /// The same for every verdict of one person, whatever name they had then.
    fn key(&self) -> String {
        match (&self.login, &self.email) {
            (Some(l), _) => Reviewer::login_key(l),
            (_, Some(e)) => e.to_lowercase(),
            _ => format!("name {}", self.name),
        }
    }

    /// `Ann <ann@example.com>`, `github:@ann`.
    pub(crate) fn shown(&self) -> String {
        match &self.email {
            Some(e) => format!("{} <{e}>", self.name),
            None => self.name.clone(),
        }
    }
}

/// The verdict of a reviewer that counts: the last one, whatever head it is for.
#[derive(Clone, Debug)]
pub(crate) struct LastVerdict {
    pub who: Reviewer,
    pub verdict: Verdict,
    pub head: String,
    /// The head of the parent the branch was stacked on then.
    pub parent_head: Option<String>,
}

/// The last verdict of everyone in the review of the metadata commit `record`. The commits before it say who wrote each
/// comment and what the branch was stacked on: a comment is of the oldest one that has it.
pub(crate) fn last_verdicts(git: &Git, record: &str) -> Result<Vec<LastVerdict>> {
    let review = read_at(git, record);
    if review.comments.is_empty() {
        return Ok(vec![]);
    }
    let chain = meta::chain(git, record)?;
    let files = git.read_many(&chain.iter().map(|w| format!("{}:{FILE}", w.commit)).collect::<Vec<_>>())?;
    let mut from: Vec<Option<usize>> = vec![None; review.comments.len()];
    for (at, file) in files.iter().enumerate() {
        let then: Review =
            file.as_ref().and_then(|b| toml::from_str(&String::from_utf8_lossy(b)).ok()).unwrap_or_default();
        let mut any = false;
        for (i, c) in review.comments.iter().enumerate() {
            if at.checked_sub(1) == from[i] && then.comments.get(i) == Some(c) {
                from[i] = Some(at);
                any = true;
            }
        }
        if !any {
            break;
        }
    }
    let mut last: Vec<(String, usize, Reviewer)> = vec![];
    for i in review.ordered(|_| true) {
        let Some(by) = from[i].map(|at| &chain[at]) else { continue };
        let who = Reviewer::of(&review.comments[i], by);
        let key = who.key();
        last.retain(|(k, ..)| *k != key);
        last.push((key, i, who));
    }
    let mut parents = std::collections::HashMap::new();
    for (_, i, _) in &last {
        let commit = &chain[from[*i].expect("kept above")].commit;
        if !parents.contains_key(commit) {
            parents.insert(commit.clone(), meta::read_commit(git, commit)?.parent_head);
        }
    }
    Ok(last
        .into_iter()
        .map(|(_, i, who)| {
            let c = &review.comments[i];
            let parent_head = parents[&chain[from[i].expect("kept above")].commit].clone();
            LastVerdict { who, verdict: c.verdict, head: c.head.clone(), parent_head }
        })
        .collect())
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

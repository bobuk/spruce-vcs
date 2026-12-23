//! Review comments on a task branch. They live in `review.toml` in the branch's meta commit
//! (`refs/spruce/branches/<name>`) next to branch.toml; every later meta commit carries the file over.
//!
//! A verdict (a change request or an approval) is about the head it was given at. A change request is open while the
//! branch head is still that one and no approval came after it: neither a comment nor `spruce ready` ends it, the next
//! push does.
//!
//! Threads on lines of the diff (`threads.rs`) are in the same file. One that requests a fix is open until somebody
//! resolves it: no push, `spruce ready`, approval or reply ends it.
//!
//! [`Review::requests`] says what of both keeps a branch from landing. The merge policy (`policy.rs`), `review`,
//! `status`, the lists, the viewer and the pull request summaries all ask it.

use crate::error::{Error, Result, USAGE};
use crate::git::Git;
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::repo::{RefUpdate, Repo};
use crate::threads::{self, NewThread, Reply, Resolution, ReviewThread, Thread};
use crate::util::{now, rand_hex, ts_ms};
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
    /// Threads on lines, in the order they were made.
    #[serde(default, rename = "thread", skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<Thread>,
}

/// What reviewers want changed before a head may land.
#[derive(Clone, Debug, Default)]
pub struct Requests<'a> {
    /// The change request that stands at the head.
    pub general: Option<&'a Comment>,
    /// The threads that request a fix and are not resolved.
    pub fixes: Vec<&'a Thread>,
}

impl Requests<'_> {
    pub fn is_empty(&self) -> bool {
        self.general.is_none() && self.fixes.is_empty()
    }
}

impl Review {
    /// Everything that is requested at `head` and not done.
    pub fn requests(&self, head: &str) -> Requests<'_> {
        Requests {
            general: self.standing_request(head),
            fixes: self.threads.iter().filter(|t| t.is_open_fix()).collect(),
        }
    }

    pub fn thread(&self, id: &str) -> Option<&Thread> {
        self.threads.iter().find(|t| t.id == id)
    }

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

/// A name as git keeps it: it leaves these out at the ends.
fn bare(s: &str) -> String {
    s.trim_matches(|k: char| k.is_whitespace() || ".,:;<>\"\\'".contains(k)).to_string()
}

/// Whose word does not count for a landing by an agent: its own, that of the task's author, and what is said under the
/// identity of the clone it lands from. An agent works under any of them, so such a word may be its own. Nobody by
/// default.
#[derive(Clone, Debug, Default)]
pub(crate) struct Own {
    names: Vec<String>,
    /// In lower case.
    emails: Vec<String>,
    /// The author of the task's pull request on GitHub, in lower case.
    login: Option<String>,
}

impl Own {
    /// For the task `m`, whose record is the commit `record`, landed by `agent` (`Name <email>`). Nobody when nothing is
    /// there to be left out: no approval, and no requested fix that is resolved.
    pub(crate) fn of(repo: &Repo, m: &BranchMeta, record: &str, agent: &str) -> Result<Own> {
        let r = read_at(&repo.git, record);
        let approved = r.comments.iter().any(|c| c.verdict == Verdict::Approve);
        if !approved && !r.threads.iter().any(|t| t.request_fix && t.resolved.is_some()) {
            return Ok(Own::default());
        }
        let (name, email) = crate::people::split_ident(agent);
        let here = crate::people::split_ident(&repo.identity_string()).1;
        let first = meta::chain(&repo.git, record)?.pop().map(|w| w.email).unwrap_or_default();
        let known = |list: Vec<String>| list.into_iter().filter(|s| !s.is_empty()).collect();
        Ok(Own {
            names: known(vec![bare(&name), bare(&m.author), bare(&repo.user())]),
            emails: known(vec![email.to_lowercase(), here.to_lowercase(), first.to_lowercase()]),
            login: crate::pr::discussion_at(repo, record).map(|d| d.author.to_lowercase()).filter(|l| !l.is_empty()),
        })
    }

    pub(crate) fn is_nobody(&self) -> bool {
        self.names.is_empty() && self.emails.is_empty()
    }

    pub(crate) fn is(&self, who: &Reviewer) -> bool {
        // (a login is GitHub's word, which lets nobody approve a pull request of their own)
        who.login.is_none()
            && (self.names.contains(&bare(&who.name))
                || who.email.as_ref().is_some_and(|e| self.emails.contains(&e.to_lowercase())))
    }
}

/// `review`, of the metadata commit `record`, as it counts for a landing at `head` in which `own` have no say: without
/// their approvals, and with a requested fix open again when one of them resolved it, or nobody can tell who did (GitHub
/// does not always say), and the branch is still at the commit it was requested at. A new commit is an answer to it, as it
/// is to a change request; "done" without one is not.
pub(crate) fn without(git: &Git, record: &str, review: &Review, own: &Own, head: &str) -> Result<Review> {
    let past = Past::of(git, record)?;
    let from = written_in(&past, review);
    let keep = |(i, c): (usize, &Comment)| {
        let who = Reviewer::of(&c.author, from[i].map(|at| &past.chain[at]));
        (c.verdict != Verdict::Approve || !own.is(&who)).then(|| c.clone())
    };
    let mut left = Review { comments: review.comments.iter().enumerate().filter_map(keep).collect(), threads: vec![] };
    for t in &review.threads {
        let mut t = t.clone();
        if let Some(r) = t.resolved.as_ref().filter(|_| t.request_fix) {
            let (resolved, requested) = past.resolution(&t.id, r);
            let who = Reviewer::of(&r.author, resolved);
            let not_theirs = match &who.login {
                Some(l) => own.login != Some(l.to_lowercase()),
                None => who.email.is_some() && !own.is(&who),
            };
            let at = match requested {
                Some(w) => meta::read_commit(git, &w.commit)?.head,
                None => t.anchor.commit.clone(),
            };
            if at == head && !not_theirs {
                t.resolved = None;
            }
        }
        left.threads.push(t);
    }
    Ok(left)
}

impl Reviewer {
    /// Who signed as `author` in the metadata commit `by`; `None`: it is not known which one that was.
    fn of(author: &str, by: Option<&meta::Written>) -> Reviewer {
        let by = by.filter(|w| bare(author) == bare(&w.name));
        let login = author.strip_prefix(SYNCED).filter(|_| by.is_none()).map(String::from);
        let email = by.map(|w| w.email.clone()).filter(|e| !e.is_empty());
        Reviewer { name: author.to_string(), email, login }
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

/// The metadata commits of a task, newest first, and the review each of them has.
struct Past {
    chain: Vec<meta::Written>,
    files: Vec<Option<Vec<u8>>>,
    read: Vec<std::cell::OnceCell<Review>>,
}

impl Past {
    fn of(git: &Git, record: &str) -> Result<Past> {
        let chain = meta::chain(git, record)?;
        let files = git.read_many(&chain.iter().map(|w| format!("{}:{FILE}", w.commit)).collect::<Vec<_>>())?;
        let read = chain.iter().map(|_| Default::default()).collect();
        Ok(Past { chain, files, read })
    }

    fn review(&self, at: usize) -> &Review {
        let text = || self.files.get(at).and_then(|f| f.as_deref()).map(String::from_utf8_lossy);
        self.read[at].get_or_init(|| text().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default())
    }

    /// The commit that resolved the thread `id` as it is now, and the one that requested its fix: that made the thread, or
    /// opened it again last.
    fn resolution(&self, id: &str, now: &Resolution) -> (Option<&meta::Written>, Option<&meta::Written>) {
        let (mut resolved, mut requested) = (None, None);
        for (at, by) in self.chain.iter().enumerate() {
            match self.review(at).thread(id).map(|t| &t.resolved) {
                Some(Some(r)) if requested.is_none() && r == now => resolved = Some(by),
                Some(None) if resolved.is_some() => requested = Some(by),
                _ => break,
            }
        }
        (resolved, requested)
    }
}

/// The place in `past` of the commit that brought each comment of `review`: the oldest one that has it.
fn written_in(past: &Past, review: &Review) -> Vec<Option<usize>> {
    let mut from: Vec<Option<usize>> = vec![None; review.comments.len()];
    for at in 0..past.chain.len() {
        let then = past.review(at);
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
    from
}

/// The last verdict of everyone in the review of the metadata commit `record`. The commits before it say who wrote each
/// comment and what the branch was stacked on.
pub(crate) fn last_verdicts(git: &Git, record: &str) -> Result<Vec<LastVerdict>> {
    let review = read_at(git, record);
    if review.comments.is_empty() {
        return Ok(vec![]);
    }
    let past = Past::of(git, record)?;
    let (chain, from) = (&past.chain, written_in(&past, &review));
    let mut last: Vec<(String, usize, Reviewer)> = vec![];
    for i in review.ordered(|_| true) {
        let Some(by) = from[i].map(|at| &chain[at]) else { continue };
        let who = Reviewer::of(&review.comments[i].author, Some(by));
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

/// Open change request and the comments after it, for the branch as it is now. Without the threads that request a fix.
pub fn open_items(repo: &Repo, m: &BranchMeta) -> Vec<Comment> {
    read(&repo.git, &m.name).open_items(m, &head_of(repo, m)).to_vec()
}

pub fn changes_requested(repo: &Repo, m: &BranchMeta) -> bool {
    m.status == Status::Open && !read(&repo.git, &m.name).requests(&head_of(repo, m)).is_empty()
}

/// The threads of the review in the metadata commit `record` of `m`, as they are now: where their lines went, what blocks,
/// and what the pull request has of them.
pub fn threads_at(repo: &Repo, m: &BranchMeta, record: &str) -> Vec<ReviewThread> {
    let review = read_at(&repo.git, record);
    if review.threads.is_empty() {
        return vec![];
    }
    let mut seen = threads::Locator::new(repo, m);
    let open = m.status == Status::Open;
    let mut all: Vec<ReviewThread> =
        review.threads.iter().map(|t| ReviewThread::new(t, open, seen.locate(&t.anchor))).collect();
    crate::pr::describe(repo, m, record, &mut all);
    all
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

/// How often a change is tried again when somebody else changed the metadata meanwhile.
const TRIES: u32 = 10;

/// Change the review of a branch: fetch, let `f` change what is there now, push the metadata with compare-and-swap; once
/// more when somebody else was faster, so that nobody's words are lost. `f` returns the event for the branch's activity,
/// `None` when there is nothing to change.
fn edit<T>(
    repo: &Repo,
    name: &str,
    f: impl Fn(&mut BranchMeta, &mut Review) -> Result<(Option<&'static str>, T)>,
) -> Result<(BranchMeta, Review, T)> {
    let attempt = || {
        repo.fetch()?;
        let (mut m, old) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
        let head = head_of(repo, &m);
        m.head = head.clone();
        let mut r = read_at(&repo.git, &old);
        let (event, done) = f(&mut m, &mut r)?;
        let Some(event) = event else { return Ok((m, r, done)) };
        let record = toml::to_string(&r)?;
        repo.check_record(FILE, record.as_bytes(), event)?;
        let blob = repo.git.hash_blob(record.as_bytes())?;
        let new = meta::write_with(&repo.git, &m, &[old.clone(), head], event, &[(FILE.into(), blob)])?;
        repo.push(&[RefUpdate { src: Some(new), dst: meta_ref(name), expect: Some(old) }])?;
        Ok((m, r, done))
    };
    // the retries too are one publication
    let _publication = repo.publication();
    let mut n = 0;
    loop {
        match repo.holding(attempt) {
            Err(e) if e.slug == "remote_moved" && n + 1 < TRIES => n += 1,
            done => return done,
        }
        // not all at the same moment again
        let jitter = u64::from_str_radix(&rand_hex(4), 16).unwrap_or(0) % 40;
        std::thread::sleep(std::time::Duration::from_millis(u64::from(n) * 10 + jitter));
    }
}

fn not_open(m: &BranchMeta) -> Error {
    Error::new(USAGE, "not_open", format!("{} is {}", m.name, m.status.as_str()))
}

/// Add a review comment. A change request also takes back "ready".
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
    let (m, r, ()) = edit(repo, name, |m, r| {
        if verdict != Verdict::Comment && m.status != Status::Open {
            return Err(not_open(m));
        }
        r.comments.push(Comment {
            time: now(),
            author: repo.user(),
            verdict,
            head: m.head.clone(),
            text: text.to_string(),
        });
        if verdict == Verdict::RequestChanges {
            m.ready_head = None;
        }
        Ok((Some(verdict.event()), ()))
    })?;
    Ok((m, r))
}

// ---------- threads on lines ----------

/// `t-3f0c…`: random, so that two people who write at the same time never get the same one.
fn new_id(kind: &str) -> String {
    format!("{kind}-{}", rand_hex(12))
}

fn said(text: &str) -> Result<&str> {
    match text.trim() {
        "" => Err(Error::new(USAGE, "empty_comment", "the comment is empty")),
        t => Ok(t),
    }
}

fn find<'a>(r: &'a mut Review, name: &str, id: &str) -> Result<&'a mut Thread> {
    r.threads.iter_mut().find(|t| t.id == id).ok_or_else(|| {
        Error::new(USAGE, "unknown_thread", format!("no thread {id} in the review of {name}"))
            .next(format!("spruce review {name}"))
    })
}

/// Safe mode: `text` may become a reply in the thread `id`.
fn check_reply(repo: &Repo, name: &str, id: &str, text: &str) -> Result<()> {
    repo.safe_values("review", &[text], || {
        let _ = repo.fetch_soft();
        let r = read(&repo.git, name);
        let at = r.threads.iter().position(|t| t.id == id).unwrap_or_default();
        let replies = r.threads.get(at).map_or(0, |t| t.replies.len());
        Ok(vec![format!("{FILE}#thread[{at}].reply[{replies}].text")])
    })
}

/// Start a thread on lines of the branch's diff; its id. One that requests a fix takes back "ready".
pub fn start_thread(repo: &Repo, name: &str, new: &NewThread) -> Result<(BranchMeta, Review, String)> {
    let text = said(&new.text)?;
    repo.safe_values("review", &[text], || {
        let _ = repo.fetch_soft();
        Ok(vec![format!("{FILE}#thread[{}].text", read(&repo.git, name).threads.len())])
    })?;
    let id = new_id("t");
    edit(repo, name, |m, r| {
        if new.request_fix && m.status != Status::Open {
            return Err(not_open(m));
        }
        r.threads.push(Thread {
            id: id.clone(),
            author: repo.user(),
            time: now(),
            request_fix: new.request_fix,
            text: text.to_string(),
            anchor: threads::anchor(repo, m, new)?,
            ..Thread::default()
        });
        if new.request_fix {
            m.ready_head = None;
        }
        Ok((Some(if new.request_fix { "request a fix" } else { "comment on lines" }), id.clone()))
    })
}

/// Answer in a thread; the id of the reply.
pub fn reply(repo: &Repo, name: &str, id: &str, text: &str) -> Result<(BranchMeta, Review, String)> {
    let text = said(text)?;
    check_reply(repo, name, id, text)?;
    let new = new_id("r");
    edit(repo, name, |m, r| {
        find(r, &m.name, id)?.replies.push(Reply {
            id: new.clone(),
            author: repo.user(),
            time: now(),
            text: text.to_string(),
        });
        Ok((Some("reply in a thread"), new.clone()))
    })
}

/// Resolve a thread (`open`: reopen it), with `text` as a last reply. Whether anything changed: a thread that is so
/// already stays as it is. A reopened request for a fix takes back "ready".
pub fn resolve(
    repo: &Repo,
    name: &str,
    id: &str,
    text: Option<&str>,
    open: bool,
) -> Result<(BranchMeta, Review, bool)> {
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    if let Some(t) = text {
        check_reply(repo, name, id, t)?;
    }
    let new = new_id("r");
    edit(repo, name, |m, r| {
        let t = find(r, &m.name, id)?;
        let changes = t.resolved.is_some() == open;
        if let Some(text) = text {
            t.replies.push(Reply { id: new.clone(), author: repo.user(), time: now(), text: text.to_string() });
        }
        if changes {
            t.resolved = (!open).then(|| Resolution { author: repo.user(), time: now() });
            if t.is_open_fix() {
                m.ready_head = None;
            }
        }
        let event = if open { "reopen a thread" } else { "resolve a thread" };
        Ok(((changes || text.is_some()).then_some(event), changes))
    })
}

impl Repo {
    /// The threads on lines of a branch's diff, resolved ones too, in the order they were made (no fetch).
    pub fn review_threads(&self, name: &str) -> Result<Vec<ReviewThread>> {
        let (m, commit) = meta::read(&self.git, name)?.ok_or_else(|| meta::not_found(name))?;
        Ok(threads_at(self, &m, &commit))
    }

    /// One of [`Repo::review_threads`].
    pub fn review_thread(&self, name: &str, id: &str) -> Result<ReviewThread> {
        let all = self.review_threads(name)?;
        all.into_iter().find(|t| t.id == id).ok_or_else(|| {
            Error::new(USAGE, "unknown_thread", format!("no thread {id} in the review of {name}"))
                .next(format!("spruce review {name}"))
        })
    }

    fn thread_op(&self, name: &str, what: &str, f: impl FnOnce() -> Result<String>) -> Result<ReviewThread> {
        let args = vec![what.to_string(), name.to_string()];
        let id = self.op_noted("review", &args, f)?;
        self.review_thread(name, &id)
    }

    /// Start a thread on a line or a range of lines of the branch's diff.
    pub fn review_comment(&self, name: &str, new: &NewThread) -> Result<ReviewThread> {
        self.thread_op(name, "review_comment", || start_thread(self, name, new).map(|(.., id)| id))
    }

    /// Answer in the thread `id`.
    pub fn review_reply(&self, name: &str, id: &str, text: &str) -> Result<ReviewThread> {
        self.thread_op(name, "review_reply", || reply(self, name, id, text).map(|_| id.to_string()))
    }

    /// Resolve the thread `id`, with `text` as a last reply. A thread that is resolved already stays as it is.
    pub fn review_resolve(&self, name: &str, id: &str, text: Option<&str>) -> Result<ReviewThread> {
        self.thread_op(name, "review_resolve", || resolve(self, name, id, text, false).map(|_| id.to_string()))
    }

    /// Open the thread `id` again.
    pub fn review_reopen(&self, name: &str, id: &str, text: Option<&str>) -> Result<ReviewThread> {
        self.thread_op(name, "review_reopen", || resolve(self, name, id, text, true).map(|_| id.to_string()))
    }
}

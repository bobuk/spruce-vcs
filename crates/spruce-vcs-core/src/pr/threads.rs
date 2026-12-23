//! Threads on lines between `review.toml` and the pull request, both ways.
//!
//! What GitHub has comes in with a sync: a thread or a reply made there becomes one here with the id `gh-<comment id>`,
//! so that every clone gives it the same one. Its words stay in `pr.toml` alone. What was made here goes out after that,
//! each message with a mark that names it: a message whose answer from GitHub got lost is found by its mark at the next
//! sync, not sent again. `pr.toml` keeps which message is which (`[[thread]]`), and why one is not there.
//!
//! General review comments and everything of a branch without a pull request are never sent.

use super::data::{self, Discussion, LineComment, PrMessage, PrThread};
use super::sync::Fetched;
use super::{Gh, PrRef, PrSynced, Unsent};
use crate::error::{Error, NETWORK, Result};
use crate::meta::{self, BranchMeta};
use crate::redact::Redactor;
use crate::repo::Repo;
use crate::review::{self, Review};
use crate::threads::{self, Anchor, OnGithub, Reply, Resolution, ReviewThread, Side, Thread, ThreadOnGithub};
use crate::util::{now, ts_ms};
use serde_json::Value;
use std::cell::Cell;

const THREADS: &str = "query($owner:String!,$name:String!,$number:Int!,$after:String){repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(first:100,after:$after){pageInfo{hasNextPage endCursor} nodes{id isResolved resolvedBy{login} comments(first:1){nodes{databaseId}}}}}}}";
const RESOLVE: &str = "mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{id isResolved}}}";
const REOPEN: &str = "mutation($id:ID!){unresolveReviewThread(input:{threadId:$id}){thread{id isResolved}}}";

/// A thread as GraphQL has it: REST knows neither its id nor whether it is resolved.
pub(crate) struct Remote {
    node: String,
    resolved: bool,
    by: Option<String>,
    /// The id of its first comment.
    root: u64,
}

/// Every review thread of the pull request; `None`: GitHub did not say.
pub(crate) fn fetch(repo: &Repo, gh: &Gh, pr: &PrRef) -> Option<Vec<Remote>> {
    let (owner, name) = pr.repo.split_once('/')?;
    let number = pr.number.to_string();
    let mut found = vec![];
    let mut after: Option<String> = None;
    loop {
        let mut strings = vec![("owner", owner), ("name", name)];
        strings.extend(after.as_deref().map(|a| ("after", a)));
        let v = gh.graphql(&repo.root, &pr.host, THREADS, &strings, &[("number", number.as_str())]).ok()?;
        let page = &v["repository"]["pullRequest"]["reviewThreads"];
        for t in page["nodes"].as_array()? {
            let (Some(node), Some(root)) = (t["id"].as_str(), t["comments"]["nodes"][0]["databaseId"].as_u64()) else {
                continue;
            };
            found.push(Remote {
                node: node.to_string(),
                resolved: t["isResolved"].as_bool().unwrap_or_default(),
                by: t["resolvedBy"]["login"].as_str().map(String::from),
                root,
            });
        }
        let next = page["pageInfo"]["endCursor"].as_str().map(String::from);
        if page["pageInfo"]["hasNextPage"].as_bool() != Some(true) || next.is_none() || next == after {
            return Some(found);
        }
        after = next;
    }
}

// ---------- marks ----------

const MARK: &str = "<!-- spruce:";

fn mark(id: &str) -> String {
    format!("{MARK}{id} -->")
}

/// The id a message sent by spruce ends with.
fn marked(body: &str) -> Option<&str> {
    body.trim_end().strip_suffix(" -->")?.rsplit_once(MARK).map(|(_, id)| id).filter(|id| !id.contains(['\n', ' ']))
}

/// `body` as a person reads it.
pub(crate) fn unmarked(body: &str) -> String {
    match marked(body) {
        Some(id) => body.trim_end().trim_end_matches(&mark(id)).trim_end().to_string(),
        None => body.to_string(),
    }
}

/// What is sent for a message: its words, who wrote them (`gh` may be logged in as somebody else), and the mark.
fn body(red: &Redactor, id: &str, author: &str, text: &str, fix: bool) -> String {
    // a name is not a mention, and brings no markup
    let who: String = author.chars().filter(|c| !c.is_control() && !"@`<>&".contains(*c)).collect();
    let what = if fix { "requests a fix · " } else { "" };
    format!("{}\n\n<sub>{} · {what}spruce</sub>\n{}", red.redact(text), red.redact(who.trim()), mark(id))
}

fn same_words(body: &str, red: &Redactor, text: &str) -> bool {
    let plain = |s: &str| s.replace("\r\n", "\n");
    plain(body).contains(plain(&red.redact(text)).trim())
}

fn imported(id: &str) -> bool {
    id.starts_with("gh-")
}

// ---------- from GitHub ----------

fn anchor_of(repo: &Repo, m: &BranchMeta, c: &LineComment, raw: &Value) -> Option<Anchor> {
    let end = c.original_line.or(c.line)?;
    let side = Side::parse(&c.side).unwrap_or_default();
    let other_side = !c.start_side.is_empty() && c.start_side != c.side;
    // (GitHub lets a range begin on the other side; here it is its last line then)
    let start = c.original_start_line.or(c.start_line).filter(|s| !other_side && *s >= 1 && *s <= end).unwrap_or(end);
    let commit = if c.original_commit.is_empty() { c.commit.clone() } else { c.original_commit.clone() };
    let a = Anchor { commit, path: c.path.clone(), side, start_line: start, end_line: end, ..Anchor::default() };
    let mut a = threads::foreign(repo, m, a, raw["diff_hunk"].as_str().unwrap_or_default());
    // a secret of the diff is no more for the record than one of a comment
    let kept = |s: &String| repo.guard.as_ref().is_none_or(|g| g.passes(s));
    if !kept(&a.snippet) {
        a.snippet.clear();
    }
    a.before.retain(kept);
    a.after.retain(kept);
    Some(a)
}

fn message<'a>(d: &'a Discussion, comment: u64) -> Option<(&'a PrThread, &'a str)> {
    d.threads.iter().find_map(|t| {
        if t.comment == Some(comment) {
            return Some((t, t.id.as_str()));
        }
        t.messages.iter().find(|m| m.comment == Some(comment)).map(|m| (t, m.id.as_str()))
    })
}

fn link<'a>(d: &'a mut Discussion, id: &str) -> &'a mut PrThread {
    let at = d.threads.iter().position(|t| t.id == id).unwrap_or_else(|| {
        d.threads.push(PrThread { id: id.to_string(), ..PrThread::default() });
        d.threads.len() - 1
    });
    &mut d.threads[at]
}

fn link_reply(t: &mut PrThread, id: &str, comment: Option<u64>, unsent: Option<String>, head: Option<String>) {
    let new = PrMessage { id: id.to_string(), comment, unsent, unsent_head: head };
    match t.messages.iter_mut().find(|m| m.id == id) {
        Some(m) => *m = new,
        None => t.messages.push(new),
    }
}

fn sent(t: &PrThread, id: &str) -> bool {
    match t.id == id {
        true => t.comment.is_some(),
        false => t.messages.iter().any(|m| m.id == id && m.comment.is_some()),
    }
}

/// Bring what GitHub has into the review `r` of `m`, with `d` (which has the comments already) naming what is what.
/// Whether `r` changed.
pub(crate) fn import(
    repo: &Repo,
    m: &mut BranchMeta,
    d: &mut Discussion,
    r: &mut Review,
    f: &Fetched,
    red: &Redactor,
    n: &mut PrSynced,
) -> bool {
    let mut raw: Vec<(LineComment, &Value)> =
        f.line_comments.iter().filter_map(|v| Some((data::line_comment_of(v)?, v))).collect();
    raw.sort_by_key(|(c, _)| c.id);
    let before = r.threads.clone();
    for (c, v) in &raw {
        if message(d, c.id).is_some() {
            continue;
        }
        let root = c.thread(&d.line_comments);
        let ours = marked(&c.body);
        // the message with this mark is there already: what a second sync at the same time sent once more
        let again = |t: &PrThread, id: &str| {
            let first =
                if t.id == id { t.comment } else { t.messages.iter().find(|m| m.id == id).and_then(|m| m.comment) };
            d.line_comments.iter().any(|x| Some(x.id) == first && x.author == c.author)
        };
        let known = d.threads.iter().find(|t| t.comment == Some(root)).cloned();
        match known {
            None => {
                let mine = ours.and_then(|id| r.thread(id)).filter(|t| c.reply_to.is_none() && !imported(&t.id));
                if let Some(t) = mine.filter(|t| same_words(&c.body, red, &t.text)) {
                    let id = t.id.clone();
                    let found = d.threads.iter().find(|x| x.id == id).cloned().unwrap_or_default();
                    if found.comment.is_none() {
                        let l = link(d, &id);
                        (l.comment, l.unsent, l.unsent_head) = (Some(c.id), None, None);
                        continue;
                    }
                    if again(&found, &id) {
                        continue;
                    }
                }
                // a comment on a whole file has no lines: it stays a comment of the pull request
                let Some(anchor) = anchor_of(repo, m, c, v) else { continue };
                let id = format!("gh-{}", c.id);
                link(d, &id).comment = Some(root);
                if r.thread(&id).is_none() {
                    let author = format!("{}{}", review::SYNCED, c.author);
                    r.threads.push(Thread {
                        id: id.clone(),
                        author,
                        time: c.time.clone(),
                        anchor,
                        ..Thread::default()
                    });
                    n.threads += 1;
                }
                // the first comment was deleted there: this one starts the thread, the others answer that one
                if root != c.id {
                    link_reply(link(d, &id), &id, Some(c.id), None, None);
                }
            }
            Some(known) => {
                let Some(t) = r.threads.iter_mut().find(|t| t.id == known.id) else { continue };
                let mine = ours.and_then(|id| t.replies.iter().find(|x| x.id == id && !imported(id)));
                if let Some(x) = mine.filter(|x| same_words(&c.body, red, &x.text)) {
                    if !sent(&known, &x.id) {
                        link_reply(link(d, &known.id), &x.id, Some(c.id), None, None);
                        continue;
                    }
                    if again(&known, &x.id) {
                        continue;
                    }
                }
                let id = format!("gh-{}", c.id);
                link_reply(link(d, &known.id), &id, Some(c.id), None, None);
                if !t.replies.iter().any(|x| x.id == id) {
                    let author = format!("{}{}", review::SYNCED, c.author);
                    t.replies.push(Reply { id, author, time: c.time.clone(), text: String::new() });
                    t.replies.sort_by_key(|x| ts_ms(&x.time));
                }
            }
        }
    }
    for there in f.threads.iter().flatten() {
        let of = |t: &&mut PrThread| t.comment == Some(there.root) || t.id == format!("gh-{}", there.root);
        let Some(l) = d.threads.iter_mut().find(of) else { continue };
        l.node = Some(there.node.clone());
        // resolved or reopened there since the last sync; a state first seen says nothing about reopening
        let moved = l.resolved.map_or(there.resolved, |was| was != there.resolved);
        l.resolved = Some(there.resolved);
        let Some(t) = r.threads.iter_mut().find(|t| t.id == l.id) else { continue };
        if moved && t.resolved.is_some() != there.resolved {
            let who = there.by.as_deref().map_or("github".into(), |l| format!("{}{l}", review::SYNCED));
            t.resolved = there.resolved.then(|| Resolution { author: who, time: now() });
            if t.is_open_fix() {
                m.ready_head = None;
            }
        }
        if t.resolved.is_some() == there.resolved {
            l.resolution_unsent = None;
        }
    }
    r.threads != before
}

// ---------- to GitHub ----------

/// Why GitHub did not take something, on one line. `true`: it will not take it at this head of the pull request either.
fn refused(e: &Error, red: &Redactor) -> (String, bool) {
    let why = e.message.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    let last = why.contains("HTTP 422") || why.contains("Unprocessable");
    (crate::util::truncate(&red.redact(&why), 300), last)
}

/// `Err`: why it is not sent, and whether GitHub will refuse it at this head of the pull request every time.
type Sent<T> = std::result::Result<T, (String, bool)>;

struct Sender<'a> {
    repo: &'a Repo,
    gh: &'a Gh,
    pr: &'a PrRef,
    red: Redactor,
    /// The head of the pull request.
    head: String,
    /// Why nothing more is sent now: no network, no login.
    down: Option<String>,
    created: Vec<Value>,
}

impl Sender<'_> {
    /// Send a message: its comment on GitHub, or why it is not there and whether to try again at this head.
    fn post(&mut self, path: &str, fields: &[(&str, &str)], typed: &[(&str, &str)]) -> Sent<u64> {
        if let Some(why) = &self.down {
            return Err((why.clone(), false));
        }
        let path = format!("repos/{}/pulls/{}/comments{path}", self.pr.repo, self.pr.number);
        let made = self.gh.api_post_typed(&self.repo.root, &self.pr.host, &path, fields, typed);
        let no_id = || Error::new(crate::error::GENERAL, "gh_output", "GitHub's answer names no comment");
        match made.and_then(|v| v["id"].as_u64().map(|id| (id, v)).ok_or_else(no_id)) {
            Ok((id, v)) => {
                self.created.push(v);
                Ok(id)
            }
            Err(e) => Err(self.note(&e)),
        }
    }

    fn note(&mut self, e: &Error) -> (String, bool) {
        let (why, last) = refused(e, &self.red);
        if e.code() == NETWORK || e.slug == "gh_auth" || e.slug == "gh_missing" {
            self.down = Some(why.clone());
        }
        (why, last)
    }

    /// The message may leave this machine: safe mode asks the same as for the record that has it.
    fn allowed(&self, record: String, text: &str) -> Sent<()> {
        self.repo.safe_values("pull request", &[text], || Ok(vec![record])).map_err(|e| refused(&e, &self.red))
    }

    fn start(&mut self, at: usize, t: &Thread) -> Sent<u64> {
        self.allowed(format!("{}#thread[{at}].text", review::FILE), &t.text)?;
        let a = &t.anchor;
        let mut path = a.path.clone();
        if a.side == Side::Old {
            // GitHub names a renamed file by its new name on both sides
            let mut seen = threads::Locator::at(&self.repo.git, None);
            path = seen.counterpart(&a.base, &a.commit, &path, Side::Old).unwrap_or(path);
        }
        let text = body(&self.red, &t.id, &t.author, &t.text, t.request_fix);
        let side = if a.side == Side::Old { "LEFT" } else { "RIGHT" };
        let (start, end) = (a.start_line.to_string(), a.end_line.to_string());
        let mut fields = vec![("body", text.as_str()), ("commit_id", &a.commit), ("path", &path), ("side", side)];
        let mut typed = vec![("line", end.as_str())];
        if a.start_line != a.end_line {
            fields.push(("start_side", side));
            typed.push(("start_line", &start));
        }
        self.post("", &fields, &typed)
    }

    fn answer(&mut self, record: String, root: u64, x: &Reply) -> Sent<u64> {
        self.allowed(record, &x.text)?;
        let text = body(&self.red, &x.id, &x.author, &x.text, false);
        self.post(&format!("/{root}/replies"), &[("body", &text)], &[])
    }

    fn settle(&mut self, node: &str, resolved: bool) -> Sent<()> {
        if let Some(why) = &self.down {
            return Err((why.clone(), false));
        }
        let what = if resolved { RESOLVE } else { REOPEN };
        let done = self.gh.graphql(&self.repo.root, &self.pr.host, what, &[("id", node)], &[]);
        done.map(|_| ()).map_err(|e| self.note(&e))
    }
}

/// Send what GitHub does not have yet, after a sync brought what it has. What it does not take stays here with the
/// reason; that is not an error of the sync.
pub(crate) fn publish(repo: &Repo, gh: &Gh, branch: &str, n: &mut PrSynced) -> Result<()> {
    let (m, record) = meta::read(&repo.git, branch)?.ok_or_else(|| meta::not_found(branch))?;
    let (Some(pr), Some(mut d)) = (m.pr.clone(), super::discussion_at(repo, &record)) else { return Ok(()) };
    let r = review::read_at(&repo.git, &record);
    let was = d.threads.clone();
    let mut to = Sender {
        repo,
        gh,
        pr: &pr,
        red: Redactor::new(&repo.config.journal.redact_patterns)?,
        head: d.head_sha.clone(),
        down: None,
        created: vec![],
    };
    let head = to.head.clone();
    let at_head = |last: bool| last.then(|| head.clone());
    let settled = |unsent: &Option<String>, at: &Option<String>| unsent.is_some() && at.as_deref() == Some(&head);
    let mut started = false;
    for (at, t) in r.threads.iter().enumerate() {
        let l = link(&mut d, &t.id);
        if l.comment.is_none() && !imported(&t.id) && !settled(&l.unsent, &l.unsent_head) {
            match to.start(at, t) {
                Ok(id) => {
                    (l.comment, l.unsent, l.unsent_head) = (Some(id), None, None);
                    // so it is there until somebody resolves it
                    l.resolved = Some(false);
                    n.sent += 1;
                    started = true;
                }
                Err((why, last)) => (l.unsent, l.unsent_head) = (Some(why), at_head(last)),
            }
        }
        for (k, x) in t.replies.iter().enumerate().filter(|(_, x)| !imported(&x.id)) {
            let known = l.messages.iter().find(|m| m.id == x.id);
            if known.is_some_and(|m| m.comment.is_some() || settled(&m.unsent, &m.unsent_head)) {
                continue;
            }
            let done = match l.comment {
                Some(root) => to.answer(format!("{}#thread[{at}].reply[{k}].text", review::FILE), root, x),
                None => Err(("its thread is not on the pull request".to_string(), false)),
            };
            match done {
                Ok(id) => {
                    link_reply(l, &x.id, Some(id), None, None);
                    n.sent += 1;
                }
                Err((why, last)) => link_reply(l, &x.id, None, Some(why), at_head(last)),
            }
        }
    }
    let differs = |d: &Discussion, t: &Thread| {
        d.threads
            .iter()
            .any(|l| l.id == t.id && l.comment.is_some() && l.resolved.unwrap_or(false) != t.resolved.is_some())
    };
    // GitHub names the threads just started only when asked again
    if started && r.threads.iter().any(|t| differs(&d, t)) {
        for there in fetch(repo, gh, &pr).unwrap_or_default() {
            if let Some(l) = d.threads.iter_mut().find(|l| l.comment == Some(there.root)) {
                l.node = Some(there.node);
            }
        }
    }
    for t in r.threads.iter().filter(|t| t.resolved.is_some() || was.iter().any(|l| l.id == t.id)) {
        if !differs(&d, t) {
            link(&mut d, &t.id).resolution_unsent = None;
            continue;
        }
        let l = link(&mut d, &t.id);
        let want = t.resolved.is_some();
        let done = match l.node.clone() {
            Some(node) => to.settle(&node, want).map_err(|(why, _)| why),
            None => Err("GitHub did not name the thread".to_string()),
        };
        match done {
            Ok(()) => {
                (l.resolved, l.resolution_unsent) = (Some(want), None);
                n.sent += 1;
            }
            Err(why) => l.resolution_unsent = Some(why),
        }
    }
    if d.threads != was {
        keep(repo, branch, &d.threads, &to)?;
    }
    for l in &d.threads {
        let mut say = |message: &str, why: &Option<String>| {
            if let Some(reason) = why.clone() {
                n.unsent.push(Unsent { thread: l.id.clone(), message: message.to_string(), reason });
            }
        };
        say(&l.id, &l.unsent);
        for x in &l.messages {
            say(&x.id, &x.unsent);
        }
        say("resolution", &l.resolution_unsent);
    }
    Ok(())
}

/// Put what became of the messages in the record as it is by now.
fn keep(repo: &Repo, branch: &str, links: &[PrThread], to: &Sender) -> Result<()> {
    let nothing = Cell::new(false);
    meta::change_files(
        repo,
        branch,
        || Ok(()),
        |_| "pr sync: threads".into(),
        |_, _, carried| {
            let Some(mut d) =
                super::sync::read_blob(repo, carried, super::FILE).and_then(|t| toml::from_str::<Discussion>(&t).ok())
            else {
                nothing.set(true);
                return Ok(vec![]);
            };
            for l in links {
                let now = link(&mut d, &l.id);
                // another sync may have found or sent more of it meanwhile
                let mut new = l.clone();
                new.comment = new.comment.or(now.comment);
                new.node = new.node.or(now.node.take());
                for x in &now.messages {
                    match new.messages.iter_mut().find(|y| y.id == x.id) {
                        Some(y) if y.comment.is_none() && x.comment.is_some() => *y = x.clone(),
                        Some(_) => {}
                        None => new.messages.push(x.clone()),
                    }
                }
                if new.comment.is_some() {
                    (new.unsent, new.unsent_head) = (None, None);
                }
                *now = new;
            }
            for v in &to.created {
                if let Some(mut c) = data::line_comment_of(v)
                    && !d.line_comments.iter().any(|x| x.id == c.id)
                {
                    c.body = to.red.redact(&unmarked(&c.body));
                    d.line_comments.push(c);
                }
            }
            let text = toml::to_string(&d)?;
            repo.check_record(super::FILE, text.as_bytes(), "")?;
            Ok(vec![(super::FILE.to_string(), repo.write_blob(text.as_bytes())?)])
        },
    )
    .map(|_| ())
}

// ---------- for people ----------

/// Say of each thread what the pull request has of it, and fill in the words that are kept with the pull request.
pub(crate) fn describe(repo: &Repo, m: &BranchMeta, record: &str, all: &mut [ReviewThread]) {
    if m.pr.is_none() && !all.iter().any(|t| imported(&t.id)) {
        return;
    }
    let d = super::discussion_at(repo, record).unwrap_or_default();
    let said = |id: Option<u64>| id.and_then(|id| d.line_comments.iter().find(|c| c.id == id));
    let number = |id: &str| id.strip_prefix("gh-").and_then(|n| n.parse::<u64>().ok());
    let waits = |unsent: Option<String>, there: bool| match (unsent, there) {
        (_, true) => None,
        (None, _) => Some("not sent yet: spruce pr sync".to_string()),
        (why, _) => why,
    };
    for t in all {
        let l = d.threads.iter().find(|l| l.id == t.id).cloned().unwrap_or_default();
        let root = number(&t.id).or(l.comment);
        let c = said(root);
        if imported(&t.id) {
            t.text = c.map(|c| c.body.clone()).unwrap_or_default();
        }
        let differs = root.is_some() && l.resolved.is_some_and(|there| there != t.resolved.is_some());
        t.github = Some(ThreadOnGithub {
            thread_id: l.node,
            comment_id: root,
            url: c.map(|c| c.url.clone()).filter(|u| !u.is_empty()),
            resolved: l.resolved,
            unsent: waits(l.unsent, root.is_some()),
            resolution_unsent: l.resolution_unsent.or_else(|| waits(None, !differs)),
        });
        for x in &mut t.replies {
            let known = l.messages.iter().find(|y| y.id == x.id);
            let id = known.and_then(|y| y.comment).or(number(&x.id));
            let c = said(id);
            if imported(&x.id) {
                x.text = c.map(|c| c.body.clone()).unwrap_or_default();
            }
            x.github = Some(OnGithub {
                comment_id: id,
                url: c.map(|c| c.url.clone()).filter(|u| !u.is_empty()),
                unsent: waits(known.and_then(|y| y.unsent.clone()), id.is_some()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_name_a_message_and_are_not_shown() {
        let sent = body(&Redactor::off(), "t-1", "@ann <x>", "Rename\n\nit", true);
        assert_eq!(sent, "Rename\n\nit\n\n<sub>ann x · requests a fix · spruce</sub>\n<!-- spruce:t-1 -->");
        assert_eq!(marked(&sent), Some("t-1"));
        assert_eq!(marked(&format!("{sent}\r\n")), Some("t-1"));
        assert_eq!(unmarked(&sent), "Rename\n\nit\n\n<sub>ann x · requests a fix · spruce</sub>");
        assert_eq!(marked("I quote <!-- spruce:t-1 --> here"), None);
        assert_eq!(unmarked("plain "), "plain ");
        assert!(same_words(&sent.replace('\n', "\r\n"), &Redactor::off(), "Rename\n\nit"));
    }
}

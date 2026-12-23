//! `spruce review`: list the review of a branch, add a comment, a change request or an approval, and talk about lines of
//! its diff in threads.

use crate::error::{Error, Result, USAGE};
use crate::meta::{self, BranchMeta, Status};
use crate::output::Out;
use crate::repo::Repo;
use crate::review::{self, Comment, Review, Verdict};
use crate::threads::{self, NewThread, Point, ReviewThread, Side, Thread};
use crate::util::{one_line, short};
use serde_json::{Value, json};

fn comment_json(c: &Comment) -> Value {
    json!({ "time": c.time, "author": c.author, "verdict": c.verdict.as_str(), "head": c.head, "text": c.text })
}

fn comment_human(c: &Comment) -> String {
    let what = match c.verdict {
        Verdict::Comment => "commented",
        Verdict::RequestChanges => "requested changes",
        Verdict::Approve => "approved",
    };
    let mut s = format!("{} {} {what} at {}\n", c.time, c.author, short(&c.head));
    for l in c.text.trim().lines() {
        s.push_str(&format!("    {l}\n"));
    }
    s
}

/// A thread that requests a fix, as an item of the lists of change requests.
fn fix_json(t: &Thread) -> Value {
    json!({ "time": t.time, "author": t.author, "verdict": Verdict::RequestChanges.as_str(), "head": t.anchor.commit,
            "text": t.text, "thread": t.id })
}

/// What is requested of `m` and not done: the change request with the comments after it, then the threads that request a
/// fix. Empty exactly when [`review::changes_requested`] says no.
pub fn requested_json(r: &Review, m: &BranchMeta, head: &str) -> Vec<Value> {
    if m.status != Status::Open {
        return vec![];
    }
    let general = r.open_items(m, head).iter().map(comment_json);
    general.chain(r.requests(head).fixes.into_iter().map(fix_json)).collect()
}

/// Lines for `spruce status` when changes were requested.
pub fn status_lines(open: &[Comment]) -> String {
    let mut s = String::from("changes requested — address them, then `spruce finish`:\n");
    for c in open {
        for (i, l) in c.text.trim().lines().enumerate() {
            let who = if i == 0 { format!("{}: ", c.author) } else { " ".repeat(c.author.chars().count() + 2) };
            s.push_str(&format!("  > {who}{l}\n"));
        }
    }
    s
}

/// Lines for `spruce status` about the threads nobody resolved.
pub fn status_threads(open: &[ReviewThread]) -> String {
    let mut s = String::new();
    for (blocking, title) in
        [(true, "fixes requested — each blocks the landing until its thread is resolved:"), (false, "open threads:")]
    {
        let mut of = open.iter().filter(|t| t.blocking == blocking).peekable();
        if of.peek().is_some() {
            s.push_str(&format!("{title}\n"));
        }
        for t in of {
            let outdated = if t.outdated { " (outdated)" } else { "" };
            let replies = if t.replies.is_empty() { String::new() } else { format!(", {} replies", t.replies.len()) };
            s.push_str(&format!("  {} {}{outdated}{replies}\n", t.id, t.place()));
            let last = t.replies.last().map(|r| (&r.author, &r.text));
            for (who, text) in std::iter::once((&t.author, &t.text)).chain(last) {
                s.push_str(&format!("  > {who}: {}\n", one_line(text, 100)));
            }
        }
    }
    s
}

pub fn status_json(open: &[Comment]) -> Value {
    json!(open.iter().map(comment_json).collect::<Vec<_>>())
}

/// A thread for people: where, its lines, everything said, and what may be done about it.
pub fn thread_human(t: &ReviewThread) -> String {
    let mut what = vec![t.state.to_string()];
    if t.request_fix {
        what.push(if t.blocking { "fix requested, blocks the landing" } else { "fix requested" }.into());
    }
    if t.outdated {
        what.push(format!("outdated, made at {}", short(t.original.holder())));
    }
    let mut s = format!("thread {} on {} [{}]\n", t.id, t.place(), what.join("; "));
    if let Some(c) = &t.current
        && (&c.path, c.start_line) != (&t.original.path, t.original.start_line)
    {
        let a = &t.original;
        let was = threads::place(&a.path, a.side, a.start_line, a.end_line);
        s.push_str(&format!("  made on {was} at {}\n", short(a.holder())));
    }
    if !t.original.snippet.is_empty() {
        for (i, l) in t.original.snippet.split('\n').enumerate() {
            s.push_str(&format!("  {:>5} | {}\n", t.original.start_line + i as u64, l.trim_end_matches('\r')));
        }
    }
    let unsent = |why: &Option<String>| match why {
        Some(w) => format!("    (not on the pull request: {w})\n"),
        None => String::new(),
    };
    let mut say = |id: &str, time: &str, who: &str, text: &str, why: String| {
        s.push_str(&format!("  {time} {who} [{id}]\n"));
        for l in text.trim().lines() {
            s.push_str(&format!("    {l}\n"));
        }
        s.push_str(&why);
    };
    say(&t.id, &t.time, &t.author, &t.text, t.github.as_ref().map(|g| unsent(&g.unsent)).unwrap_or_default());
    for r in &t.replies {
        say(&r.id, &r.time, &r.author, &r.text, r.github.as_ref().map(|g| unsent(&g.unsent)).unwrap_or_default());
    }
    if let Some(r) = &t.resolved {
        s.push_str(&format!("  resolved by {} {}\n", r.author, r.time));
    }
    if let Some(w) = t.github.as_ref().and_then(|g| g.resolution_unsent.as_ref()) {
        s.push_str(&format!("  (its state is not on the pull request: {w})\n"));
    }
    s
}

/// What to do about lines: the options of `spruce review` beside the verdicts.
#[derive(Clone, Debug, Default)]
pub struct OnLines {
    /// Start a thread at `PATH:LINE` or `PATH:FIRST-LAST`.
    pub at: Option<String>,
    pub side: Side,
    pub request_fix: bool,
    /// Answer in this thread.
    pub reply: Option<String>,
    pub resolve: Option<String>,
    pub reopen: Option<String>,
    /// Show only this thread.
    pub thread: Option<String>,
}

/// `PATH:LINE` or `PATH:FIRST-LAST`.
fn selection(repo: &Repo, at: &str, side: Side) -> Result<(Point, Option<Point>)> {
    let bad = || {
        Error::new(USAGE, "invalid_range", format!("'{at}' is not PATH:LINE or PATH:FIRST-LAST"))
            .next("spruce review --at src/main.rs:10-12 --comment \"<text>\"")
    };
    let (path, lines) = at.rsplit_once(':').ok_or_else(bad)?;
    let (first, last) = lines.split_once('-').map_or((lines, None), |(a, b)| (a, Some(b)));
    let line = |s: &str| s.parse::<u64>().map_err(|_| bad());
    if path.is_empty() {
        return Err(bad());
    }
    // as a file from where the user is, else as spruce prints paths: from the root
    let from_here = repo.cwd != repo.root && repo.cwd.join(path).exists();
    let path = match from_here {
        true => crate::locks::rel(repo, &[path.to_string()]).remove(0),
        false => path.to_string(),
    };
    let mut parts: Vec<&str> = vec![];
    for p in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        match p {
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let path = parts.join("/");
    let point = |line| Point { path: path.clone(), side, line };
    Ok((point(line(first)?), last.map(line).transpose()?.map(point)))
}

fn thread_out(repo: &Repo, name: &str, human: String, t: ReviewThread) -> Result<Out> {
    let m = repo.branch(name)?;
    let requested = review::changes_requested(repo, &m);
    let next = match t.state {
        "open" => vec![
            format!("spruce review {name} --reply {} --comment \"<text>\"", t.id),
            format!("spruce review {name} --resolve {}", t.id),
        ],
        _ if requested => vec![format!("spruce review {name}")],
        _ => crate::policy::next_steps(repo, name),
    };
    let data = json!({ "branch": name, "status": m.status.as_str(), "changes_requested": requested, "thread": t });
    let out = crate::records::tell(repo, Out::new(human, data), "only this clone and its worktrees have the review");
    Ok(next.into_iter().fold(out, Out::next))
}

/// `spruce review` with an option about lines.
pub fn on_lines(repo: &Repo, branch: Option<String>, comment: Option<String>, o: OnLines) -> Result<Out> {
    let name = match branch {
        Some(b) => b,
        None => repo.require_branch()?,
    };
    let text = comment.as_deref();
    let words = |what: &str| {
        Error::new(USAGE, "empty_comment", format!("say {what} with --comment"))
            .next(format!("spruce review {name} --comment \"<text>\""))
    };
    let said = |what: &str| text.filter(|t| !t.trim().is_empty()).ok_or_else(|| words(what));
    if let Some(at) = &o.at {
        let (from, to) = selection(repo, at, o.side)?;
        let text = said("what about these lines")?.to_string();
        let t = repo.review_comment(&name, &NewThread { from, to, text, request_fix: o.request_fix, at: None })?;
        let human = match o.request_fix {
            true => format!("requested a fix at {} in thread {}; {name} is no longer ready", t.place(), t.id),
            false => format!("commented on {} in thread {}", t.place(), t.id),
        };
        return thread_out(repo, &name, human, t);
    }
    if let Some(id) = &o.reply {
        let t = repo.review_reply(&name, id, said("something")?)?;
        return thread_out(repo, &name, format!("replied in thread {id}"), t);
    }
    if let Some(id) = &o.resolve {
        let t = repo.review_resolve(&name, id, text)?;
        return thread_out(repo, &name, format!("thread {id} is resolved"), t);
    }
    if let Some(id) = &o.reopen {
        let t = repo.review_reopen(&name, id, text)?;
        return thread_out(repo, &name, format!("thread {id} is open again"), t);
    }
    let id = o.thread.unwrap_or_default();
    repo.fetch_to_read()?;
    let t = repo.review_thread(&name, &id)?;
    thread_out(repo, &name, thread_human(&t), t)
}

pub fn review(
    repo: &Repo,
    branch: Option<String>,
    comment: Option<String>,
    request_changes: bool,
    approve: bool,
) -> Result<Out> {
    let name = match branch {
        Some(b) => b,
        None => repo.require_branch()?,
    };
    let verdict = match (request_changes, approve) {
        (true, _) => Some(Verdict::RequestChanges),
        (_, true) => Some(Verdict::Approve),
        _ => comment.as_ref().map(|_| Verdict::Comment),
    };
    let Some(verdict) = verdict else { return list(repo, &name) };
    if verdict == Verdict::RequestChanges && comment.as_deref().is_none_or(|c| c.trim().is_empty()) {
        return Err(Error::new(USAGE, "empty_comment", "say what to change with --comment")
            .next(format!("spruce review {name} --request-changes --comment \"<what to change>\"")));
    }
    let (m, r) = review::add(repo, &name, verdict, comment.as_deref().unwrap_or(""))?;
    let human = match verdict {
        Verdict::Comment => format!("commented on {name}"),
        Verdict::RequestChanges => format!("requested changes on {name}; it is no longer ready"),
        Verdict::Approve => format!("approved {name}"),
    };
    let requested = review::changes_requested(repo, &m);
    let out = Out::new(
        human,
        json!({ "branch": name, "verdict": verdict.as_str(), "comments": r.comments.len(),
                "changes_requested": requested, "status": m.status.as_str() }),
    );
    let out = crate::records::tell(repo, out, "only this clone and its worktrees have the review");
    let next = match verdict {
        Verdict::Approve => crate::policy::next_steps(repo, &name),
        _ => vec![format!("spruce review {name}")],
    };
    Ok(next.into_iter().fold(out, Out::next))
}

fn list(repo: &Repo, name: &str) -> Result<Out> {
    repo.fetch_to_read()?;
    let (m, record) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
    let r = review::read_at(&repo.git, &record);
    let head = review::head_of(repo, &m);
    let open = requested_json(&r, &m, &head);
    let threads = review::threads_at(repo, &m, &record);
    let mut human = format!(
        "review of {name}: {}\n",
        if !open.is_empty() {
            "changes requested"
        } else if r.comments.is_empty() && threads.is_empty() {
            "no comments"
        } else {
            "no open change requests"
        }
    );
    for c in &r.comments {
        human.push('\n');
        human.push_str(&comment_human(c));
    }
    for t in &threads {
        human.push('\n');
        human.push_str(&thread_human(t));
    }
    let requested = !open.is_empty();
    let out = Out::new(
        human,
        json!({ "branch": name, "status": m.status.as_str(), "changes_requested": requested,
                "open": open, "comments": r.comments.iter().map(comment_json).collect::<Vec<_>>(),
                "threads": threads, "fetched_secs_ago": crate::fetched::secs_ago(repo, None) }),
    );
    let mut out = crate::records::tell(repo, out, "reviews made in other clones are not seen here");
    if requested && repo.current_branch().as_deref() == Some(name) {
        out = out.next("spruce commit").next("spruce finish");
    } else {
        out = out.next(format!("spruce review {name} --comment \"<text>\""));
    }
    if threads.iter().any(|t| t.state == "open") {
        out = out
            .next(format!("spruce review {name} --reply <id> --comment \"<text>\""))
            .next(format!("spruce review {name} --resolve <id>"));
    }
    Ok(out)
}

//! `spruce review`: list review comments of a branch, or add one (comment, change request, approval).

use crate::error::{Error, Result, USAGE};
use crate::meta;
use crate::output::Out;
use crate::repo::Repo;
use crate::review::{self, Comment, Verdict};
use crate::util::short;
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

pub fn status_json(open: &[Comment]) -> Value {
    json!(open.iter().map(comment_json).collect::<Vec<_>>())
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
    let out = Out::new(
        human,
        json!({ "branch": name, "verdict": verdict.as_str(), "comments": r.comments.len(),
                "changes_requested": verdict == Verdict::RequestChanges, "status": m.status.as_str() }),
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
    let (m, _) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
    let r = review::read(&repo.git, name);
    let head = review::head_of(repo, &m);
    let open = r.open_items(&m, &head);
    let mut human = format!(
        "review of {name}: {}\n",
        if !open.is_empty() {
            "changes requested"
        } else if r.comments.is_empty() {
            "no comments"
        } else {
            "no open change requests"
        }
    );
    for c in &r.comments {
        human.push('\n');
        human.push_str(&comment_human(c));
    }
    let out = Out::new(
        human,
        json!({ "branch": name, "status": m.status.as_str(), "changes_requested": !open.is_empty(),
                "open": status_json(open), "comments": r.comments.iter().map(comment_json).collect::<Vec<_>>(),
                "fetched_secs_ago": crate::fetched::secs_ago(repo, None) }),
    );
    let out = crate::records::tell(repo, out, "reviews made in other clones are not seen here");
    Ok(if !open.is_empty() && repo.current_branch().as_deref() == Some(name) {
        out.next("spruce commit").next("spruce finish")
    } else {
        out.next(format!("spruce review {name} --comment \"<text>\""))
    })
}

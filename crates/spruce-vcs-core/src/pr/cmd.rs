//! The `spruce pr` commands: what they print and their JSON.

use super::{Discussion, Gh, OpenPr, PrRef, PrSynced, discussion_at};
use crate::error::{Error, Result, USAGE};
use crate::meta::{self, Status};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{one_line, short};
use serde_json::{Value, json};
use std::path::Path;

fn task_or_current(repo: &Repo, branch: Option<String>) -> Result<String> {
    match branch {
        Some(b) => Ok(b),
        None => repo.require_branch(),
    }
}

fn synced_human(s: &PrSynced) -> String {
    let mut parts = vec![];
    let mut add = |n: usize, what: &str| {
        if n > 0 {
            parts.push(format!("{n} {what}"));
        }
    };
    add(s.comments, "comment(s)");
    add(s.reviews, "review(s)");
    add(s.line_comments, "line comment(s)");
    add(s.threads, "thread(s) on lines");
    add(s.events, "event(s)");
    add(s.checks, "check(s)");
    add(s.commits, "commit(s)");
    add(s.files, "file(s)");
    let new = if parts.is_empty() { "nothing new".to_string() } else { format!("new: {}", parts.join(", ")) };
    let skipped = match s.files_skipped {
        0 => String::new(),
        n => format!("; {n} attachment(s) kept as links only"),
    };
    let sent = if s.sent > 0 { format!("; sent {} message(s) and resolution(s)", s.sent) } else { String::new() };
    let asked = if s.changes_requested { "; changes requested" } else { "" };
    let mut human = format!("{} {} ({}): {new}{skipped}{sent}{asked}", s.branch, s.pr.key(), s.state.as_str());
    human.push_str(&super::close::lines(&s.pr_completion));
    for u in &s.unsent {
        human.push_str(&format!("\n  not sent: {} of thread {}: {}", u.message, u.thread, u.reason));
    }
    human
}

pub fn adopt_cmd(repo: &Repo, gh: &Gh, number: u64, remote: Option<String>, name: Option<String>) -> Result<Out> {
    let t = repo.pr_adopt(gh, number, remote.as_deref(), name.as_deref())?;
    Ok(Out::new(
        format!("adopted {} as {} at {}", t.pr.url, t.branch, short(&t.head)),
        json!({ "branch": t.branch, "head": t.head, "pr": t.pr }),
    )
    .next(format!("spruce switch {}", t.branch))
    .next(format!("spruce pr show {}", t.branch)))
}

pub fn open_cmd(repo: &Repo, gh: &Gh, branch: Option<String>, o: &OpenPr) -> Result<Out> {
    let b = task_or_current(repo, branch)?;
    let pr = repo.pr_open(gh, &b, o)?;
    let via = match pr.remote.as_deref() {
        Some(r) if r != repo.remote => format!(" (pushed to {r})"),
        _ => String::new(),
    };
    Ok(Out::new(format!("opened {} for {b}{via}", pr.url), json!({ "branch": b, "pr": pr }))
        .next(format!("spruce pr sync {b}")))
}

pub fn sync_cmd(repo: &Repo, gh: &Gh, branch: Option<String>) -> Result<Out> {
    let b = task_or_current(repo, branch)?;
    let s = repo.pr_sync(gh, &b)?;
    let out = Out::new(synced_human(&s), json!({ "branch": b, "synced": s }));
    Ok(out.next(format!("spruce pr show {b}")))
}

pub fn reply_cmd(repo: &Repo, gh: &Gh, branch: Option<String>, to: Option<u64>, body: &str) -> Result<Out> {
    let b = task_or_current(repo, branch)?;
    let url = repo.pr_reply(gh, &b, to, body)?;
    Ok(Out::new(format!("replied: {url}"), json!({ "branch": b, "url": url, "to": to })))
}

pub fn attach_cmd(repo: &Repo, gh: &Gh, commit: &str, pr: &str) -> Result<Out> {
    let t = repo.pr_attach(gh, commit, pr)?;
    Ok(Out::new(
        format!("kept {} for {} in task {}", t.pr.url, short(&t.head), t.branch),
        json!({ "branch": t.branch, "commit": t.head, "pr": t.pr }),
    )
    .next(format!("spruce pr show {}", t.branch)))
}

/// The task a `pr show` target names: a task, else the task that landed a commit.
fn resolve(repo: &Repo, target: Option<String>) -> Result<String> {
    let t = match target {
        None => return repo.require_branch(),
        Some(t) => t,
    };
    if repo.git.rev(&meta::meta_ref(&t)).is_some() {
        return Ok(t);
    }
    let sha = repo
        .git
        .rev(&format!("{t}^{{commit}}"))
        .ok_or_else(|| Error::new(USAGE, "unknown_target", format!("no task or commit '{t}'")))?;
    let metas: Vec<_> = meta::list(&repo.git)?.into_iter().map(|(m, _)| m).collect();
    if let Some(m) = metas.iter().find(|m| m.merged_as.as_deref() == Some(&sha)) {
        return Ok(m.name.clone());
    }
    let b = repo.git.run(&["log", "-1", "--format=%(trailers:key=Spruce-Branch,valueonly,separator=)", &sha])?;
    let b = b.trim();
    if !b.is_empty() && metas.iter().any(|m| m.name == b) {
        return Ok(b.to_string());
    }
    Err(Error::new(USAGE, "no_pr", format!("{} was not landed by a task with a PR", short(&sha)))
        .next(format!("spruce pr attach {t} <number>")))
}

/// Every item of the discussion as one list, in time order.
pub fn timeline(d: &Discussion) -> Vec<Value> {
    let mut items: Vec<Value> = vec![json!({ "type": "body", "time": d.created, "author": d.author, "text": d.body })];
    items.extend(d.comments.iter().map(
        |c| json!({ "type": "comment", "id": c.id, "time": c.time, "author": c.author, "text": c.body, "url": c.url }),
    ));
    items.extend(d.reviews.iter().map(|r| {
        json!({ "type": "review", "id": r.id, "time": r.time, "author": r.author, "state": r.state, "text": r.body,
                "commit": r.commit, "url": r.url })
    }));
    items.extend(d.line_comments.iter().map(|c| {
        json!({ "type": "line_comment", "id": c.id, "time": c.time, "author": c.author, "text": c.body,
                "path": c.path, "line": c.line.or(c.original_line), "start_line": c.start_line.or(c.original_start_line),
                "side": c.side, "commit": c.commit,
                "reply_to": c.reply_to, "url": c.url })
    }));
    items.extend(d.events.iter().map(|e| {
        json!({ "type": "event", "id": e.id, "time": e.time, "author": e.actor, "event": e.kind, "detail": e.detail })
    }));
    items.extend(d.checks.iter().map(|c| {
        json!({ "type": "check", "id": c.id, "time": c.time, "name": c.name, "status": c.status,
                "conclusion": c.conclusion, "commit": c.commit, "url": c.url })
    }));
    items.sort_by(|a, b| a["time"].as_str().unwrap_or("").cmp(b["time"].as_str().unwrap_or("")));
    items
}

fn indent(text: &str) -> String {
    text.trim().lines().map(|l| if l.trim().is_empty() { "\n".to_string() } else { format!("    {l}\n") }).collect()
}

fn human_item(i: &Value) -> String {
    let when = i["time"].as_str().unwrap_or("").get(..16).unwrap_or("").replace('T', " ");
    let who = i["author"].as_str().unwrap_or("");
    let text = i["text"].as_str().unwrap_or("");
    match i["type"].as_str().unwrap_or("") {
        "body" => format!("{when} @{who} opened it\n{}", indent(text)),
        "comment" => format!("{when} @{who} commented [{}]\n{}", i["id"], indent(text)),
        "review" => {
            format!("{when} @{who} review: {} [{}]\n{}", i["state"].as_str().unwrap_or(""), i["id"], indent(text))
        }
        "line_comment" => format!(
            "{when} @{who} on {}:{}{} [{}]\n{}",
            i["path"].as_str().unwrap_or(""),
            i["line"],
            i["reply_to"].as_u64().map(|r| format!(" (reply to {r})")).unwrap_or_default(),
            i["id"],
            indent(text)
        ),
        "event" => {
            format!("{when} @{who} {} {}\n", i["event"].as_str().unwrap_or(""), i["detail"].as_str().unwrap_or(""))
        }
        "check" => format!(
            "{when} check {}: {} {}\n",
            i["name"].as_str().unwrap_or(""),
            i["status"].as_str().unwrap_or(""),
            i["conclusion"].as_str().unwrap_or("")
        ),
        _ => String::new(),
    }
}

/// Write the fetched attachments of meta commit `commit` into `dir`: their paths there.
fn extract(repo: &Repo, commit: &str, d: &Discussion, dir: &Path) -> Result<Vec<Value>> {
    std::fs::create_dir_all(dir)?;
    let fetched: Vec<_> = d.files.iter().filter(|a| a.fetched && a.path.is_some()).collect();
    let specs: Vec<String> = fetched.iter().map(|a| format!("{commit}:{}", a.path.as_deref().unwrap_or(""))).collect();
    let blobs = repo.git.read_many(&specs)?;
    let mut out = vec![];
    for (a, b) in fetched.iter().zip(blobs) {
        let Some(b) = b else { continue };
        let name = a.path.as_deref().unwrap_or("").trim_start_matches(super::FILE_PREFIX).to_string();
        let p = dir.join(&name);
        std::fs::write(&p, b)?;
        out.push(json!({ "url": a.url, "file": p }));
    }
    Ok(out)
}

pub fn show_cmd(repo: &Repo, target: Option<String>, files: Option<&Path>) -> Result<Out> {
    repo.fetch_to_read()?;
    let b = resolve(repo, target)?;
    let (m, commit) = meta::read(&repo.git, &b)?.ok_or_else(|| meta::not_found(&b))?;
    let pr = m.pr.clone().ok_or_else(|| super::sync::no_pr(&b))?;
    let ago = crate::fetched::secs_ago(repo, None);
    let Some(d) = discussion_at(repo, &commit) else {
        return Ok(Out::new(
            format!("{b}: {} (not synced yet)", pr.url),
            json!({ "branch": b, "pr": pr, "discussion": null, "fetched_secs_ago": ago }),
        )
        .next(format!("spruce pr sync {b}")));
    };
    let items = timeline(&d);
    let threads = crate::review::threads_at(repo, &m, &commit);
    let requested = crate::review::changes_requested(repo, &m);
    let mut human = format!("{} {} — {}\n{}\n\n", pr.key(), d.state.as_str(), d.title, pr.url);
    if requested {
        human.push_str(&format!("changes requested: spruce review {b}\n\n"));
    }
    for i in &items {
        human.push_str(&human_item(i));
    }
    for t in &threads {
        human.push('\n');
        human.push_str(&crate::ops::review::thread_human(t));
    }
    if !d.files.is_empty() {
        human.push_str("\nattachments:\n");
        for a in &d.files {
            let how = match (&a.path, &a.reason) {
                (Some(p), _) if a.fetched => p.clone(),
                (_, r) => format!("not kept ({})", r.as_deref().unwrap_or("unknown")),
            };
            human.push_str(&format!("  {}  {how}\n", a.url));
        }
    }
    let extracted = match files {
        Some(dir) => {
            let e = extract(repo, &commit, &d, dir)?;
            human.push_str(&format!("\n{} file(s) written to {}\n", e.len(), dir.display()));
            Some(e)
        }
        None => None,
    };
    let mut out = Out::new(
        human,
        json!({ "branch": b, "pr": pr, "state": d.state.as_str(), "title": d.title, "timeline": items,
                "changes_requested": requested, "threads": threads, "discussion": d, "extracted": extracted, "fetched_secs_ago": ago }),
    );
    if files.is_none() && d.files.iter().any(|a| a.fetched) {
        out = out.next(format!("spruce pr show {b} --files <dir>"));
    }
    Ok(out.next(format!("spruce pr reply {b} --body \"<text>\"")))
}

/// Open tasks with a PR, with its state as last synced.
pub fn list_cmd(repo: &Repo) -> Result<Out> {
    repo.fetch_to_read()?;
    let mut rows = vec![];
    let mut human = String::new();
    for (m, commit) in meta::list(&repo.git)? {
        let (Some(pr), Status::Open) = (&m.pr, m.status) else { continue };
        let d = discussion_at(repo, &commit);
        let state = d.as_ref().map(|d| d.state.as_str()).unwrap_or("not synced");
        let requested = crate::review::changes_requested(repo, &m);
        human.push_str(&format!(
            "{:<32} {:<24} {:<10}{} {}\n",
            m.name,
            pr.key(),
            state,
            if requested { " changes requested" } else { "" },
            one_line(&m.description, 60)
        ));
        rows.push(row(&m.name, pr, state, requested, d.as_ref()));
    }
    if rows.is_empty() {
        human = "no open tasks with a pull request".into();
    }
    Ok(Out::new(human, json!({ "tasks": rows, "fetched_secs_ago": crate::fetched::secs_ago(repo, None) })))
}

fn row(name: &str, pr: &PrRef, state: &str, requested: bool, d: Option<&Discussion>) -> Value {
    json!({ "branch": name, "pr": pr, "state": state, "changes_requested": requested,
            "comments": d.map(|d| d.comments.len() + d.line_comments.len()).unwrap_or(0),
            "synced": d.map(|d| d.synced.clone()) })
}

//! Marks (deploy pointers) in the viewer: `/marks`, `/mark/<name>`, and the badges on commits a mark points to.
//! Read-only: marks are moved with `spruce mark`, never from the web.

use super::html::{ago, enc, esc, pill};
use super::pages::{Page, card, layout, rows_or_empty};
use spruce_vcs_core::marks::{self, Event, Mark};
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::util::{one_line, short};
use std::collections::HashMap;

/// Names of the marks pointing at each commit (sorted by name).
pub type ByTarget = HashMap<String, Vec<Mark>>;

pub fn by_target(repo: &Repo) -> ByTarget {
    let mut out = ByTarget::new();
    for (m, _) in marks::list(repo).unwrap_or_default() {
        out.entry(m.target.clone()).or_default().push(m);
    }
    out
}

fn badge_title(m: &Mark) -> String {
    let mut t = format!("mark {} points here", m.name);
    if m.paused {
        t.push_str(" (paused");
        if let Some(r) = &m.paused_reason {
            t.push_str(&format!(": {r}"));
        }
        t.push(')');
    }
    t
}

fn badge_class(m: &Mark) -> &'static str {
    if m.paused { "mark-badge paused" } else { "mark-badge" }
}

/// Badges for the marks at a commit, as plain spans (for rows that are links themselves).
pub fn badges(by: &ByTarget, sha: &str) -> String {
    by.get(sha)
        .map(|ms| {
            ms.iter()
                .map(|m| {
                    format!(
                        "<span class=\"{}\" title=\"{}\">{}</span>",
                        badge_class(m),
                        esc(&badge_title(m)),
                        esc(&m.name)
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Badges linking to each mark's page.
pub fn badge_links(by: &ByTarget, sha: &str) -> String {
    by.get(sha)
        .map(|ms| {
            ms.iter()
                .map(|m| {
                    format!(
                        "<a class=\"{}\" href=\"/mark/{}\" title=\"{}\">{}</a>",
                        badge_class(m),
                        enc(&m.name),
                        esc(&badge_title(m)),
                        esc(&m.name)
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn commit_link(sha: &str) -> String {
    format!("<a href=\"/commit/{}\"><code>{}</code></a>", esc(sha), esc(short(sha)))
}

/// "at main" or "N behind main", linked to a history long enough to show the target.
fn behind_link(repo: &Repo, n: usize) -> String {
    if n == 0 {
        return format!("<span>at {}</span>", esc(&repo.main));
    }
    format!("<a href=\"/history?n={}\">{n} behind {}</a>", (n + 10).max(60), esc(&repo.main))
}

fn paused_pill(m: &Mark) -> String {
    if !m.paused {
        return String::new();
    }
    let text = match &m.paused_reason {
        Some(r) => format!("paused: {}", one_line(r, 60)),
        None => "paused".into(),
    };
    pill("warn", &text)
}

fn who(author: &str) -> &str {
    author.split(" <").next().unwrap_or(author)
}

fn mark_row(repo: &Repo, m: &Mark) -> String {
    let n = marks::behind(repo, &m.target);
    let title = marks::title(repo, &m.target);
    format!(
        "<div class=\"row\"><div class=\"title\"><a href=\"/mark/{}\">{}</a></div>\
         <div class=\"sub\">{}<span>{}</span>{}{}</div><div class=\"side\">{}{}</div></div>",
        enc(&m.name),
        esc(&m.name),
        commit_link(&m.target),
        esc(&one_line(&title, 80)),
        behind_link(repo, n),
        if m.paths.is_empty() { String::new() } else { format!("<span>{}</span>", esc(&m.paths.join(", "))) },
        paused_pill(m),
        if n == 0 { pill("ready", "at main") } else { pill("plain", &format!("{n} behind")) }
    )
}

/// `/marks`: every mark with its target, how far behind main, and whether it is paused.
pub fn list_page(repo: &Repo) -> Page {
    let ms = marks::list(repo)?;
    let rows: Vec<String> = ms.iter().map(|(m, _)| mark_row(repo, m)).collect();
    let paused = ms.iter().filter(|(m, _)| m.paused).count();
    let body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/history\">History</a> / marks</div><h1>Marks</h1>\
         <div class=\"line\"><span>{} mark(s){}</span><span>named pointers to commits of {}, for deploys; moved \
         with <code>spruce mark</code></span></div></div>{}",
        ms.len(),
        if paused == 0 { String::new() } else { format!(", {paused} paused") },
        esc(&repo.main),
        card(
            "Marks",
            None,
            if rows.is_empty() {
                format!(
                    "<div class=\"empty\">No marks. <code>spruce mark create prod</code> puts one at the head of {}.</div>",
                    esc(&repo.main)
                )
            } else {
                rows_or_empty(rows, "")
            }
        )
    );
    layout(repo, "History", "marks", body)
}

/// The commits a move or rollback went from and to (`move <old>..<new>`, `rollback <old>..<new>: reason`).
fn from_to(e: &Event) -> Option<(&str, &str)> {
    let range = e.message.split_whitespace().nth(1)?;
    let (from, to) = range.split_once("..")?;
    Some((from, to.split(':').next().unwrap_or(to)))
}

fn kind_pill(kind: &str) -> String {
    let cls = match kind {
        "create" | "resume" => "ready",
        "rollback" | "pause" => "warn",
        "log" => "open",
        _ => "plain",
    };
    pill(cls, kind)
}

fn event_row(e: &Event) -> String {
    let what = match (e.kind.as_str(), from_to(e)) {
        ("move" | "rollback", Some((from, to))) => format!("{} → {}", commit_link(from), commit_link(to)),
        ("create", _) => format!("at {}", commit_link(&e.target)),
        ("pause", _) => "paused".into(),
        ("resume", _) => "resumed".into(),
        ("log", _) if e.text.is_some() => String::new(),
        _ => esc(&one_line(&e.message, 100)),
    };
    let text = e.text.as_deref().map(|t| format!("<div class=\"mark-text\">{}</div>", esc(t))).unwrap_or_default();
    // a log entry has only its text: that is the row's title
    let what = if what.is_empty() { String::new() } else { format!("<div class=\"title\">{what}</div>") };
    format!(
        "<div class=\"row\">{what}{text}<div class=\"sub\">{}<span>{}</span>\
         <span>target {}</span></div><div class=\"side\">{}</div></div>",
        ago(&e.time),
        esc(who(&e.author)),
        commit_link(&e.target),
        kind_pill(&e.kind)
    )
}

/// `/mark/<name>`: the mark's state and its whole history, newest first (log entries included).
pub fn page(repo: &Repo, name: &str) -> Page {
    let Some((m, _)) = marks::read(repo, name)? else { return Ok(None) };
    let m = Mark { name: name.to_string(), ..m };
    let evs = marks::events(repo, name)?;
    let n = marks::behind(repo, &m.target);
    let title = marks::title(repo, &m.target);
    let mut line = format!(
        "<span>target {}</span><span>{}</span>{}",
        commit_link(&m.target),
        esc(&one_line(&title, 80)),
        behind_link(repo, n)
    );
    if !m.paths.is_empty() {
        line.push_str(&format!("<span>paths <code>{}</code></span>", esc(&m.paths.join(" "))));
    }
    line.push_str(&format!("<span>created by {} {}</span>", esc(who(&m.author)), ago(&m.created)));
    let mut body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/history\">History</a> / <a href=\"/marks\">marks</a> / \
         {}</div><h1>{}{}</h1><div class=\"line\">{line}</div></div><div class=\"stack\">",
        esc(name),
        esc(name),
        if m.paused { format!(" {}", paused_pill(&m)) } else { String::new() }
    );
    if m.paused {
        body.push_str(&format!(
            "<div class=\"hint warn\"><span>Paused{}: it does not move forward until resumed</span>\
             <code>spruce mark resume {}</code></div>",
            m.paused_reason.as_deref().map(|r| format!(": {}", esc(r))).unwrap_or_default(),
            esc(name)
        ));
    }
    let rows: Vec<String> = evs.iter().map(event_row).collect();
    body.push_str(&card(&format!("Events · {}", evs.len()), None, rows_or_empty(rows, "No events.")));
    body.push_str("</div>");
    layout(repo, "History", name, body)
}

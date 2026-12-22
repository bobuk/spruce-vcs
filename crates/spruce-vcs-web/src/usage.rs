//! Token usage and estimated cost in the viewer: overview (last 7 days), session, branch and `/usage`.

use super::html::{enc, esc, page, qparam};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal::Event;
use spruce_vcs_core::journal_store::short_id;
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::usage::{self, Entry, Group, fmt_cost, fmt_tokens};

const WEEK_MS: i64 = 7 * 86_400_000;

fn cost_cell(g: &Group) -> String {
    if g.unpriced > 0 && g.cost == 0.0 { "<span class=\"faint\">no price</span>".into() } else { fmt_cost(g.cost) }
}

fn group_table(head: &str, groups: &[Group], limit: usize, link: impl Fn(&str) -> Option<String>) -> String {
    let rows: String = groups
        .iter()
        .take(limit)
        .map(|g| {
            let label = if head == "session" { short_id(&g.key) } else { &g.key };
            let key = match link(&g.key) {
                Some(href) => format!("<a href=\"{href}\"><code>{}</code></a>", esc(label)),
                None => format!("<code>{}</code>", esc(label)),
            };
            let t = &g.tokens;
            format!(
                "<tr><td>{key}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
                 <td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
                fmt_tokens(t.input),
                fmt_tokens(t.output),
                fmt_tokens(t.cache_write + t.cache_write_1h),
                fmt_tokens(t.cache_read),
                t.requests,
                cost_cell(g)
            )
        })
        .collect();
    format!(
        "<div class=\"table-scroll\"><table class=\"list usage\"><tr><th>{}</th><th>input</th><th>output</th><th>cache write</th>\
         <th>cache read</th><th>requests</th><th>est. cost</th></tr>{rows}</table></div>",
        esc(head)
    )
}

fn summary(rep: &usage::Report) -> String {
    let t = &rep.total.tokens;
    let mut s = format!(
        "<div class=\"stats\"><div class=\"stat\"><b>{}</b><span>tokens</span></div>\
         <div class=\"stat\"><b>{}</b><span>estimated cost</span></div>\
         <div class=\"stat\"><b>{}</b><span>output tokens</span></div>\
         <div class=\"stat\"><b>{}</b><span>requests</span></div></div>",
        fmt_tokens(t.total()),
        cost_cell(&rep.total),
        fmt_tokens(t.output),
        t.requests
    );
    let mut note =
        "Cost is an estimate from list prices (override with <code>[pricing.\"&lt;model&gt;\"]</code>)".to_string();
    if !rep.unpriced_models.is_empty() {
        note.push_str(&format!("; no price for {}", esc(&rep.unpriced_models.join(", "))));
    }
    s.push_str(&format!("<div class=\"note\">{note}.</div>"));
    s
}

fn branch_link(b: &str) -> Option<String> {
    (b != usage::NO_BRANCH).then(|| format!("/branch/{}", enc(b)))
}

fn session_link(s: &str) -> Option<String> {
    Some(format!("/journal/{}", enc(s)))
}

fn card(title: &str, link: Option<(&str, &str)>, inner: String) -> String {
    let link = link.map(|(href, label)| format!("<a href=\"{href}\">{}</a>", esc(label))).unwrap_or_default();
    format!("<section class=\"card\"><h2>{}{link}</h2>{inner}</section>", esc(title))
}

/// Overview: the last 7 days, by model and branch. Empty when nothing was recorded.
pub fn overview_card(repo: &Repo) -> String {
    let since = chrono::Utc::now().timestamp_millis() - WEEK_MS;
    let es = usage::entries(repo, None, Some(since)).unwrap_or_default();
    if es.is_empty() {
        return String::new();
    }
    let rep = usage::report(crate::pricing(), &es);
    // the narrow column gets the totals and models; branches and sessions are on the details page
    let inner = summary(&rep) + &group_table("model", &rep.by_model, 6, |_| None);
    card("Usage · last 7 days", Some(("/usage?since=7d", "details")), inner)
}

/// Session page: what the session spent, by model and branch.
pub fn session_card(session: &str, evs: &[(String, Event)]) -> String {
    let es = usage::session_entries(session, evs);
    if es.is_empty() {
        return String::new();
    }
    let rep = usage::report(crate::pricing(), &es);
    let mut inner = summary(&rep) + &group_table("model", &rep.by_model, 20, |_| None);
    if rep.by_branch.len() > 1 {
        inner.push_str(&group_table("branch", &rep.by_branch, 20, branch_link));
    }
    card("Usage", None, inner)
}

/// Branch page: what the agents spent on this task, by model.
pub fn branch_card(repo: &Repo, branch: &str, sessions: &[String]) -> String {
    let mut es: Vec<Entry> = usage::entries(repo, Some(sessions), None).unwrap_or_default();
    es.retain(|e| e.row.branch.as_deref() == Some(branch));
    if es.is_empty() {
        return String::new();
    }
    let rep = usage::report(crate::pricing(), &es);
    let inner = summary(&rep) + &group_table("model", &rep.by_model, 20, |_| None);
    card("Usage", Some((&format!("/usage?branch={}", enc(branch)), "details")), inner)
}

/// `/usage?since=7d&branch=B`
pub fn page_html(repo: &Repo, repo_name: &str, query: &str) -> Result<Option<String>> {
    let since = qparam(query, "since").filter(|s| !s.is_empty());
    let branch = qparam(query, "branch").filter(|s| !s.is_empty());
    let since_ms = since.as_deref().and_then(|s| usage::parse_since(s).ok());
    let mut es = usage::entries(repo, None, since_ms)?;
    if let Some(b) = &branch {
        es.retain(|e| e.row.branch.as_deref() == Some(b.as_str()));
    }
    let rep = usage::report(crate::pricing(), &es);
    let tabs: String = [("7d", "7 days"), ("30d", "30 days"), ("", "all time")]
        .iter()
        .map(|(v, label)| {
            let cls = if since.as_deref().unwrap_or("") == *v { " class=\"active\"" } else { "" };
            let b = branch.as_ref().map(|b| format!("&branch={}", enc(b))).unwrap_or_default();
            format!("<a href=\"/usage?since={v}{b}\"{cls}>{label}</a>")
        })
        .collect();
    let scope = branch.as_ref().map(|b| format!(" · branch <code>{}</code>", esc(b))).unwrap_or_default();
    let mut body = format!(
        "<div class=\"head\"><h1>Usage</h1><div class=\"line\">tokens and estimated cost of agent work, \
         read from agent transcripts{scope}</div></div><div class=\"tabs\">{tabs}</div>"
    );
    if es.is_empty() {
        body.push_str(&card(
            "Nothing recorded",
            None,
            "<div class=\"empty\">No usage in this range. <code>spruce journal resync --all</code> counts it for \
             existing sessions.</div>"
                .into(),
        ));
    } else {
        body.push_str(&format!("<section class=\"card\">{}</section>", summary(&rep)));
        body.push_str(&card("By model", None, group_table("model", &rep.by_model, 50, |_| None)));
        if branch.is_none() {
            body.push_str(&card("By branch", None, group_table("branch", &rep.by_branch, 50, branch_link)));
        }
        body.push_str(&card("By session", None, group_table("session", &rep.by_session, 50, session_link)));
    }
    Ok(Some(page(repo_name, "Usage", "Usage", &body)))
}

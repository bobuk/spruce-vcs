//! Token usage and estimated cost in the viewer: overview (last 7 days), session, branch and `/usage`.

use super::html::{enc, esc, page, qparam};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal::Event;
use spruce_vcs_core::journal_store::short_id;
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::usage::{self, Counted, Group};

const WEEK_MS: i64 = 7 * 86_400_000;

fn cost_cell(g: &Group) -> String {
    match g.show_cost().as_str() {
        "unpriced" => "<span class=\"faint\">no price</span>".into(),
        "?" => "<span class=\"faint\">unknown</span>".into(),
        c => esc(c),
    }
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
            format!(
                "<tr><td>{key}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
                 <td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
                g.show(&["input"]),
                g.show(&["output"]),
                g.show(&["cache_write"]),
                g.show(&["cache_read"]),
                g.tokens.requests,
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
    let t = &rep.total;
    let mut s = format!(
        "<div class=\"stats\"><div class=\"stat\"><b>{}</b><span>tokens</span></div>\
         <div class=\"stat\"><b>{}</b><span>estimated cost</span></div>\
         <div class=\"stat\"><b>{}</b><span>output tokens</span></div>\
         <div class=\"stat\"><b>{}</b><span>requests</span></div></div>",
        t.show_total(),
        cost_cell(t),
        t.show(&["output"]),
        t.tokens.requests
    );
    let mut note =
        "Cost is an estimate from list prices (override with <code>[pricing.\"&lt;model&gt;\"]</code>)".to_string();
    if !rep.unpriced_models.is_empty() {
        note.push_str(&format!("; no price for {}", esc(&rep.unpriced_models.join(", "))));
    }
    if let Some(g) = usage::gaps(rep) {
        note.push_str(&format!("; <code>+</code> is \"at least\", <code>?</code> not reported: {}", esc(&g)));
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
    let all = usage::counted(repo, None, Some(since)).unwrap_or_default();
    if all.is_empty() {
        return String::new();
    }
    let rep = usage::report_of(&crate::pricing(repo), &all);
    // the narrow column gets the totals and models; branches and sessions are on the details page
    let inner = summary(&rep) + &group_table("model", &rep.by_model, 6, |_| None);
    card("Usage · last 7 days", Some(("/usage?since=7d", "details")), inner)
}

/// Session page: what the session spent, by model and branch.
pub fn session_card(repo: &Repo, session: &str, evs: &[(String, Event)]) -> String {
    let entries = usage::session_entries(session, evs);
    let all = Counted { entries, unmeasured: usage::unmeasured(session, evs, None).into_iter().collect() };
    if all.is_empty() {
        return String::new();
    }
    let rep = usage::report_of(&crate::pricing(repo), &all);
    let mut inner = summary(&rep) + &group_table("model", &rep.by_model, 20, |_| None);
    if rep.by_branch.len() > 1 {
        inner.push_str(&group_table("branch", &rep.by_branch, 20, branch_link));
    }
    card("Usage", None, inner)
}

/// Branch page: what the agents spent on this task, by model.
pub fn branch_card(repo: &Repo, branch: &str, sessions: &[String]) -> String {
    let all = usage::counted_on(repo, sessions, branch).unwrap_or_default();
    if all.is_empty() {
        return String::new();
    }
    let rep = usage::report_of(&crate::pricing(repo), &all);
    let inner = summary(&rep) + &group_table("model", &rep.by_model, 20, |_| None);
    card("Usage", Some((&format!("/usage?branch={}", enc(branch)), "details")), inner)
}

/// `/usage?since=7d&branch=B`
pub fn page_html(repo: &Repo, repo_name: &str, query: &str) -> Result<Option<String>> {
    let since = qparam(query, "since").filter(|s| !s.is_empty());
    let branch = qparam(query, "branch").filter(|s| !s.is_empty());
    let since_ms = since.as_deref().and_then(|s| usage::parse_since(s).ok());
    let mut all = usage::counted(repo, None, since_ms)?;
    if let Some(b) = &branch {
        all = all.on_branch(b);
    }
    let rep = usage::report_of(&crate::pricing(repo), &all);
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
    if all.is_empty() {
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

//! `/search?q=…[&type=…][&branch=…][&n=…]`: journal search results linking to step pages.

use super::html::{ago, enc, esc, page, pct_decode, pill};
use spruce_vcs_core::error::Result;
use spruce_vcs_core::journal_store::short_id;
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::search::{self, Kind, Opts};

/// A form field: like `qparam`, but `+` means a space (browsers encode form spaces that way).
fn form(query: &str, key: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| pct_decode(&v.replace('+', " ")))
        .filter(|v| !v.trim().is_empty())
}

fn href(q: &str, kind: Kind, branch: Option<&str>, n: Option<usize>) -> String {
    let mut h = format!("/search?q={}", enc(q));
    if kind != Kind::All {
        h.push_str(&format!("&type={}", kind.as_str()));
    }
    if let Some(b) = branch {
        h.push_str(&format!("&branch={}", enc(b)));
    }
    if let Some(n) = n {
        h.push_str(&format!("&n={n}"));
    }
    h
}

pub fn page_html(repo: &Repo, query: &str) -> Result<Option<String>> {
    let name = repo.root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
    let q = form(query, "q").unwrap_or_default();
    let kind = Kind::parse(&form(query, "type").unwrap_or_default()).unwrap_or(Kind::All);
    let branch = form(query, "branch");
    let n: usize = form(query, "n").and_then(|n| n.parse().ok()).unwrap_or(50);
    let hidden = branch
        .as_deref()
        .map(|b| format!("<input type=\"hidden\" name=\"branch\" value=\"{}\">", esc(b)))
        .unwrap_or_default();
    let line = match branch.as_deref() {
        Some(b) => format!(
            "<span>only branch <code>{}</code></span><a href=\"{}\">search all branches</a>",
            esc(b),
            esc(&href(&q, kind, None, None))
        ),
        None => "prompts, agent replies and tool calls of every session · all words must match".into(),
    };
    let mut body = format!(
        "<div class=\"head\"><div class=\"crumbs\"><a href=\"/journal\">Journal</a> / search</div><h1>Search the journal</h1>\
         <form class=\"search wide\" action=\"/search\" role=\"search\"><input type=\"search\" name=\"q\" value=\"{}\" \
         placeholder=\"words or &quot;a phrase&quot;\" aria-label=\"Search the journal\" autofocus>{hidden}</form>\
         <div class=\"line\">{line}</div></div>",
        esc(&q)
    );
    if search::parse_query(&q).is_empty() {
        return Ok(Some(page(&name, "Journal", "Search", &body)));
    }
    let opts = Opts { kind: Kind::All, branch: branch.clone(), session: None, deep: false, limit: usize::MAX };
    let found = search::search(repo, &q, &opts)?;
    let tabs: String = [Kind::All, Kind::Prompt, Kind::Message, Kind::Tool, Kind::Pr]
        .iter()
        .map(|&k| {
            let c = found.hits.iter().filter(|h| k.accepts(&h.kind, h.user_prompt)).count();
            let cls = if k == kind { " class=\"active\"" } else { "" };
            format!(
                "<a href=\"{}\"{cls}>{} <span class=\"faint\">{c}</span></a>",
                esc(&href(&q, k, branch.as_deref(), None)),
                k.as_str()
            )
        })
        .collect();
    let hits: Vec<&search::Hit> = found.hits.iter().filter(|h| kind.accepts(&h.kind, h.user_prompt)).collect();
    let rows: String = hits
        .iter()
        .take(n)
        .map(|h| {
            if let Some(pr) = &h.pr {
                // a PR discussion: the hit links to GitHub
                return format!(
                    "<a class=\"row\" href=\"{}\"><div class=\"title snip\">{}</div>\
                     <div class=\"sub\"><span>{}</span><code>{}</code><span>{}</span><span>{}</span></div>\
                     <div class=\"side\">{}</div></a>",
                    esc(h.url.as_deref().unwrap_or("#")),
                    search::mark(h, esc, "<mark>", "</mark>"),
                    esc(pr),
                    esc(h.author.as_deref().unwrap_or("")),
                    esc(h.branch.as_deref().unwrap_or("-")),
                    ago(&h.time),
                    pill("plain", &h.field)
                );
            }
            format!(
                "<a class=\"row\" href=\"/journal/{}/{}\"><div class=\"title snip\">{}</div>\
                 <div class=\"sub\"><span>#{}</span><code>{}</code><span>{}</span><span>{}</span></div>\
                 <div class=\"side\">{}</div></a>",
                enc(&h.session),
                h.step,
                search::mark(h, esc, "<mark>", "</mark>"),
                h.step,
                esc(short_id(&h.session)),
                esc(h.branch.as_deref().unwrap_or("-")),
                ago(&h.time),
                pill("plain", &h.kind)
            )
        })
        .collect();
    let more = if hits.len() > n {
        format!(
            "<div class=\"note\"><a href=\"{}\">Show more</a></div>",
            esc(&href(&q, kind, branch.as_deref(), Some(n * 2)))
        )
    } else {
        String::new()
    };
    let list = if rows.is_empty() {
        "<div class=\"empty\" style=\"padding-top:18px\">No matches.</div>".to_string()
    } else {
        format!("<div class=\"rows\">{rows}</div>{more}")
    };
    body.push_str(&format!("<div class=\"tabs\">{tabs}</div><section class=\"card\">{list}</section>"));
    Ok(Some(page(&name, "Journal", &format!("search {q}"), &body)))
}

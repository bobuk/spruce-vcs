//! The checks of a task (`spruce_vcs_core::checks`): pills in the lists of tasks, a card on the page of one. Everything
//! in a result came from someone else: it is escaped, and only an address that is one becomes a link.

use super::auth;
use super::html::{ago, esc, pill};
use spruce_vcs_core::checks::{self, Check, Checks};
use spruce_vcs_core::meta::BranchMeta;
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::util::short;
use std::collections::BTreeMap;

/// The checks of every task of a list, by the name of the task.
pub type ByTask = BTreeMap<String, Checks>;

pub fn load(repo: &Repo, tasks: &[(BranchMeta, String)]) -> ByTask {
    let list: Vec<(&BranchMeta, &str)> = tasks.iter().map(|(m, c)| (m, c.as_str())).collect();
    tasks.iter().map(|(m, _)| m.name.clone()).zip(checks::of_tasks(repo, &list)).collect()
}

fn named(kind: &str, state: &str, name: &str) -> String {
    pill(kind, &format!("{name}: {state}")).replacen("<span ", &format!("<span data-check=\"{state}\" "), 1)
}

/// One pill for each name, for a row of a list.
pub fn pills(all: &ByTask, task: &str) -> String {
    let Some(c) = all.get(task) else { return String::new() };
    if c.error.is_some() {
        return pill("warn", "checks unreadable");
    }
    let results = c.current.iter().map(|r| match r.passed() {
        true => named("ready", "success", &r.name),
        false => named("failed", "failure", &r.name),
    });
    let missing = c.missing.iter().map(|n| named("warn", "missing", n));
    let stale = c.stale.iter().filter(|r| !c.missing.contains(&r.name)).map(|r| named("plain", "stale", &r.name));
    results.chain(missing).chain(stale).collect()
}

fn result(c: &Check, state: &str, note: &str) -> String {
    let kind = match (state, c.passed()) {
        ("current", true) => "ready",
        ("current", false) => "failed",
        _ => "plain",
    };
    let link = c.link.as_deref().map(|l| match checks::href(l) {
        Some(to) => format!("<br><a href=\"{0}\" rel=\"noopener noreferrer nofollow\">{0}</a>", esc(to)),
        None => format!("<br><span class=\"faint\">{}</span>", esc(l)),
    });
    // it was kept in this clone and nowhere else: not for whoever can only look at the pages
    let output = c.output.as_deref().filter(|_| !auth::current().guest()).map(|o| {
        format!("<details class=\"raw\"><summary>Output, in this clone only</summary><pre>{}</pre></details>", esc(o))
    });
    format!(
        "<div class=\"rc\" data-check=\"{}\" data-state=\"{state}\" data-outcome=\"{}\"><div class=\"who\">\
         <code>{}</code>{}<span>{note}</span></div><div class=\"rbody\"><code title=\"{}\">{}</code> · {} · {}{}{}</div></div>",
        esc(&c.name),
        c.outcome.as_str(),
        esc(&c.name),
        pill(kind, c.outcome.as_str()),
        esc(&c.commit),
        esc(short(&c.commit)),
        ago(&c.time),
        esc(&c.actor),
        link.unwrap_or_default(),
        output.unwrap_or_default()
    )
}

/// The card of a task's page: what counts at its head, what is missing there, and what was recorded before.
pub fn card(c: &Checks) -> String {
    if c.is_empty() {
        return String::new();
    }
    let need = |n: &String| if c.required.contains(n) { "required" } else { "" };
    let mut inner = String::new();
    if let Some(e) = &c.error {
        inner.push_str(&format!("<div class=\"hint warn\"><span>{}: no result counts</span></div>", esc(e)));
    }
    inner.extend(c.current.iter().map(|r| result(r, "current", need(&r.name))));
    inner.extend(c.missing.iter().map(|n| {
        format!(
            "<div class=\"rc\" data-check=\"{0}\" data-state=\"missing\"><div class=\"who\"><code>{0}</code>{1}\
             <span>required</span></div><div class=\"rbody\">No result at <code>{2}</code></div></div>",
            esc(n),
            pill("warn", "missing"),
            esc(short(&c.head))
        )
    }));
    inner.extend(c.stale.iter().map(|r| result(r, "stale", "stale, of another commit")));
    let shown = |r: &&Check| c.current.iter().chain(&c.stale).any(|s| s.id == r.id);
    let earlier: Vec<&Check> = c.history.iter().filter(|r| !shown(r)).collect();
    if !earlier.is_empty() {
        let rows: String = earlier.iter().map(|r| result(r, "earlier", "earlier")).collect();
        inner.push_str(&format!(
            "<details class=\"raw\"><summary>Earlier results · {}</summary>{rows}</details>",
            earlier.len()
        ));
    }
    format!("<section class=\"card\" id=\"checks\"><h2>Checks</h2>{inner}</section>")
}

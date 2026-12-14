//! Overlap warnings in the viewer: a marker on branch rows and a card on the branch page.

use super::html::{enc, esc};
use spruce_vcs_core::overlap::Overlap;
use std::collections::BTreeMap;

pub type Overlaps = BTreeMap<String, Vec<Overlap>>;

/// Overlaps between all open branches; empty on error (the page still renders).
pub fn load(repo: &spruce_vcs_core::repo::Repo) -> Overlaps {
    spruce_vcs_core::overlap::all(repo).unwrap_or_default()
}

/// A small pill for branch rows: "conflict" when merging with another open branch would conflict,
/// "overlap" when they only change the same files.
pub fn marker(ov: &Overlaps, name: &str) -> String {
    let Some(list) = ov.get(name).filter(|l| !l.is_empty()) else { return String::new() };
    let conflict = list.iter().any(|o| o.conflict);
    let tip: Vec<String> = list.iter().map(|o| format!("{}: {}", o.branch, o.describe())).collect();
    format!(
        "<span class=\"pill {}\" title=\"{}\">{}</span>",
        if conflict { "warn" } else { "plain overlap" },
        esc(&tip.join("\n")),
        if conflict { "conflict" } else { "overlap" }
    )
}

/// The branch page card: which other open branches change the same files, and whether they conflict.
pub fn card(repo: &spruce_vcs_core::repo::Repo, name: &str, head: &str) -> String {
    let list = spruce_vcs_core::overlap::against(repo, name, head).unwrap_or_default();
    if list.is_empty() {
        return String::new();
    }
    let rows: String = list
        .iter()
        .map(|o| {
            let files: Vec<String> = o
                .files
                .iter()
                .map(|f| {
                    let c = if o.conflict_files.contains(f) { " class=\"conflict\"" } else { "" };
                    format!("<code{c}>{}</code>", esc(f))
                })
                .collect();
            format!(
                "<a class=\"row\" href=\"/branch/{}\"><div class=\"title\">{}</div>\
                 <div class=\"sub overlap-files\">{}</div><div class=\"side\">{}</div></a>",
                enc(&o.branch),
                esc(&o.branch),
                files.join(" "),
                if o.conflict {
                    "<span class=\"pill warn\">conflicts</span>"
                } else {
                    "<span class=\"pill plain overlap\">merges cleanly</span>"
                }
            )
        })
        .collect();
    format!(
        "<section class=\"card\" id=\"overlaps\"><h2>Overlaps with other branches</h2>\
         <div class=\"note\">These open branches change the same files. Whichever merges second may need \
         <code>spruce pull</code>.</div><div class=\"rows\">{rows}</div></section>"
    )
}

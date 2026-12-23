//! Markdown cut into sections: a heading with what follows it up to the next heading of the same or a higher rank. The
//! grammar says where headings are (not in code, quotes, lists or HTML); its own `section` nodes are not used, for they
//! know nothing of underlined (Setext) headings.
//!
//! A section is a scope: its heading and own text are the start of it, the sections below it its members. What
//! stands before the first heading is the file's header.

use super::{Body, Chunk, File, More, numbered, squash};
use crate::lang::text;
use crate::strict::set_gap;
use std::collections::HashMap;
use tree_sitter::{Node, Tree};

struct Heading {
    at: usize,
    level: usize,
    key: String,
}

/// The level and the name of a heading: `## Name`, whichever way it is written.
fn heading(n: Node, src: &str) -> Option<Heading> {
    let kids = || (0..n.child_count()).filter_map(|i| n.child(i));
    let level = match n.kind() {
        "atx_heading" => kids().find_map(|k| k.kind().strip_prefix("atx_h")?.strip_suffix("_marker")?.parse().ok())?,
        "setext_heading" if kids().any(|k| k.kind() == "setext_h1_underline") => 1,
        "setext_heading" => 2,
        _ => return None,
    };
    let name = n.child_by_field_name("heading_content").map(|c| text(c, src.as_bytes())).unwrap_or("");
    // `## Name ##` is `## Name`
    let name = squash(name);
    let open = name.trim_end_matches('#');
    let name = if open.is_empty() || open.ends_with(' ') { open.trim_end() } else { &name };
    // blanks in front of a heading (up to three) belong to its line
    let at = src[..n.start_byte()].rfind('\n').map_or(0, |i| i + 1);
    Some(Heading { at, level, key: format!("{} {name}", "#".repeat(level)).trim_end().to_string() })
}

/// The headings of the document itself, in order.
fn headings(n: Node, src: &str, out: &mut Vec<Heading>) {
    for k in (0..n.named_child_count()).filter_map(|i| n.named_child(i)) {
        if k.kind() == "section" {
            headings(k, src, out);
        } else {
            out.extend(heading(k, src));
        }
    }
}

pub(crate) fn file(src: &str, tree: &Tree) -> File {
    let mut all = vec![];
    headings(tree.root_node(), src, &mut all);
    let start = all.first().map_or(src.len(), |h| h.at);
    let header = src[..start].to_string();
    let (members, end) = sections(src, &all, start, src.len(), false);
    File { header, members, footer: src[end..].to_string() }
}

/// The sections of `hs`, the first of them at `from`, up to `to`; and where the last one ends. Those `inside` another
/// section stand behind its text: each brings the line break in front of it, the first one too.
fn sections(src: &str, hs: &[Heading], from: usize, to: usize, inside: bool) -> (Vec<Chunk>, usize) {
    let mut out: Vec<Chunk> = vec![];
    let mut seen = HashMap::new();
    let (mut i, mut prev) = (0, from);
    while let Some(h) = hs.get(i) {
        let next = hs[i + 1..].iter().position(|x| x.level <= h.level).map_or(hs.len(), |n| i + 1 + n);
        let below = &hs[i + 1..next];
        // the blank lines behind a section belong to what follows
        let trimmed = |to: usize| h.at + src[h.at..to].trim_end().len();
        let end = trimmed(hs.get(next).map_or(to, |x| x.at));
        let start = below.first().map_or(end, |x| trimmed(x.at));
        let (members, last) = sections(src, below, start, end, true);
        let key = numbered(&mut seen, h.key.clone());
        out.push(Chunk {
            anon: false,
            first: inside || out.is_empty(),
            prefix: src[prev..h.at].to_string(),
            body: Body::Container {
                header: src[h.at..start].to_string(),
                members,
                footer: src[last.max(start)..end].to_string(),
            },
            more: Some(Box::new(More { split: 0, gap: String::new(), slot: None, label: false })),
            key,
        });
        prev = end;
        i = next;
    }
    set_gap(&mut out);
    (out, prev)
}

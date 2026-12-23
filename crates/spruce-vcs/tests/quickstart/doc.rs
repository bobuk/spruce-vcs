//! The documents as the tests read them: marked blocks, headings and their anchors, links, tables, code.
//!
//! A block that is run or compared has a line right before it, `<!-- quickstart: task -->` or
//! `<!-- recovery: network fix -->`: a kind and an id. Readers do not see it.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

pub struct Doc {
    /// From the root of the repository.
    pub path: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub mark: Option<(String, String)>,
    pub lang: String,
    pub text: String,
    /// The headings it is under, the outermost first.
    pub under: Vec<String>,
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A line of a document outside code blocks, or a code block.
enum Part<'a> {
    Line(usize, &'a str),
    Block(Block),
}

impl Doc {
    pub fn of(path: &str) -> Doc {
        let text = std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        Doc { path: path.into(), text }
    }

    fn parts(&self) -> Vec<Part<'_>> {
        let (mut parts, mut open): (Vec<Part>, Option<Block>) = (vec![], None);
        let mut under: Vec<(usize, String)> = vec![];
        let mut mark: Option<(String, String)> = None;
        for (i, l) in self.text.lines().enumerate() {
            if let Some(b) = &mut open {
                if l.trim() == "```" {
                    parts.push(Part::Block(open.take().unwrap()));
                } else {
                    b.text += &format!("{l}\n");
                }
                continue;
            }
            if let Some(lang) = l.trim_start().strip_prefix("```") {
                let under = under.iter().map(|(_, h)| h.clone()).collect();
                open = Some(Block { mark: mark.take(), lang: lang.trim().into(), text: String::new(), under });
                continue;
            }
            if let Some((level, title)) = heading(l) {
                under.retain(|(n, _)| *n < level);
                under.push((level, title));
            }
            let inner = l.strip_prefix("<!-- ").and_then(|l| l.strip_suffix(" -->"));
            mark = inner.and_then(|l| l.split_once(": ")).map(|(k, id)| (k.into(), id.into()));
            parts.push(Part::Line(i + 1, l));
        }
        assert!(open.is_none(), "{}: a code block without an end", self.path);
        parts
    }

    pub fn blocks(&self) -> Vec<Block> {
        let block = |p| if let Part::Block(b) = p { Some(b) } else { None };
        self.parts().into_iter().filter_map(block).collect()
    }

    /// The marked blocks of a kind, by their ids, in the order of the document.
    pub fn marked(&self, kind: &str) -> Vec<(String, Block)> {
        let of = |b: Block| b.mark.clone().filter(|(k, _)| k == kind).map(|(_, id)| (id, b));
        self.blocks().into_iter().filter_map(of).collect()
    }

    fn lines(&self) -> Vec<(usize, &str)> {
        let line = |p| if let Part::Line(n, l) = p { Some((n, l)) } else { None };
        self.parts().into_iter().filter_map(line).collect()
    }

    /// What is under a heading, up to the next one of its level or above. With code blocks.
    pub fn section(&self, title: &str) -> String {
        let (mut level, mut text, mut code) = (0, String::new(), false);
        for l in self.text.lines() {
            code ^= l.trim_start().starts_with("```");
            match heading(l).filter(|_| !code) {
                Some((n, _)) if level > 0 && n <= level => break,
                Some((n, t)) if level == 0 && t == title => level = n,
                _ if level > 0 => text += &format!("{l}\n"),
                _ => {}
            }
        }
        assert!(level > 0, "{} has no section {title:?}", self.path);
        text
    }

    pub fn headings(&self) -> Vec<(usize, String)> {
        self.lines().into_iter().filter_map(|(_, l)| heading(l)).collect()
    }

    /// The anchors GitHub gives the headings: the text in lower case without punctuation, `-` for spaces, and a number
    /// for one that is there already.
    pub fn anchors(&self) -> BTreeSet<String> {
        let mut all = BTreeSet::new();
        for (_, title) in self.headings() {
            let shown = links_of(&title).into_iter().fold(title.clone(), |t, l| t.replace(&format!("]({l})"), ""));
            let kept = |c: &char| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ');
            let slug: String = shown.to_lowercase().chars().filter(kept).collect::<String>().replace(' ', "-");
            let taken = |n: usize| if n == 0 { slug.clone() } else { format!("{slug}-{n}") };
            let free = (0..).map(taken).find(|s| !all.contains(s)).unwrap();
            all.insert(free);
        }
        all
    }

    /// Links outside code, with their lines.
    pub fn links(&self) -> Vec<(usize, String)> {
        let of =
            |(n, l): (usize, &str)| links_of(&without_code(l)).into_iter().map(move |t| (n, t)).collect::<Vec<_>>();
        self.lines().into_iter().flat_map(of).collect()
    }

    /// What is in backquotes, with its line.
    pub fn code(&self) -> Vec<(usize, String)> {
        // (a quotation may go on in the next line; a table row may not)
        let mut all = vec![];
        let mut paragraph: Vec<(usize, &str)> = vec![];
        let mut lines = self.lines();
        lines.push((0, ""));
        for (n, l) in lines {
            if !l.trim().is_empty() && !l.starts_with(['|', '#']) {
                paragraph.push((n, l));
                continue;
            }
            let text = paragraph.iter().map(|(_, l)| *l).collect::<Vec<_>>().join(" ");
            let first = paragraph.first().map_or(n, |p| p.0);
            all.extend(spans(&text).into_iter().map(|s| (first, s)));
            all.extend(spans(l).into_iter().map(|s| (n, s)));
            paragraph.clear();
        }
        all
    }

    /// The rows of the first table after `mark` (or of a section), without its head.
    pub fn table(text: &str) -> Vec<Vec<String>> {
        let rows = text.lines().skip_while(|l| !l.starts_with('|')).take_while(|l| l.starts_with('|'));
        let cells = |l: &str| {
            let l = l.replace("\\|", "\u{1}");
            let l = l.trim().trim_matches('|');
            l.split('|').map(|c| c.trim().replace('\u{1}', "|")).collect()
        };
        rows.skip(2).map(cells).collect()
    }
}

pub fn heading(l: &str) -> Option<(usize, String)> {
    let level = l.bytes().take_while(|b| *b == b'#').count();
    let title = l[level..].strip_prefix(' ')?;
    (1..=6).contains(&level).then(|| (level, title.trim().to_string()))
}

/// Quotations in backquotes (one or two of them).
fn spans(text: &str) -> Vec<String> {
    let mut all = vec![];
    let mut rest = text;
    while let Some(at) = rest.find('`') {
        let ticks = rest[at..].bytes().take_while(|b| *b == b'`').count();
        let after = &rest[at + ticks..];
        let Some(end) = after.find(&"`".repeat(ticks)) else { break };
        all.push(after[..end].trim().to_string());
        rest = &after[end + ticks..];
    }
    all
}

fn without_code(l: &str) -> String {
    spans(l).into_iter().fold(l.to_string(), |l, s| l.replace(&format!("`{s}`"), "code"))
}

fn links_of(l: &str) -> Vec<String> {
    let mut all: Vec<String> = vec![];
    let mut rest = l;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        if let Some(end) = rest.find(')') {
            all.push(rest[..end].split(' ').next().unwrap().trim_matches(['<', '>']).to_string());
        }
    }
    // [name]: target
    let named = l.starts_with('[').then(|| l.split_once("]: ")).flatten();
    all.extend(named.map(|(_, t)| t.trim().to_string()));
    all
}

/// The address of this repository's files on GitHub: such a link is one to a file here.
const HERE: &str = "https://github.com/bobuk/spruce-vcs/blob/main/";

/// The links of a document that lead nowhere: to a file that is not in the repository, spelled just so, or to a heading
/// it does not have. Other sites are not asked.
pub fn broken_links(doc: &Doc) -> Vec<String> {
    let mut broken = vec![];
    for (line, link) in doc.links() {
        let folder = Path::new(&doc.path).parent().unwrap();
        let (target, from) = match link.strip_prefix(HERE) {
            Some(rest) => (rest, Path::new("")),
            None if link.contains("://") || link.starts_with("mailto:") => continue,
            None => (link.as_str(), folder),
        };
        let (file, anchor) = target.split_once('#').map_or((target, None), |(f, a)| (f, Some(a)));
        let file = if file.is_empty() { Some(doc.path.clone()) } else { inside(&from.join(file)) };
        let bad = match file {
            None => Some("no such file"),
            Some(f) => {
                let other = Doc { path: f.clone(), text: String::new() };
                let same = f == doc.path;
                let has =
                    |a: &str| if same { doc.anchors().contains(a) } else { Doc::of(&other.path).anchors().contains(a) };
                match anchor {
                    Some(a) if !f.ends_with(".md") || !has(a) => Some("no such heading"),
                    _ => None,
                }
            }
        };
        broken.extend(bad.map(|why| format!("{}:{line}: {link}: {why}", doc.path)));
    }
    broken
}

/// A path of the repository without `..`, when that is there under exactly this name (macOS is not strict about it).
fn inside(path: &Path) -> Option<String> {
    let mut parts: Vec<String> = vec![];
    for c in path.components() {
        match c {
            Component::Normal(n) => parts.push(n.to_str()?.into()),
            Component::ParentDir => drop(parts.pop()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let mut at = root();
    for p in &parts {
        std::fs::read_dir(&at).ok()?.flatten().find(|e| e.file_name() == p.as_str())?;
        at.push(p);
    }
    Some(parts.join("/"))
}

/// Whether what was said has the lines of `want`, in this order; other lines may be between them. `...` stands for any
/// text, and a line of `want` may stop before the end of the one it is compared with.
pub fn says(said: &str, want: &str) -> Result<(), String> {
    let mut lines = said.lines();
    for w in want.lines().filter(|w| !w.trim().is_empty()) {
        if !lines.any(|l| line_is(l, w)) {
            return Err(format!("no {w:?} (in this order) in:\n{said}"));
        }
    }
    Ok(())
}

fn line_is(line: &str, want: &str) -> bool {
    let mut parts = want.trim_end().split("...").map(str::trim);
    let first = parts.next().unwrap();
    let Some(mut rest) = line.strip_prefix(first).or_else(|| line.trim().strip_prefix(first)) else { return false };
    for p in parts {
        let Some(at) = rest.find(p) else { return false };
        rest = &rest[at + p.len()..];
    }
    true
}

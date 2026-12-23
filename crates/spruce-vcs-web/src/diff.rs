//! `git diff` output as pages: a table per file, unified or side by side, in parts of a bounded size. Every line of the
//! diff is in exactly one part. On a branch page the lines carry the review threads (`threads.rs`).

use super::highlight::{self, State};
use super::html::{enc, esc, pill, qparam};
use super::threads::Comments;
use spruce_vcs_core::Side;
use std::ops::Range;

/// Lines in one part of a diff.
const ROWS: usize = 1000;
/// Bytes of code in one part.
const BYTES: usize = 200_000;
/// What the heading of a file counts for, so that many files without lines are parted too.
const FILE_ROWS: usize = 5;
/// A longer line is shown in pieces of this size, without colours.
const LINE: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Hunk,
    Same,
    Add,
    Del,
    /// `\ No newline at end of file`
    Meta,
}

#[derive(Clone, Debug)]
struct Row<'a> {
    kind: Kind,
    /// Its numbers on the two sides, 0 where it is not.
    old: u64,
    new: u64,
    text: &'a str,
    /// 0: a whole line; a long one is in pieces from 1.
    piece: usize,
}

#[derive(Default)]
struct File<'a> {
    old: Option<String>,
    new: Option<String>,
    tags: Vec<String>,
    rows: Vec<Row<'a>>,
    add: usize,
    del: usize,
}

impl File<'_> {
    fn path(&self, side: Side) -> &str {
        let (own, other) = if side == Side::Old { (&self.old, &self.new) } else { (&self.new, &self.old) };
        own.as_ref().or(other.as_ref()).map(String::as_str).unwrap_or("")
    }

    fn at(&self, path: &str, side: Side, line: u64) -> Option<usize> {
        (self.path(side) == path)
            .then(|| self.rows.iter().position(|r| line > 0 && line == if side == Side::Old { r.old } else { r.new }))
            .flatten()
    }
}

/// A name as git prints it: quoted with C escapes when it holds anything unusual.
fn name(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return s.to_string() };
    let b = inner.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let octal = b.get(i + 1..i + 4).and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 8).ok());
        if let Some(v) = octal {
            out.push(v);
            i += 4;
            continue;
        }
        out.push(match b.get(i + 1) {
            Some(b'n') => b'\n',
            Some(b't') => b'\t',
            Some(b'r') => b'\r',
            Some(b'a') => 7,
            Some(b'b') => 8,
            Some(b'v') => 11,
            Some(b'f') => 12,
            Some(&c) => c,
            None => b'\\',
        });
        i += 2;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The name in a `--- ` or `+++ ` line; `None`: `/dev/null`. Git ends a name with spaces with a tab.
fn side_name(s: &str) -> Option<String> {
    let n = name(s.strip_suffix('\t').unwrap_or(s));
    (n != "/dev/null").then(|| n.get(2..).unwrap_or(&n).to_string())
}

/// The name in `diff --git a/x b/x`, where both are the same; the lines that follow say it for a rename.
fn git_name(s: &str) -> String {
    let half = |s: &str| s.len().checked_sub(1).map(|n| n / 2).and_then(|n| s.get(..n)).map(name);
    half(s).and_then(|n| n.get(2..).map(String::from)).unwrap_or_else(|| s.to_string())
}

/// `@@ -1,2 +3,4 @@`: the first line and the number of lines of each side.
fn hunk(line: &str) -> Option<[u64; 4]> {
    let mut parts = line.strip_prefix("@@ -")?.split(' ');
    let side = |s: &str| {
        let (at, n) = s.split_once(',').unwrap_or((s, "1"));
        Some((at.parse().ok()?, n.parse().ok()?))
    };
    let (old, old_n) = side(parts.next()?)?;
    let (new, new_n) = side(parts.next()?.strip_prefix('+')?)?;
    Some([old, old_n, new, new_n])
}

fn push<'a>(rows: &mut Vec<Row<'a>>, row: Row<'a>) {
    let mut rest = row.text;
    let mut piece = 1;
    while rest.len() > LINE {
        let mut cut = LINE;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        rows.push(Row { text: &rest[..cut], piece, ..row });
        rest = &rest[cut..];
        piece += 1;
    }
    rows.push(Row { text: rest, piece: if piece == 1 { 0 } else { piece }, ..row });
}

fn parse(raw: &str) -> Vec<File<'_>> {
    let mut files: Vec<File> = vec![];
    // the next numbers of the two sides, and how many lines of the hunk are still to come: a deleted `-- x` is a line of
    // code, not a heading
    let [mut old, mut new, mut old_left, mut new_left] = [0u64; 4];
    for line in raw.split('\n') {
        if old_left + new_left > 0
            && let Some(f) = files.last_mut()
        {
            let (sign, text) = line.split_at_checked(1).unwrap_or((" ", ""));
            let text = text.strip_suffix('\r').unwrap_or(text);
            let kind = match sign {
                "+" => Kind::Add,
                "-" => Kind::Del,
                "\\" => Kind::Meta,
                _ => Kind::Same,
            };
            let (o, n) = (matches!(kind, Kind::Del | Kind::Same), matches!(kind, Kind::Add | Kind::Same));
            let text = if kind == Kind::Meta { line } else { text };
            push(&mut f.rows, Row { kind, old: if o { old } else { 0 }, new: if n { new } else { 0 }, text, piece: 0 });
            (old, old_left) = (old + o as u64, old_left.saturating_sub(o as u64));
            (new, new_left) = (new + n as u64, new_left.saturating_sub(n as u64));
            f.add += (kind == Kind::Add) as usize;
            f.del += (kind == Kind::Del) as usize;
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let both = Some(git_name(rest));
            files.push(File { old: both.clone(), new: both, ..File::default() });
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if let Some(h) = hunk(line) {
            [old, old_left, new, new_left] = h;
            f.rows.push(Row { kind: Kind::Hunk, old: 0, new: 0, text: line, piece: 0 });
        } else if line.starts_with('\\') {
            f.rows.push(Row { kind: Kind::Meta, old: 0, new: 0, text: line, piece: 0 });
        } else if let Some(n) = line.strip_prefix("--- ") {
            f.old = side_name(n);
        } else if let Some(n) = line.strip_prefix("+++ ") {
            f.new = side_name(n);
        } else if line.starts_with("new file mode") {
            f.tags.push("new".into());
        } else if line.starts_with("deleted file mode") {
            f.tags.push("deleted".into());
        } else if let Some(from) = line.strip_prefix("rename from ") {
            let from = name(from);
            f.tags.push(format!("renamed from {from}"));
            f.old = Some(from);
        } else if let Some(to) = line.strip_prefix("rename to ") {
            f.new = Some(name(to));
        } else if line.starts_with("Binary files") {
            f.tags.push("binary".into());
        } else if line.starts_with("old mode") || line.starts_with("new mode") {
            f.tags.push(line.to_string());
        }
    }
    files
}

/// Some lines of one file.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    file: usize,
    rows: Range<usize>,
}

/// The parts of a diff, each within the limits.
fn split(files: &[File]) -> Vec<Vec<Part>> {
    let mut all: Vec<Vec<Part>> = vec![vec![]];
    let (mut rows, mut bytes) = (0, 0);
    for (file, f) in files.iter().enumerate() {
        if rows + FILE_ROWS >= ROWS || bytes >= BYTES {
            all.push(vec![]);
            (rows, bytes) = (0, 0);
        }
        rows += FILE_ROWS;
        let mut start = 0;
        for (i, r) in f.rows.iter().enumerate() {
            if rows >= ROWS || (bytes > 0 && bytes + r.text.len() > BYTES) {
                if start < i {
                    all.last_mut().expect("never empty").push(Part { file, rows: start..i });
                }
                all.push(vec![]);
                (rows, bytes, start) = (FILE_ROWS, 0, i);
            }
            rows += 1;
            bytes += r.text.len();
        }
        all.last_mut().expect("never empty").push(Part { file, rows: start..f.rows.len() });
    }
    all.retain(|p| !p.is_empty());
    all
}

/// The page the diff is on, for its links.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub query: &'a str,
    /// The parameter with the number of the part.
    pub param: &'static str,
    /// The id of the diff on the page; those of its lines start with it.
    pub id: &'static str,
}

impl<'a> Place<'a> {
    pub fn new(query: &'a str) -> Place<'a> {
        Place { query, param: "chunk", id: "changes" }
    }

    fn side_by_side(&self) -> bool {
        qparam(self.query, "view").as_deref() == Some("split")
    }

    /// A link to this page with some of its parameters changed; escaped.
    pub fn link(&self, set: &[(&str, Option<String>)], fragment: &str) -> String {
        let kept = self.query.split('&').filter(|kv| {
            let k = kv.split('=').next().unwrap_or("");
            !k.is_empty() && k != "flash" && !set.iter().any(|(s, _)| *s == k)
        });
        let new = set.iter().filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", enc(v))));
        let all: Vec<String> = kept.map(String::from).chain(new).collect();
        format!("?{}#{}", esc(&all.join("&")), esc(fragment))
    }
}

/// A diff without threads: of a commit, a step, two revisions.
pub fn diff(raw: &str, place: Place) -> String {
    render(raw, place, None)
}

/// The part of `raw` the page asks for, with the links to the others.
pub fn render(raw: &str, place: Place, comments: Option<&Comments>) -> String {
    let files = parse(raw);
    if files.is_empty() {
        return format!("<div class=\"card\" id=\"{}\"><div class=\"note\">No changes.</div></div>", place.id);
    }
    let parts = split(&files);
    let part_of = |path: &str, side: Side, line: u64| {
        let (file, row) = files.iter().enumerate().find_map(|(i, f)| Some((i, f.at(path, side, line)?)))?;
        parts.iter().position(|c| c.iter().any(|p| p.file == file && p.rows.contains(&row)))
    };
    let asked = qparam(place.query, place.param).and_then(|n| n.parse::<usize>().ok()).map(|n| n.max(1) - 1);
    let focus = || comments.and_then(|c| c.focus()).and_then(|(path, side, line)| part_of(path, side, line));
    let n = asked.or_else(focus).unwrap_or(0).min(parts.len() - 1);

    let split = place.side_by_side();
    let view = |on: bool, name: &str, value: Option<&str>| {
        let part = (parts.len() > 1).then(|| (n + 1).to_string());
        let link = place.link(&[("view", value.map(String::from)), (place.param, part)], place.id);
        let cls = if on { " class=\"active\" aria-current=\"true\"" } else { "" };
        format!("<a href=\"{link}\"{cls}>{name}</a>")
    };
    let mut out = format!(
        "<div class=\"files\" id=\"{}\"><div class=\"tabs view\">{}{}</div>",
        place.id,
        view(!split, "Unified", None),
        view(split, "Side by side", Some("split"))
    );
    let pager = |wanted: &str| {
        if parts.len() == 1 {
            return String::new();
        }
        let to = |i: usize| place.link(&[(place.param, Some((i + 1).to_string())), ("thread", None)], place.id);
        let prev = match n {
            0 => "<span></span>".to_string(),
            _ => format!("<a rel=\"prev\" href=\"{}\">← part {n}</a>", to(n - 1)),
        };
        let next = match parts.get(n + 1).and_then(|p| p.first()) {
            None => "<span>the end of the diff</span>".to_string(),
            Some(p) => {
                let f = &files[p.file];
                let how = if p.rows.start > 0 { "goes on in" } else { "goes on with" };
                format!(
                    "<a rel=\"next\" href=\"{}\">the diff {how} {}: part {} →</a>",
                    to(n + 1),
                    esc(f.path(Side::New)),
                    n + 2
                )
            }
        };
        format!(
            "<nav class=\"pager\" aria-label=\"Parts of the diff, {wanted}\">{prev}<span>part {} of {}</span>{next}</nav>",
            n + 1,
            parts.len()
        )
    };
    out.push_str(&pager("top"));
    for p in &parts[n] {
        out.push_str(&file_html(&files[p.file], p, place, split, n, comments));
    }
    out.push_str(&pager("bottom"));
    out.push_str("</div>");
    out
}

/// What the cells of a line need.
struct Table<'a> {
    file: &'a File<'a>,
    n: usize,
    place: Place<'a>,
    part: usize,
    split: bool,
    comments: Option<&'a Comments<'a>>,
    lang: Option<&'static highlight::Lang>,
    old: State,
    new: State,
}

impl Table<'_> {
    /// The code of a line in colours; the states go on to the next line.
    fn code(&mut self, r: &Row) -> String {
        if r.piece > 0 {
            return esc(r.text);
        }
        match r.kind {
            Kind::Del => highlight::line(self.lang, r.text, &mut self.old),
            Kind::Same => {
                highlight::skip(self.lang, r.text, &mut self.old);
                highlight::line(self.lang, r.text, &mut self.new)
            }
            Kind::Add => highlight::line(self.lang, r.text, &mut self.new),
            Kind::Hunk => {
                (self.old, self.new) = (State::default(), State::default());
                esc(r.text)
            }
            Kind::Meta => esc(r.text),
        }
    }

    /// The cell with a number: a link that selects the line, for who may comment.
    fn number(&self, side: Side, r: &Row, cls: &str) -> String {
        let line = if side == Side::Old { r.old } else { r.new };
        if line == 0 {
            return format!("<td class=\"n{cls}\"></td>");
        }
        if r.piece > 1 {
            return format!("<td class=\"n{cls}\" title=\"line {line} goes on\">↳</td>");
        }
        let id = format!("{}-{}-{}{line}", self.place.id, self.n, side.as_str());
        let path = self.file.path(side);
        let (sel, inner) = match self.comments {
            Some(c) => (
                if c.selected(path, side, line) { " sel" } else { "" },
                c.number(&self.place, self.part, path, side, line),
            ),
            None => ("", line.to_string()),
        };
        format!("<td class=\"n{cls}{sel}\" id=\"{id}\">{inner}</td>")
    }

    /// The threads and the form that stand under a line.
    fn under(&self, rows: &[&Row]) -> String {
        let Some(c) = self.comments else { return String::new() };
        let mut found = String::new();
        for r in rows.iter().filter(|r| r.piece < 2) {
            for (side, line) in [(Side::Old, r.old), (Side::New, r.new)] {
                if line > 0 {
                    found.push_str(&c.under(&self.place, self.file.path(side), side, line));
                }
            }
        }
        if found.is_empty() {
            return found;
        }
        let span = if self.split { 4 } else { 3 };
        format!("<tr class=\"thread\"><td colspan=\"{span}\"><div class=\"at\">{found}</div></td></tr>")
    }

    fn unified(&mut self, r: &Row) -> String {
        let cls = match r.kind {
            Kind::Hunk => " class=\"hunk\"",
            Kind::Add => " class=\"add\"",
            Kind::Del => " class=\"del\"",
            Kind::Meta => " class=\"meta\"",
            Kind::Same => "",
        };
        let code = self.code(r);
        format!(
            "<tr{cls}>{}{}<td class=\"c\">{code}</td></tr>{}",
            self.number(Side::Old, r, ""),
            self.number(Side::New, r, ""),
            self.under(&[r])
        )
    }

    /// One side of a side-by-side line.
    fn half(&mut self, side: Side, r: Option<&Row>) -> String {
        let Some(r) = r else { return "<td class=\"n void\"></td><td class=\"c void\"></td>".into() };
        let cls = match r.kind {
            Kind::Add => " add",
            Kind::Del => " del",
            Kind::Meta => " meta",
            _ => "",
        };
        let code = self.code(r);
        format!("{}<td class=\"c{cls}\">{code}</td>", self.number(side, r, cls))
    }

    fn pairs(&mut self, old: &mut Vec<&Row>, new: &mut Vec<&Row>) -> String {
        let mut out = String::new();
        for i in 0..old.len().max(new.len()) {
            let (l, r) = (old.get(i).copied(), new.get(i).copied());
            out.push_str(&format!("<tr>{}{}</tr>", self.half(Side::Old, l), self.half(Side::New, r)));
            out.push_str(&self.under(&l.into_iter().chain(r).collect::<Vec<_>>()));
        }
        old.clear();
        new.clear();
        out
    }

    /// Deleted lines next to the added ones that follow them.
    fn side_by_side(&mut self, rows: &[Row]) -> String {
        let mut out = String::new();
        let (mut old, mut new): (Vec<&Row>, Vec<&Row>) = (vec![], vec![]);
        for r in rows {
            match r.kind {
                Kind::Del => {
                    if !new.is_empty() {
                        out.push_str(&self.pairs(&mut old, &mut new));
                    }
                    old.push(r);
                }
                Kind::Add => new.push(r),
                // of the line above it
                Kind::Meta if !new.is_empty() => new.push(r),
                Kind::Meta if !old.is_empty() => old.push(r),
                Kind::Meta | Kind::Hunk => {
                    out.push_str(&self.pairs(&mut old, &mut new));
                    let (cls, code) = (if r.kind == Kind::Hunk { "hunk" } else { "meta" }, self.code(r));
                    out.push_str(&format!(
                        "<tr class=\"{cls}\"><td class=\"n\"></td><td class=\"c\" colspan=\"3\">{code}</td></tr>"
                    ));
                }
                Kind::Same => {
                    out.push_str(&self.pairs(&mut old, &mut new));
                    let code = self.code(r);
                    out.push_str(&format!(
                        "<tr>{}<td class=\"c\">{code}</td>{}<td class=\"c\">{code}</td></tr>{}",
                        self.number(Side::Old, r, ""),
                        self.number(Side::New, r, ""),
                        self.under(&[r])
                    ));
                }
            }
        }
        out.push_str(&self.pairs(&mut old, &mut new));
        out
    }
}

fn file_html(f: &File, p: &Part, place: Place, split: bool, part: usize, comments: Option<&Comments>) -> String {
    let path = f.path(Side::New);
    let lang = highlight::lang(path);
    let (old, new) = (State::default(), State::default());
    let mut t = Table { file: f, n: p.file, place, part, split, comments, lang, old, new };
    // a part that starts in the middle of a hunk has its colours from the lines before
    let from = f.rows[..p.rows.start].iter().rposition(|r| r.kind == Kind::Hunk).unwrap_or(p.rows.start);
    for r in &f.rows[from..p.rows.start] {
        t.code(r);
    }
    let rows = &f.rows[p.rows.clone()];
    let table = match split {
        true => t.side_by_side(rows),
        false => rows.iter().map(|r| t.unified(r)).collect(),
    };
    let mut tags: Vec<String> = f.tags.iter().map(|t| pill("plain", t)).collect();
    if p.rows.start > 0 {
        tags.push(pill("plain", "continued"));
    }
    if p.rows.end < f.rows.len() {
        tags.push(pill("plain", "goes on in the next part"));
    }
    let whole = p.rows.len() == f.rows.len();
    let used = comments.is_some_and(|c| c.on_file(f.path(Side::Old), path));
    let open = if f.add + f.del > 600 && whole && !used { "" } else { " open" };
    let body = match rows.is_empty() {
        true => "<div class=\"note\">No textual changes.</div>".to_string(),
        false => format!(
            "<div class=\"diff-scroll\"><table class=\"diff{}\">{table}</table></div>",
            if split { " split" } else { "" }
        ),
    };
    format!(
        "<details class=\"file\" data-path=\"{0}\"{open}><summary><span><span class=\"path\">{0}</span>\
         <span class=\"tag\">{1}</span></span><span class=\"diffstat\"><span class=\"a\">+{2}</span>\
         <span class=\"d\">−{3}</span></span></summary>{body}</details>",
        esc(path),
        tags.join(" "),
        f.add,
        f.del
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_git() {
        assert_eq!(name("\"a/\\303\\251\\\"\\t.txt\""), "a/é\"\t.txt");
        assert_eq!(side_name("a/x y.txt\t").as_deref(), Some("x y.txt"));
        assert_eq!(side_name("/dev/null"), None);
        assert_eq!(git_name("a/x b/y b/x b/y"), "x b/y");
        assert_eq!(git_name("\"a/\\303\\251\" \"b/\\303\\251\""), "é");
    }

    #[test]
    fn lines_that_look_like_headings_are_lines() {
        let raw = "diff --git a/q.sql b/q.sql\nindex 1..2 100644\n--- a/q.sql\n+++ b/q.sql\n@@ -1,3 +1,2 @@\n--- one\n-diff --git a/x b/x\n+++ two\n same\n\\ No newline at end of file\ndiff --git a/e b/e\nnew file mode 100644\nindex 0..1\n";
        let f = parse(raw);
        assert_eq!(f.len(), 2);
        let rows: Vec<_> = f[0].rows[1..].iter().map(|r| (r.kind, r.old, r.new, r.text)).collect();
        assert_eq!(
            rows,
            [
                (Kind::Del, 1, 0, "-- one"),
                (Kind::Del, 2, 0, "diff --git a/x b/x"),
                (Kind::Add, 0, 1, "++ two"),
                (Kind::Same, 3, 2, "same"),
                (Kind::Meta, 0, 0, "\\ No newline at end of file"),
            ]
        );
        assert_eq!((f[0].add, f[0].del, f[1].path(Side::New)), (1, 2, "e"));
    }

    #[test]
    fn parts_hold_every_line_once_and_keep_to_the_limits() {
        let long = "é".repeat(LINE + 7);
        let mut raw = String::new();
        for (n, lines) in [(0, 2500), (1, 0), (2, 1), (3, 994), (4, 3000)] {
            raw.push_str(&format!("diff --git a/f{n} b/f{n}\n"));
            if lines > 0 {
                raw.push_str(&format!("--- /dev/null\n+++ b/f{n}\n@@ -0,0 +1,{lines} @@\n"));
            }
            for l in 0..lines {
                raw.push_str(&if n == 2 { format!("+{long}\n") } else { format!("+{}\n", "x".repeat(l % 300)) });
            }
        }
        let files = parse(&raw);
        let parts = split(&files);
        let mut next = vec![0; files.len()];
        for c in &parts {
            assert!(c.iter().map(|p| p.rows.len() + FILE_ROWS).sum::<usize>() <= ROWS + FILE_ROWS);
            let bytes = c.iter().flat_map(|p| &files[p.file].rows[p.rows.clone()]).map(|r| r.text.len()).sum::<usize>();
            assert!(bytes <= BYTES, "{bytes}");
            for p in c {
                assert_eq!(p.rows.start, next[p.file]);
                next[p.file] = p.rows.end;
            }
        }
        assert_eq!(next, files.iter().map(|f| f.rows.len()).collect::<Vec<_>>());
        let order: Vec<usize> = parts.iter().flatten().map(|p| p.file).collect();
        assert!(order.is_sorted());
        let whole: String = files[2].rows[1..].iter().map(|r| r.text).collect();
        assert_eq!(whole, long);
        assert!(files[2].rows[1..].iter().all(|r| r.new == 1));
    }
}

//! What the languages of [`crate::lang::Strict`] ask of a merge beyond the shared algorithm of `lib.rs`. Their
//! syntax holds more that a merge by names can get wrong (overloads, preprocessor branches, sections of a class), so
//! a merge is given up, and the line merge's result stands, whenever one of these does not hold:
//!
//! - the three versions parse without an error and hold no conflict markers ([`form`], [`readable`]);
//! - every declaration of a list has a name of its own, or its namesakes line up in all three ([`unambiguous`]);
//! - every order one side gives and the other did not change is kept, and nothing is put next to something it could
//!   depend on in an order nobody wrote ([`arrange`]);
//! - two sides did not give one name to two things ([`arrange`], [`crossed`]);
//! - after parsing the result again, every declaration and comment is there once, in its scope, as the side that
//!   changed it wrote it ([`preserved`]).

use super::{Body, Chunk, File, More, content, file, items, line_start, merge3, share, squash};
use crate::lang::{Added, Lang, Role, Strict, text};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Parser, Tree};

// ---------- the text of the three versions ----------

/// A byte order mark and CRLF line ends, alike in all three versions: put aside for the merge.
pub(crate) struct Form {
    bom: bool,
    crlf: bool,
    /// Markdown: some version does not end its last line, which its grammar takes for an error. Whether the merge does.
    last_line: Option<bool>,
}

impl Form {
    pub fn differs(&self) -> bool {
        self.bom || self.crlf || self.last_line.is_some()
    }
    pub fn strip(&self, s: &str) -> String {
        let s = if self.bom { s.trim_start_matches('\u{feff}') } else { s };
        let mut s = if self.crlf { s.replace("\r\n", "\n") } else { s.to_string() };
        if self.last_line.is_some() && !s.ends_with('\n') {
            s.push('\n');
        }
        s
    }
    pub fn restore(&self, s: &str) -> String {
        let s = if self.last_line == Some(false) { s.strip_suffix('\n').unwrap_or(s) } else { s };
        let s = if self.crlf { s.replace('\n', "\r\n") } else { s.to_string() };
        if self.bom { format!("\u{feff}{s}") } else { s }
    }
}

/// The form of the three versions, or why no merge of them can be sure of its text.
pub(crate) fn form(lang: Lang, texts: [&str; 3]) -> Result<Form, String> {
    let marker = |l: &str| {
        ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
            .iter()
            .any(|m| l.strip_prefix(m).is_some_and(|r| r.trim_end().is_empty() || r.starts_with(' ')))
    };
    for s in texts {
        if s.contains('\0') {
            return Err("a version holds a NUL byte".into());
        }
        if s.lines().any(marker) {
            return Err("a version already holds conflict markers".into());
        }
    }
    let ends = texts.map(|s| (s.matches("\r\n").count(), s.matches('\n').count(), s.matches('\r').count()));
    if ends.iter().any(|(crlf, _, cr)| crlf != cr) {
        return Err("a version holds a lone carriage return".into());
    }
    let crlf = ends.iter().any(|e| e.0 > 0);
    if crlf && ends.iter().any(|(crlf, lf, _)| crlf != lf) {
        return Err("the versions mix CRLF and LF line ends".into());
    }
    let boms = texts.map(|s| s.starts_with('\u{feff}'));
    if boms.iter().any(|b| *b != boms[0]) {
        return Err("only some versions start with a byte order mark".into());
    }
    let ended = texts.map(|s| s.is_empty() || s.ends_with('\n'));
    let cut = lang == Lang::Markdown && ended.contains(&false);
    let last_line = cut.then(|| wanted(ended[0], ended[1], ended[2]).unwrap_or(true));
    Ok(Form { bom: boms[0], crlf, last_line })
}

/// The three versions parse without an error, read as this language, and their directives pair up.
pub(crate) fn readable(lang: Lang, versions: [(&Tree, &File); 3]) -> Result<(), String> {
    fn stray(l: &[Chunk]) -> bool {
        l.iter().any(|c| match &c.body {
            Body::Leaf(s) => s.starts_with("#if") || s.starts_with("#el") || s.starts_with("#endif"),
            Body::Container { members, .. } => stray(members),
        })
    }
    for ((tree, f), who) in versions.into_iter().zip(["base", "ours", "theirs"]) {
        let n = super::errors(tree);
        if n > 0 || tree.root_node().has_error() {
            return Err(format!("{who} does not parse ({} syntax errors)", n.max(1)));
        }
        if lang.strict().is_some_and(|s| (s.misread)(tree.root_node())) {
            return Err(format!("{who} does not read as {}", lang.name()));
        }
        if lang == Lang::Swift && stray(&f.members) {
            return Err(format!("the #if directives of {who} do not pair up around declarations"));
        }
    }
    let count = |f: &File| f.members.iter().filter(|c| c.key.starts_with("namespace")).count();
    let spaces = versions.map(|(_, f)| count(f));
    if lang == Lang::Php && spaces.iter().any(|n| *n != spaces[0]) && spaces.iter().any(|n| *n > 1) {
        return Err("the versions divide the file into different namespaces".into());
    }
    let [b, o, t] = versions.map(|(_, f)| f.members.as_slice());
    crossed(b, o, t)
}

/// The grammar to read a file with that more than one can read (`.h`): the only one that reads all three versions
/// without an error, or, when several do, the first of them, given that they agree on where every declaration
/// starts and ends and on which declarations of the three versions are the same one.
pub(crate) fn choose(langs: &[Lang], versions: [&str; 3]) -> Result<Lang, String> {
    let read = |lang: Lang| -> Option<[File; 3]> {
        let mut p = Parser::new();
        p.set_language(&lang.grammar()?).ok()?;
        let mut one = |s: &str| {
            let tree = p.parse(s, None)?;
            let bad = tree.root_node().has_error() || lang.strict().is_some_and(|s| (s.misread)(tree.root_node()));
            (!bad).then(|| file(lang, s, &tree))
        };
        Some([one(versions[0])?, one(versions[1])?, one(versions[2])?])
    };
    let read: Vec<(Lang, [File; 3])> = langs.iter().filter_map(|l| Some((*l, read(*l)?))).collect();
    let Some(((first, a), rest)) = read.split_first() else {
        let names: Vec<&str> = langs.iter().map(|l| l.name()).collect();
        return Err(format!("no grammar of {} reads all three versions", names.join(", ")));
    };
    for (lang, b) in rest {
        let (mut to, mut from) = (HashMap::new(), HashMap::new());
        let same = a.iter().zip(b).all(|(x, y)| agree(&x.members, &y.members, "", "", &mut to, &mut from));
        if !same {
            return Err(format!("{} and {} read this header differently", first.name(), lang.name()));
        }
    }
    Ok(*first)
}

/// Whether two readings of one text cut it alike, and a name in one is always the same name in the other.
fn agree<'a>(
    x: &'a [Chunk],
    y: &'a [Chunk],
    px: &str,
    py: &str,
    to: &mut HashMap<String, String>,
    from: &mut HashMap<String, String>,
) -> bool {
    x.len() == y.len()
        && x.iter().zip(y).all(|(a, b)| {
            let (ka, kb) = (format!("{px}/{}", a.key), format!("{py}/{}", b.key));
            let paired = to.entry(ka.clone()).or_insert_with(|| kb.clone()) == &kb
                && from.entry(kb.clone()).or_insert_with(|| ka.clone()) == &ka;
            paired
                && a.anon == b.anon
                && a.text() == b.text()
                && match (&a.body, &b.body) {
                    (Body::Container { members: ma, .. }, Body::Container { members: mb, .. }) => {
                        agree(ma, mb, &ka, &kb, to, from)
                    }
                    (Body::Leaf(_), Body::Leaf(_)) => true,
                    _ => false,
                }
        })
}

// ---------- cutting ----------

/// The children of `parent`, those of the nodes that only hold a part of the list ([`Strict::flat`]) in their stead,
/// without the closing bracket where the grammar makes it a node with a name.
pub(crate) fn kids<'t>(s: &Strict, parent: Node<'t>) -> Vec<Node<'t>> {
    let mut out = vec![];
    for k in (0..parent.child_count()).filter_map(|i| parent.child(i)) {
        if s.flat.contains(&k.kind()) {
            out.extend(kids(s, k));
        } else if k.kind() != "block_end" {
            out.push(k);
        }
    }
    out
}

/// The declaration at `kids[at]` goes on in later nodes ([`Strict::cluster`]), comments and attributes between them:
/// the index of the last one, and where it ends.
pub(crate) fn cluster(lang: Lang, s: &Strict, kids: &[Node], at: usize, src: &[u8]) -> Option<(usize, usize)> {
    let key = (s.cluster)(kids[at], src)?;
    let mut last = None;
    for (i, k) in kids.iter().enumerate().skip(at + 1) {
        if (s.cluster)(*k, src).as_ref() == Some(&key) {
            last = Some((i, k.end_byte()));
        } else if k.is_named() && !matches!(lang.role(*k, src), Role::Trivia) {
            break;
        }
    }
    last
}

fn comment(n: Node) -> bool {
    n.kind().contains("comment")
}

/// Whether nothing but blanks stands between `at` and the end of its line.
fn ends_line(src: &str, at: usize) -> bool {
    src[at..].split('\n').next().is_none_or(|l| l.trim().is_empty())
}

/// Where the declaration that ends at `end` ends with the comment behind it on its line.
pub(crate) fn line_comment(src: &str, after: &[Node], end: usize) -> usize {
    let mut at = end;
    for n in after {
        if n.start_byte() < at {
            continue;
        }
        if src[at..n.start_byte()].contains('\n') || !(comment(*n) || !n.is_named()) {
            break;
        }
        if comment(*n) {
            at = n.end_byte();
        } else if !matches!(n.kind(), ";" | ",") {
            break;
        }
    }
    if at > end && ends_line(src, at) { src[..at].trim_end().len() } else { end }
}

/// Where a Scala declaration really ends. A body by indentation goes on to the next token in the grammar, so it holds
/// the comments of the declaration below; those stand no deeper than the declaration itself.
pub(crate) fn without_next_comments(src: &str, decl: Node, end: usize) -> usize {
    let line = |at: usize| src[..at].rfind('\n').map_or(0, |i| i + 1);
    let lead = |at: usize| src[line(at)..].len() - src[line(at)..].trim_start_matches([' ', '\t']).len();
    let own = lead(decl.start_byte());
    let mut end = end;
    loop {
        end = decl.start_byte() + src[decl.start_byte()..end].trim_end().len();
        let mut n = decl;
        let last = loop {
            let kids = (0..n.child_count()).rev().filter_map(|i| n.child(i));
            match kids.into_iter().find(|k| k.start_byte() < end && k.start_byte() < k.end_byte()) {
                Some(k) if comment(k) => break Some(k),
                Some(k) => n = k,
                None => break None,
            }
        };
        let Some(c) = last else { return end };
        let at = c.start_byte();
        if at != line(at) + lead(at) || lead(at) > own {
            return end;
        }
        end = at;
    }
}

/// Where the members of `body` start: behind its opening brace, directive line or enum entries, and the comment on
/// that line. `None` when the body cannot be merged member by member: it holds only what belongs to its header.
pub(crate) fn members_start(lang: Lang, src: &str, body: Node) -> Option<usize> {
    let kids: Vec<Node> = (0..body.child_count()).filter_map(|i| body.child(i)).collect();
    let (mut open, mut header, mut members) = (body.start_byte(), false, 0);
    for k in &kids {
        if matches!(k.kind(), "}" | "#endif" | "end" | "block_end") {
            break;
        }
        if lang.header_part(body, *k) {
            header = true;
            open = k.end_byte();
        } else if comment(*k) {
            continue;
        } else if k.is_named() {
            members += 1;
            break;
        } else if !text(*k, src.as_bytes()).trim().is_empty() {
            open = k.end_byte();
        }
    }
    if members == 0 && header && body.kind().starts_with("enum") {
        return None;
    }
    let inside: Vec<Node> = kids.into_iter().filter(|k| k.start_byte() >= open && k.is_named()).collect();
    // a body that begins with its first member (indentation, no bracket): the line of that member is its own
    if open == body.start_byte() && inside.first().is_some_and(|k| k.start_byte() == open) {
        return Some(line_start(src, open, 0));
    }
    Some(after_opening(src, open, &inside, body.end_byte()))
}

/// The start of the first of `kids`, or of its line, behind an opening that ends at `open`.
fn after_opening(src: &str, open: usize, kids: &[Node], end: usize) -> usize {
    let mut at = open;
    for k in kids {
        let between = &src[at..k.start_byte()];
        if comment(*k) && !between.contains('\n') && ends_line(src, k.end_byte()) {
            at = src[..k.end_byte()].trim_end().len();
            continue;
        }
        return line_start(src, k.start_byte(), at);
    }
    // nothing there: behind the line break
    let rest = &src[at..end];
    match rest.find('\n') {
        Some(i) if rest[..i].trim().is_empty() => at + i + 1,
        _ => at,
    }
}

/// Where, in the text of declaration `n`, the line ends on which its body opens; its whole length without a body.
pub(crate) fn signature_end(src: &str, n: Node, end: usize) -> usize {
    fn body(n: Node) -> Option<Node> {
        n.child_by_field_name("body").or_else(|| {
            let mut kids = (0..n.named_child_count()).filter_map(|i| n.named_child(i));
            let holds = ["function_body", "compound_statement", "block", "do_block"];
            match n.kind() {
                "template_declaration" => kids.next_back().and_then(body),
                "member_declaration" => kids.next().and_then(body),
                // `f <- function(x) { ... }`
                "binary_operator" => n.child_by_field_name("rhs").and_then(body),
                _ => kids.find(|c| holds.contains(&c.kind())),
            }
        })
    }
    let all = end - n.start_byte();
    let Some(b) = body(n) else { return all };
    src[b.start_byte()..end].find('\n').map_or(all, |i| b.start_byte() - n.start_byte() + i + 1)
}

/// How far the prefix of the first declaration is the file's header: up to the last blank line between comments (not
/// inside one).
pub(crate) fn header_end(lang: Lang, src: &str, root: Node, prefix: usize) -> Option<usize> {
    // `#!` counts only as the first line: it stays there, whatever becomes of the declaration below it
    let first = |c: Node| matches!(c.kind(), "comment" | "script_tag") && src.starts_with("#!");
    let mut ends: Option<usize> = root.child(0).filter(|c| first(*c)).and_then(|_| src.find('\n')).map(|i| i + 1);
    let mut at = 0;
    let mut gap = |from: usize, to: usize| {
        if let Some(i) = src[from..to].rfind("\n\n") {
            ends = Some(from + i + 2);
        }
    };
    for i in 0..root.child_count() {
        let Some(c) = root.child(i).filter(|c| c.start_byte() < prefix) else { break };
        if !matches!(lang.role(c, src.as_bytes()), Role::Trivia) {
            break;
        }
        gap(at, c.start_byte());
        at = c.end_byte();
    }
    if at < prefix {
        gap(at, prefix);
    }
    ends
}

/// What separates the first declaration of a list from the next: used when another one is put in front of it.
pub(crate) fn set_gap(l: &mut [Chunk]) {
    let gap = match l {
        [_, second, ..] => {
            let breaks = second.prefix.chars().take_while(|c| c.is_whitespace()).filter(|c| *c == '\n').count();
            "\n".repeat(breaks.max(1))
        }
        [only] if only.body.render().contains('\n') => "\n\n".into(),
        _ => "\n".into(),
    };
    if let Some(m) = l.first_mut().and_then(|c| c.more.as_mut()) {
        m.gap = gap;
    }
}

/// Whether `next` cannot follow `before` on one line: a directive needs its own, a line comment ends with its.
pub(crate) fn needs_line(before: &str, next: &str) -> bool {
    let last = before.rsplit('\n').next().unwrap_or("");
    !last.is_empty()
        && (next.trim_start().starts_with('#') || last.trim_start().starts_with('#') || last.contains("//"))
}

/// Names that depend on what stands around a declaration.
pub(crate) struct Names {
    lang: Lang,
    /// The file has several `namespace X;` (PHP): the one in force, else nothing.
    several: bool,
    space: Option<String>,
    regions: Vec<String>,
}

impl Names {
    pub fn new(lang: Lang, kids: &[Node], _: &[u8]) -> Names {
        let bare = |n: &&Node| n.kind() == "namespace_definition" && n.child_by_field_name("body").is_none();
        let several = lang == Lang::Php && kids.iter().filter(bare).count() > 1;
        Names { lang, several, space: None, regions: vec![] }
    }

    pub fn of(&mut self, key: String, n: Node, src: &[u8]) -> String {
        if self.several {
            if n.kind() == "namespace_definition" {
                let name = n.child_by_field_name("name").map(|x| squash(text(x, src))).unwrap_or_default();
                self.space = Some(name.clone());
                return format!("namespace {name}");
            }
            return match &self.space {
                Some(s) => format!("{key} in {s}"),
                None => key,
            };
        }
        if self.lang == Lang::CSharp {
            // an `#endregion` is known by the region it ends
            match n.kind() {
                "preproc_region" => self.regions.push(key.clone()),
                "preproc_endregion" => {
                    return format!("#endregion of {}", self.regions.pop().unwrap_or_default());
                }
                _ => {}
            }
        }
        key
    }
}

/// Swift's `#if` ... `#endif` among neighbouring nodes, by index.
pub(crate) struct Group {
    pub key: String,
    /// The `#if`, `#elseif` and `#else` nodes.
    parts: Vec<usize>,
    /// The `#endif`.
    pub close: usize,
}

impl Group {
    /// The group that starts at `kids[at]`, when one does and it is closed.
    pub fn at(lang: Lang, kids: &[Node], at: usize, src: &[u8]) -> Option<Group> {
        let word = |i: usize| {
            let n = kids[i];
            let t = if n.kind() == "directive" { text(n, src) } else { "" };
            t.trim_start_matches('#').split(|c: char| !c.is_alphabetic()).next().unwrap_or("")
        };
        if lang != Lang::Swift || word(at) != "if" {
            return None;
        }
        let (mut parts, mut depth) = (vec![at], 0);
        for i in at + 1..kids.len() {
            match word(i) {
                "if" => depth += 1,
                "endif" if depth == 0 => {
                    return Some(Group { key: squash(text(kids[at], src)), parts, close: i });
                }
                "endif" => depth -= 1,
                "else" | "elseif" if depth == 0 => parts.push(i),
                _ => {}
            }
        }
        None
    }

    pub fn end(&self, kids: &[Node]) -> usize {
        kids[self.close].end_byte()
    }

    /// The branches as nested scopes (`#else` is the last member of what it belongs to, as in the C grammars), and
    /// where the group ends.
    pub fn cut(&self, lang: Lang, src: &str, kids: &[Node]) -> (Body, usize) {
        let (body, end) = self.branch(lang, src, kids, 0);
        let close = self.end(kids);
        let body = match body {
            Body::Container { header, members, .. } => {
                Body::Container { header, members, footer: src[end..close].to_string() }
            }
            leaf => leaf,
        };
        (body, close)
    }

    fn branch(&self, lang: Lang, src: &str, kids: &[Node], n: usize) -> (Body, usize) {
        let open = kids[self.parts[n]];
        let until = self.parts.get(n + 1).copied().unwrap_or(self.close);
        let inside = &kids[self.parts[n] + 1..until];
        let named: Vec<Node> = inside.iter().copied().filter(|k| k.is_named()).collect();
        let start = after_opening(src, open.end_byte(), &named, kids[until].start_byte());
        let (mut members, mut end) = items(lang, src, inside, start);
        if n + 1 < self.parts.len() {
            let alt = kids[until];
            let (body, alt_end) = self.branch(lang, src, kids, n + 1);
            let more = More { split: 0, gap: "\n".into(), slot: None, label: false };
            members.push(Chunk {
                key: squash(text(alt, src.as_bytes())),
                anon: false,
                first: members.is_empty(),
                prefix: src[end..alt.start_byte()].to_string(),
                body,
                more: Some(Box::new(more)),
            });
            end = alt_end;
        }
        (Body::Container { header: src[open.start_byte()..start].to_string(), members, footer: String::new() }, end)
    }
}

// ---------- matching ----------

/// `key` without its number among namesakes.
fn plain(key: &str) -> &str {
    match key.rsplit_once(" #") {
        Some((k, n)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => k,
        _ => key,
    }
}

/// A branch of `#if`.
pub(crate) fn conditional(key: &str) -> bool {
    key.starts_with("#if") || key.starts_with("#el")
}

fn label(c: &Chunk) -> bool {
    c.more.as_ref().is_some_and(|m| m.label)
}

/// What names an element of a list: the key it has as a declaration, else its text.
pub(crate) fn element_key(lang: Lang, n: Node, src: &[u8]) -> String {
    match lang.role(n, src) {
        Role::Entity(k) | Role::Container(k, _) => k,
        _ => match n.child_by_field_name("name").or_else(|| n.named_child(0)) {
            Some(x) if n.kind().starts_with("enum") => text(x, src).to_string(),
            _ => squash(text(n, src)),
        },
    }
}

/// The value an enumerator is given.
pub(crate) fn value<'a>(n: Node, src: &'a [u8]) -> Option<&'a str> {
    let given = || (0..n.named_child_count()).filter_map(|i| n.named_child(i)).find(|c| c.kind() == "value_arguments");
    let v = n.child_by_field_name("value").or_else(|| n.child_by_field_name("arguments")).or_else(given)?;
    (n.kind().starts_with("enum")).then(|| text(v, src))
}

fn slot(c: &Chunk) -> Option<&(String, bool)> {
    c.more.as_ref().and_then(|m| m.slot.as_ref())
}

/// Declarations of one name in one list are matched by their number only when every version has as many of them and
/// each still looks like the one of its number.
pub(crate) fn unambiguous(b: &[Chunk], o: &[Chunk], t: &[Chunk]) -> Result<(), String> {
    fn named(l: &[Chunk]) -> HashMap<&str, Vec<&Chunk>> {
        let mut m: HashMap<&str, Vec<&Chunk>> = HashMap::new();
        for c in l.iter().filter(|c| !c.anon && !label(c)) {
            m.entry(plain(&c.key)).or_default().push(c);
        }
        m
    }
    let (nb, no, nt) = (named(b), named(o), named(t));
    let none = vec![];
    let mut keys: Vec<&str> = nb.keys().chain(no.keys()).chain(nt.keys()).copied().collect();
    keys.sort_unstable();
    for k in keys {
        let [cb, co, ct] = [&nb, &no, &nt].map(|m| m.get(k).unwrap_or(&none));
        if cb.len().max(co.len()).max(ct.len()) < 2 {
            continue;
        }
        let like = |x: &Vec<&Chunk>| {
            x.len() == cb.len()
                && x.iter()
                    .zip(cb)
                    .all(|(a, z)| squash(&a.text()) == squash(&z.text()) || share(&z.text(), &a.text()) >= 0.5)
        };
        if !like(co) || !like(ct) {
            return Err(format!("{k} is declared more than once: it is not clear which is which"));
        }
    }
    Ok(())
}

/// The words of an import, without what every file name ends with: `import a.B as C` is `import a B as C`.
fn path(c: &Chunk) -> Vec<String> {
    let text = c.body.render();
    let code = text.split("//").next().unwrap_or(&text).to_string();
    let mut words: Vec<String> =
        code.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).map(String::from).collect();
    if words.len() > 2 && words.last().is_some_and(|w| ["h", "hpp", "hh", "hxx"].contains(&w.as_str())) {
        words.pop();
    }
    words
}

/// An import is known by all of its text, so one side changing it (its alias, its module, its last name) looks like
/// an import removed and another one added. The other side removing that import, or changing it to something else, is
/// no agreement to remove it.
pub(crate) fn edited_imports(b: &[Chunk], o: &[Chunk], t: &[Chunk]) -> Result<(), String> {
    let at = |l: &[Chunk], k: &str| l.iter().position(|c| c.key == k);
    // what stands in `x` where `b[i]` stood, and is an edit of it
    let edit = |x: &[Chunk], i: usize| -> Option<String> {
        let from = b[..i].iter().rev().find_map(|c| at(x, &c.key)).map_or(0, |p| p + 1);
        let to = b[i + 1..].iter().find_map(|c| at(x, &c.key)).unwrap_or(x.len());
        let old = path(&b[i]);
        let like = |c: &&Chunk| {
            let new = path(c);
            let (on, nn) = (old.len(), new.len());
            on > 1 && nn > 1 && (old[on - 1] == new[nn - 1] || (on > 2 && old[..on - 1] == new[..nn - 1]))
        };
        x.get(from..to)?.iter().filter(|c| import(c) && at(b, &c.key).is_none()).find(like).map(|c| c.key.clone())
    };
    for (i, z) in b.iter().enumerate().filter(|(_, z)| import(z)) {
        if at(o, &z.key).is_some() || at(t, &z.key).is_some() {
            continue;
        }
        let (x, y) = (edit(o, i), edit(t, i));
        // the same edit on both sides, wherever the other put it, is one
        let alone = |e: &Option<String>, other: &[Chunk]| e.as_ref().is_some_and(|k| at(other, k).is_none());
        if alone(&x, t) || alone(&y, o) {
            return Err(format!("{} was changed on one side, and changed otherwise or removed on the other", z.key));
        }
    }
    Ok(())
}

/// Both sides changed statements: each run of them must still stand behind the same declaration, and what one side
/// wrote at the end of a run must not meet a declaration the other put right behind it whose order matters.
pub(crate) fn same_runs(s: &Strict, b: &[Chunk], o: &[Chunk], t: &[Chunk]) -> Result<(), String> {
    let at = |l: &[Chunk], k: &str| l.iter().position(|c| c.key == k);
    let end = |c: &Chunk| c.body.render().lines().map(squash).rfind(|l| !l.is_empty());
    for z in b.iter().filter(|c| c.key.starts_with(RUN)) {
        let (Some(i), Some(j)) = (at(o, &z.key), at(t, &z.key)) else {
            return Err(format!("{} moved while both sides changed statements", z.key));
        };
        for (x, y, j) in [(&o[i], t, j), (&t[j], o, i)] {
            if end(x) == end(z) {
                continue;
            }
            let run = Added { key: x.key.clone(), anon: true, text: x.body.render() };
            for new in y[j + 1..].iter().take_while(|c| at(b, &c.key).is_none()) {
                if !new.key.starts_with(RUN) && !((s.apart)(&run, &added(new)) && !runs_too(new)) {
                    return Err(format!("the order of {} and {}, which the other side adds, matters", z.key, new.key));
                }
            }
        }
    }
    Ok(())
}

/// What the key of a run of statements starts with (`lib.rs`, `runs`).
pub(crate) const RUN: &str = "the statements ";

/// A declaration that is computed where it stands, as statements are.
fn runs_too(c: &Chunk) -> bool {
    c.anon || ["field ", "property ", "var "].iter().any(|w| c.key.starts_with(w))
}

/// A name added by both sides, by one of them inside a branch of `#if` and by the other outside it or in another.
fn crossed(b: &[Chunk], o: &[Chunk], t: &[Chunk]) -> Result<(), String> {
    fn walk<'a>(l: &'a [Chunk], scope: &str, cond: &str, out: &mut HashMap<String, (HashSet<String>, &'a str)>) {
        for c in l {
            let is_cond = conditional(&c.key);
            if let Body::Container { members, .. } = &c.body {
                let (s, d) = match is_cond {
                    true => (scope.to_string(), format!("{cond}/{}", c.key)),
                    false => (format!("{scope}/{}", c.key), cond.to_string()),
                };
                walk(members, &s, &d, out);
            }
            if !c.anon && !label(c) && !c.key.starts_with('#') && !c.key.starts_with("import ") {
                let at = out.entry(format!("{scope}/{}", plain(&c.key))).or_insert_with(|| (HashSet::new(), &c.key));
                at.0.insert(cond.to_string());
            }
        }
    }
    let all = |l| {
        let mut m = HashMap::new();
        walk(l, "", "", &mut m);
        m
    };
    let (ab, ao, at) = (all(b), all(o), all(t));
    for (k, (conds, name)) in &ao {
        if !ab.contains_key(k) && at.get(k).is_some_and(|(c, _)| c != conds) {
            return Err(format!("both sides add {name}, under different conditions"));
        }
    }
    Ok(())
}

/// The name of what a key declares, without its kind and signature.
fn simple(key: &str) -> &str {
    let name = key.split('(').next().unwrap_or(key);
    name.rsplit([' ', '.', ':', '>']).next().unwrap_or(name)
}

/// The signature of a chunk's text and the rest.
fn parts(c: &Chunk) -> [String; 3] {
    let body = c.body.render();
    let at = c.more.as_ref().map_or(body.len(), |m| m.split.min(body.len()));
    let at = if body.is_char_boundary(at) { at } else { body.len() };
    [c.prefix.clone(), body[..at].to_string(), body[at..].to_string()]
}

/// `lib.rs`'s `moves` for these languages: the new declaration has the kind of the old one and holds nearly all of
/// its body (half of it, when it kept its name: a changed signature), and only one does.
pub(crate) fn moves(b: &[Chunk], x: &[Chunk], y: &[Chunk]) -> Result<HashMap<String, String>, String> {
    let has = |l: &[Chunk], k: &str| l.iter().any(|c| c.key == k);
    let leaf = |c: &Chunk| !c.anon && matches!(c.body, Body::Leaf(_)) && !c.key.starts_with('#');
    let word = |c: &Chunk| c.key.split([' ', '(']).next().unwrap_or("").to_string();
    let mut out: HashMap<String, String> = HashMap::new();
    for z in b.iter().filter(|z| leaf(z)) {
        let Some(zy) = y.iter().find(|c| c.key == z.key) else { continue };
        let body = &parts(z)[2];
        if !leaf(zy) || zy.text() == z.text() || content(body).len() < 2 {
            continue;
        }
        if x.iter().find(|c| c.key == z.key).is_some_and(|zx| share(&z.text(), &zx.text()) >= 0.5) {
            continue;
        }
        let enough = |n: &Chunk| {
            let half = simple(&n.key) == simple(&z.key);
            share(body, &n.text()) >= if half { 0.5 } else { 0.8 }
        };
        let new = |n: &&Chunk| leaf(n) && word(n) == word(z) && !has(b, &n.key) && !has(y, &n.key) && enough(n);
        match x.iter().filter(new).collect::<Vec<_>>()[..] {
            [] => {}
            [n] if !out.values().any(|k| *k == n.key) => {
                out.insert(z.key.clone(), n.key.clone());
            }
            [n, ..] => return Err(format!("it is not clear what {} became ({}?)", z.key, n.key)),
        }
    }
    Ok(out)
}

fn words(s: &str) -> HashSet<&str> {
    s.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.starts_with(|c: char| c.is_alphabetic() || c == '_'))
        .collect()
}

/// A declaration's comments, signature and body merged each on their own, when all three merge cleanly. An error
/// when one side took a name out of the signature that a line the other side wrote in the body uses.
pub(crate) fn merge_parts(b: &Chunk, o: &Chunk, t: &Chunk, what: &str) -> Result<Option<String>, String> {
    let (pb, po, pt) = (parts(b), parts(o), parts(t));
    let mut out = String::new();
    for i in 0..3 {
        match merge3(&pb[i], &po[i], &pt[i]) {
            Some(s) => out.push_str(&s),
            None => return Ok(None),
        }
    }
    for (x, y) in [(&po, &pt), (&pt, &po)] {
        let (old, new) = (words(&pb[1]), words(&x[1]));
        let had: HashSet<&str> = pb[2].lines().map(str::trim).collect();
        let written: Vec<&str> = y[2].lines().map(str::trim).filter(|l| !had.contains(l)).collect();
        if let Some(w) = old.difference(&new).find(|w| written.iter().any(|l| words(l).contains(*w))) {
            return Err(format!("one side took {w} out of the signature of {what}, the other uses it in the body"));
        }
    }
    Ok(Some(out))
}

// ---------- order ----------

/// The merged list: ours' order (theirs', when only theirs moved something), the other side's additions behind the
/// declaration they follow there, ours first. An error when that breaks an order that means something.
pub(crate) fn arrange(
    s: &Strict,
    b: &[Chunk],
    o: &[Chunk],
    t: &[Chunk],
    decided: &HashMap<String, Option<Chunk>>,
) -> Result<Vec<Chunk>, String> {
    let has = |l: &[Chunk], k: &str| l.iter().any(|c| c.key == k);
    let kept = |c: &Chunk| decided.get(&c.key).and_then(|d| d.clone());
    let common = |l: &[Chunk]| -> Vec<String> {
        let all = l.iter().filter(|c| has(b, &c.key) && has(o, &c.key) && has(t, &c.key));
        all.map(|c| c.key.clone()).collect()
    };
    let (cb, co, ct) = (common(b), common(o), common(t));
    if co != cb && ct != cb && co != ct {
        return Err("both sides moved declarations, in different ways".into());
    }
    let by_ours = co != cb || ct == cb;
    let (main, other) = if by_ours { (o, t) } else { (t, o) };
    let mut out: Vec<Chunk> = main.iter().filter_map(kept).collect();
    let own = |c: &Chunk| !has(other, &c.key) && !has(b, &c.key) && !label(c) && !c.key.starts_with("#el");
    // ours' additions come first: past them when they stand in the list already
    let past = |out: &[Chunk], mut at: usize| {
        while by_ours && out.get(at).is_some_and(own) {
            at += 1;
        }
        at
    };
    let mut at = past(&out, 0);
    for c in other {
        if let Some(i) = out.iter().position(|x| x.key == c.key) {
            // what both sides add says where the next one goes only when they add it at the same place
            if has(b, &c.key) || (i >= at && !out[at..i].iter().any(|x| has(b, &x.key))) {
                at = past(&out, i + 1);
            }
        } else if !has(main, &c.key)
            && let Some(k) = kept(c)
        {
            out.insert(at, k);
            at += 1;
        }
    }
    in_order(s, b, o, t, &out)?;
    one_value(b, o, t)?;
    apart(s, b, o, t, &out)?;
    one_name(b, o, t, &out)?;
    Ok(out)
}

fn added(c: &Chunk) -> Added {
    Added { key: c.key.clone(), anon: c.anon, text: c.body.render() }
}

fn import(c: &Chunk) -> bool {
    c.key.starts_with("import ")
}

fn free(s: &Strict, c: &Chunk) -> bool {
    !c.anon && !label(c) && s.free.contains(&c.key.split([' ', '(']).next().unwrap_or(""))
}

/// Every two declarations stand in the order the side that wrote or changed it gives them, unless both are of a kind
/// whose order means nothing.
fn in_order(s: &Strict, b: &[Chunk], o: &[Chunk], t: &[Chunk], out: &[Chunk]) -> Result<(), String> {
    let at =
        |l: &[Chunk]| -> HashMap<String, usize> { l.iter().enumerate().map(|(i, c)| (c.key.clone(), i)).collect() };
    let (pb, po, pt) = (at(b), at(o), at(t));
    let sorted = |p: &HashMap<String, usize>| {
        out.iter().filter_map(|c| p.get(&c.key).copied()).try_fold(None, |last, i| match last {
            Some(l) if l > i => Err(()),
            _ => Ok(Some(i)),
        })
    };
    if sorted(&po).is_ok() && sorted(&pt).is_ok() {
        return Ok(());
    }
    let places: Vec<[Option<usize>; 3]> = out.iter().map(|c| [&pb, &po, &pt].map(|p| p.get(&c.key).copied())).collect();
    for (j, y) in out.iter().enumerate() {
        for (i, x) in out[..j].iter().enumerate() {
            if (free(s, x) && free(s, y)) || (import(x) && import(y) && (s.apart)(&added(x), &added(y))) {
                continue;
            }
            let before = |v: usize| Some(places[i][v]? < places[j][v]?);
            let want = match (before(1), before(2)) {
                (None, None) => continue,
                (Some(w), None) | (None, Some(w)) => w,
                (Some(p), Some(q)) if p == q => p,
                // the sides differ: the one that changed it
                (Some(p), Some(_)) => match before(0) {
                    Some(z) if p == z => !p,
                    Some(_) => p,
                    None => return Err(format!("both sides add {} and {}, in different orders", x.key, y.key)),
                },
            };
            if !want {
                return Err(format!("the merge would put {} in front of {}, which a side has after it", x.key, y.key));
            }
        }
    }
    Ok(())
}

/// What a declaration is to the preprocessor.
enum Kind<'a> {
    Include,
    Define(&'a str),
    Undef(&'a str),
    Directive,
    Branch(&'a [Chunk]),
    Plain,
}

fn kind(c: &Chunk) -> Kind<'_> {
    let key = plain(&c.key);
    let name = |k: &'static str| key.strip_prefix(k).map(str::trim);
    if key.starts_with("import #") {
        return Kind::Include;
    }
    if conditional(key) {
        return match &c.body {
            Body::Container { members, .. } => Kind::Branch(members),
            Body::Leaf(_) => Kind::Directive,
        };
    }
    match (name("#define "), name("#undef ")) {
        (Some(n), _) => Kind::Define(n),
        (_, Some(n)) => Kind::Undef(n),
        _ if key.starts_with('#') => Kind::Directive,
        _ => Kind::Plain,
    }
}

/// Whether two declarations can stand in either order: ours adds one and theirs the other at the same place.
fn independent(x: &Chunk, y: &Chunk) -> bool {
    if (x.anon && runs_too(y)) || (y.anon && runs_too(x)) {
        return false;
    }
    // two new cases of an enum with one value
    let case = |c: &Chunk| {
        let text = c.body.render();
        let value = text.split_once('=').map(|(_, v)| squash(v.trim_end().trim_end_matches(';')));
        value.filter(|_| c.key.starts_with("case "))
    };
    if case(x).is_some() && case(x) == case(y) {
        return false;
    }
    match (kind(x), kind(y)) {
        (Kind::Branch(m), _) => m.iter().all(|c| independent(c, y)),
        (_, Kind::Branch(m)) => m.iter().all(|c| independent(x, c)),
        (Kind::Directive, _) | (_, Kind::Directive) => false,
        (Kind::Include, Kind::Define(_) | Kind::Undef(_)) | (Kind::Define(_) | Kind::Undef(_), Kind::Include) => false,
        // two new constants with one number: each side took the next free one
        (Kind::Define(a), Kind::Define(b)) => a != b && (number(x).is_none() || number(x) != number(y)),
        (Kind::Define(a), Kind::Undef(b)) | (Kind::Undef(a), Kind::Define(b)) => a != b,
        (Kind::Define(a) | Kind::Undef(a), Kind::Plain) => !words(&y.text()).contains(a),
        (Kind::Plain, Kind::Define(b) | Kind::Undef(b)) => !words(&x.text()).contains(b),
        _ => true,
    }
}

/// The value of an object-like macro.
fn constant(c: &Chunk) -> Option<String> {
    let Kind::Define(name) = kind(c) else { return None };
    let text = c.body.render();
    let value = text.split_once(name)?.1;
    (!value.starts_with('(')).then(|| squash(value))
}

fn number(c: &Chunk) -> Option<String> {
    constant(c).filter(|v| v.contains(|c: char| c.is_ascii_digit()))
}

/// Constants defined on neighbouring lines (`VERSION_MINOR`, `VERSION_PATCH`) are one value in parts: ours changing
/// one and theirs another gives a combination no side wrote.
fn one_value(b: &[Chunk], o: &[Chunk], t: &[Chunk]) -> Result<(), String> {
    let changed = |z: &Chunk, l: &[Chunk]| {
        l.iter().find(|c| c.key == z.key).is_some_and(|c| constant(c).is_some() && constant(c) != constant(z))
    };
    let (mut ours, mut theirs): (Option<&str>, Option<&str>) = (None, None);
    for z in b {
        if constant(z).is_none() || z.prefix.matches('\n').count() > 1 {
            (ours, theirs) = (None, None);
        }
        if constant(z).is_some() {
            ours = ours.or(changed(z, o).then_some(&z.key));
            theirs = theirs.or(changed(z, t).then_some(&z.key));
        }
        if let (Some(x), Some(y)) = (ours, theirs)
            && x != y
        {
            return Err(format!("{x} and {y} stand together, and each side changed another one of them"));
        }
    }
    Ok(())
}

/// What ours and theirs add between the same two declarations stands in an order nobody wrote: fine only for what
/// does not depend on it.
fn apart(s: &Strict, b: &[Chunk], o: &[Chunk], t: &[Chunk], out: &[Chunk]) -> Result<(), String> {
    let independent = |x: &Chunk, y: &Chunk| independent(x, y) && (s.apart)(&added(x), &added(y));
    let keys = |l: &[Chunk]| -> HashSet<String> { l.iter().map(|c| c.key.clone()).collect() };
    let (kb, ko, kt) = (keys(b), keys(o), keys(t));
    for between in out.split(|c| ko.contains(&c.key) && kt.contains(&c.key)) {
        let new = |k: &HashSet<String>| {
            between.iter().filter(|c| k.contains(&c.key) && !kb.contains(&c.key)).collect::<Vec<_>>()
        };
        for x in new(&ko) {
            if let Some(y) = new(&kt).into_iter().find(|y| !independent(x, y)) {
                return Err(format!("both sides add at one place, and the order of {} and {} matters", x.key, y.key));
            }
        }
    }
    Ok(())
}

/// No two declarations share a name that no version has twice.
fn one_name(b: &[Chunk], o: &[Chunk], t: &[Chunk], out: &[Chunk]) -> Result<(), String> {
    let keys = |l: &[Chunk]| -> HashSet<String> { l.iter().map(|c| c.key.clone()).collect() };
    let versions = [keys(b), keys(o), keys(t)];
    let mut by_name: HashMap<&str, Vec<(&Chunk, bool)>> = HashMap::new();
    for c in out {
        let Some((name, shared)) = slot(c) else { continue };
        let others = by_name.entry(name).or_default();
        for (x, x_shared) in others.iter() {
            let together = versions.iter().any(|v| v.contains(&x.key) && v.contains(&c.key));
            if !(*shared && *x_shared) && !together {
                return Err(format!("{} and {} take the same name", x.key, c.key));
            }
        }
        others.push((c, *shared));
    }
    Ok(())
}

// ---------- the result ----------

/// The merged text, parsed again and cut into `m`, holds what the three versions say it must: every declaration one
/// side added or changed as that side has it, none that a side removed, each in its scope and in order. What both
/// sides changed is not judged here (lines are counted besides, `miscounted`).
pub(crate) fn preserved(lang: Lang, [b, o, t]: [&File; 3], m: &File, moved: &HashSet<String>) -> Result<(), String> {
    let Some(s) = lang.strict() else { return Ok(()) };
    same_text("the file's header", [&b.header, &o.header, &t.header], &m.header)?;
    header_once([b, o, t], m)?;
    lists(s, [&b.members, &o.members, &t.members], &m.members, moved)?;
    same_text("the file's end", [&b.footer, &o.footer, &t.footer], &m.footer)
}

/// The version of a thing the merge must have: the changed one; `None`: both sides changed it (compared as written:
/// a side that only indents anew changes it too).
fn wanted<T: PartialEq>(b: T, o: T, t: T) -> Option<T> {
    if o == t || b == t {
        Some(o)
    } else if b == o {
        Some(t)
    } else {
        None
    }
}

fn same_text(what: &str, [b, o, t]: [&str; 3], m: &str) -> Result<(), String> {
    match wanted(b, o, t) {
        Some(w) if squash(w) != squash(m) => Err(format!("the merge would change {what}")),
        _ => Ok(()),
    }
}

/// A comment that is the file's header on one side and stands right on the first declaration on the other is one
/// comment: the merge must not have it at both places.
fn header_once(versions: [&File; 3], m: &File) -> Result<(), String> {
    let count = |f: &File, l: &str| -> usize {
        let of = |s: &str| s.lines().filter(|x| x.trim() == l).count();
        of(&f.header) + f.members.iter().map(|c| of(&c.prefix)).sum::<usize>()
    };
    match content(&m.header).into_iter().find(|l| versions.iter().all(|f| count(f, l) < count(m, l))) {
        Some(l) => Err(format!("the merge would have the header line {l:?} twice")),
        None => Ok(()),
    }
}

/// What rules each declaration of a list: the last `public:` before it.
fn sections(l: &[Chunk]) -> HashMap<&str, &str> {
    let mut now = "";
    let mut out = HashMap::new();
    for c in l {
        if label(c) {
            now = plain(&c.key);
        } else {
            out.insert(c.key.as_str(), now);
        }
    }
    out
}

fn lists(s: &Strict, [b, o, t]: [&[Chunk]; 3], m: &[Chunk], moved: &HashSet<String>) -> Result<(), String> {
    let map = |l| -> HashMap<&str, &Chunk> { <[Chunk]>::iter(l).map(|c: &Chunk| (c.key.as_str(), c)).collect() };
    let (mb, mo, mt, mm) = (map(b), map(o), map(t), map(m));
    let statements = |l: &[Chunk]| -> Vec<String> { l.iter().filter(|c| c.anon).map(|c| squash(&c.text())).collect() };
    // statements are numbered by their text: judged one by one only while one side alone changed them
    let anon = wanted(statements(b), statements(o), statements(t));
    if anon.is_some_and(|w| {
        let bare = |l: Vec<String>| -> Vec<String> { l.into_iter().map(|s| s.replace(' ', "")).collect() };
        bare(w) != bare(statements(m))
    }) {
        return Err("the merge would change statements no side changed so".into());
    }
    let mut keys: Vec<&str> = mb.keys().chain(mo.keys()).chain(mt.keys()).chain(mm.keys()).copied().collect();
    keys.sort_unstable();
    keys.dedup();
    let (sb, so, st, sm) = (sections(b), sections(o), sections(t), sections(m));
    for k in keys {
        let [z, x, y, w] = [&mb, &mo, &mt, &mm].map(|l| l.get(k).copied());
        if [z, x, y, w].iter().flatten().any(|c| c.anon || label(c)) || moved.contains(k) {
            continue;
        }
        if [z, x, y].iter().all(Option::is_none) {
            return Err(format!("the merge would make {k} out of something else"));
        }
        let of = |c: Option<&Chunk>| c.map(|c| c.text().trim_start_matches('\n').to_string());
        let loose = |c: Option<String>| c.map(|c| squash(&c));
        match (wanted(of(z), of(x), of(y)).map(loose), loose(of(w))) {
            (Some(None), Some(_)) => return Err(format!("the merge would keep {k}, which a side removed")),
            (Some(Some(_)), None) => return Err(format!("the merge would lose {k}")),
            (Some(want), got) if want != got => return Err(format!("the merge would change {k}")),
            (None, None) if x.is_some() && y.is_some() => return Err(format!("the merge would lose {k}")),
            _ => {}
        }
        if w.is_some()
            && let Some(want) = wanted(sb.get(k), so.get(k), st.get(k))
            && want.is_some()
            && want != sm.get(k)
        {
            return Err(format!("the merge would move {k} under another access specifier"));
        }
        if let [Some(z), Some(x), Some(y), Some(w)] = [z, x, y, w]
            && let [
                Body::Container { header: zh, members: zm, footer: zf },
                Body::Container { header: xh, members: xm, footer: xf },
                Body::Container { header: yh, members: ym, footer: yf },
                Body::Container { header: wh, members: wm, footer: wf },
            ] = [&z.body, &x.body, &y.body, &w.body]
        {
            same_text(&format!("the comments before {k}"), [&z.prefix, &x.prefix, &y.prefix], &w.prefix)?;
            same_text(&format!("the start of {k}"), [zh, xh, yh], wh)?;
            lists(s, [zm, xm, ym], wm, moved)?;
            same_text(&format!("the end of {k}"), [zf, xf, yf], wf)?;
        }
    }
    let known = |c: &&Chunk| !c.anon;
    let of = |l: &[Chunk]| l.iter().filter(known).cloned().collect::<Vec<_>>();
    if anon_free(o, t, b) { in_order(s, b, o, t, m) } else { in_order(s, &of(b), &of(o), &of(t), &of(m)) }
}

/// Whether at most one side changed the statements of a list.
fn anon_free(o: &[Chunk], t: &[Chunk], b: &[Chunk]) -> bool {
    let of = |l: &[Chunk]| l.iter().filter(|c| c.anon).map(|c| c.key.clone()).collect::<Vec<_>>();
    of(o) == of(b) || of(t) == of(b) || of(o) == of(t)
}

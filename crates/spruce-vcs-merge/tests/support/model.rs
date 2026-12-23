//! Seeded random merges against a model of what an edit is: used by `langs1_properties.rs` and
//! `langs2_properties.rs`.
//!
//! A file is a tree of functions in scopes (classes, modules, `#ifdef` branches, sections of a document). Every piece
//! of a function that can change by itself (its comment, its first line, each line of its body) carries a mark
//! `<id.piece.version>` in the text, and so do the first and the last line of a scope. A side is made by editing the
//! tree, so what a merge has to hold is known from the three trees alone; what it does hold is read back from the
//! marks, line by line, with none of the crate's code. A mark lost, there twice, at another function or in another
//! scope shows.
//!
//! A failure prints its seed and the three inputs. `LANGS1_SEED=<seed>` (`LANGS2_SEED` for the languages of langs2) runs
//! that one again, `LANGS1_CASES=<n>` runs more of them.

use super::cases::{LANGS2, parses};
use spruce_vcs_merge::{How, Lang, Mode, line_merge, merge, structural};
use std::collections::{BTreeMap, BTreeSet};

// ---------- chance ----------

/// SplitMix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

// ---------- the model ----------

const COMMENT: usize = 0;
const FIRST: usize = 1;
/// A function's pieces: comment, first line, three lines of its body.
const PIECES: usize = 5;

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: usize,
    /// What it is called: `(name, parameter type)`, one of its scope. Overloads share the name.
    name: (usize, usize),
    /// The version of each piece; a scope has its comment and first line only.
    pieces: [usize; PIECES],
    /// The items of a scope; `None`: a function.
    items: Option<Vec<Item>>,
}

type Tree = Vec<Item>;

fn all<'a>(t: &'a [Item], out: &mut Vec<&'a Item>) {
    for i in t {
        out.push(i);
        all(i.items.as_deref().unwrap_or(&[]), out);
    }
}

fn ids(t: &[Item]) -> BTreeSet<usize> {
    let mut v = vec![];
    all(t, &mut v);
    v.iter().map(|i| i.id).collect()
}

fn find(t: &mut [Item], id: usize) -> Option<&mut Item> {
    for i in t {
        if i.id == id {
            return Some(i);
        }
        if let Some(x) = i.items.as_deref_mut().and_then(|l| find(l, id)) {
            return Some(x);
        }
    }
    None
}

fn remove(t: &mut Tree, id: usize) {
    t.retain(|i| i.id != id);
    for i in t {
        if let Some(l) = &mut i.items {
            remove(l, id);
        }
    }
}

struct Maker {
    lang: Lang,
    rng: Rng,
    next: usize,
    overloads: bool,
}

impl Maker {
    fn function(&mut self, siblings: &[Item]) -> Item {
        let id = self.next;
        self.next += 1;
        let mut name = (id, self.rng.below(4));
        if self.overloads && self.rng.chance(35) {
            // an overload of a function that is there: its name with another type
            let functions: Vec<&Item> = siblings.iter().filter(|i| i.items.is_none()).collect();
            if !functions.is_empty() {
                let of = functions[self.rng.below(functions.len())].name.0;
                let free: Vec<usize> = (0..4).filter(|t| !siblings.iter().any(|i| i.name == (of, *t))).collect();
                if !free.is_empty() {
                    name = (of, free[self.rng.below(free.len())]);
                }
            }
        }
        Item { id, name, pieces: [0; PIECES], items: None }
    }

    fn tree(&mut self, depth: usize) -> Tree {
        let mut out: Tree = vec![];
        for _ in 0..2 + self.rng.below(4) {
            if depth > 0 && self.rng.chance(30) {
                let id = self.next;
                self.next += 1;
                let items = Some(self.tree(depth - 1));
                out.push(Item { id, name: (id, 0), pieces: [0; PIECES], items });
            } else {
                let f = self.function(&out);
                out.push(f);
            }
        }
        out
    }

    /// Put `item` in a list of the tree, `at` a place picked by `spot` (the same `spot` is the same place in two
    /// copies of one tree).
    fn insert(t: &mut Tree, item: Item, spot: (usize, usize)) {
        let mut scopes = vec![];
        all(t, &mut scopes);
        let scopes: Vec<usize> = scopes.iter().filter(|i| i.items.is_some()).map(|i| i.id).collect();
        let list = match spot.0 % (scopes.len() + 1) {
            0 => t,
            n => find(t, scopes[n - 1]).unwrap().items.as_mut().unwrap(),
        };
        list.insert(spot.1 % (list.len() + 1), item);
    }

    fn spot(&mut self) -> (usize, usize) {
        (self.rng.below(100), self.rng.below(100))
    }

    /// A piece an edit can change. In Markdown the heading, which has the first mark, is what a section is known by.
    fn piece(&mut self) -> usize {
        match self.lang {
            Lang::Markdown => FIRST + self.rng.below(PIECES - FIRST),
            _ => self.rng.below(PIECES),
        }
    }

    fn pick(&mut self, t: &Tree, functions: bool) -> Option<usize> {
        let mut v = vec![];
        all(t, &mut v);
        let v: Vec<usize> = v.iter().filter(|i| !functions || i.items.is_none()).map(|i| i.id).collect();
        (!v.is_empty()).then(|| v[self.rng.below(v.len())])
    }
}

// ---------- the text ----------

fn indent(n: usize) -> String {
    "    ".repeat(n)
}

fn mark(i: &Item, piece: usize) -> String {
    format!("<{}.{piece}.{}>", i.id, i.pieces[piece])
}

/// How a language writes a file, a function and a scope.
fn write(lang: Lang, t: &Tree, blank: bool) -> String {
    let (open, close, depth) = match lang {
        Lang::Java | Lang::CSharp => ("class Main {\n", "}\n", 1),
        Lang::Php => ("<?php\n\nclass Main {\n", "}\n", 1),
        Lang::Scala => ("object Main {\n", "}\n", 1),
        Lang::Elixir => ("defmodule Main do\n", "end\n", 1),
        Lang::Markdown => ("# Main\n", "", 1),
        _ => ("", "", 0),
    };
    let mut out = String::from(open);
    match lang {
        Lang::Markdown => sections(t, depth, blank, &mut out),
        _ => items(lang, t, depth, blank, &mut out),
    }
    out + close
}

/// Sections of a document: the heading has the first mark, for the name in it is what a section is.
fn sections(t: &[Item], depth: usize, blank: bool, out: &mut String) {
    for i in t {
        if blank {
            out.push('\n');
        }
        let (what, last) = if i.items.is_some() { ('S', FIRST + 1) } else { ('T', PIECES) };
        out.push_str(&format!("{} {what}{} {}\n", "#".repeat(depth + 1), i.name.0, mark(i, COMMENT)));
        for p in FIRST..last {
            out.push_str(&format!("- {}\n", mark(i, p)));
        }
        sections(i.items.as_deref().unwrap_or(&[]), depth + 1, blank, out);
    }
}

/// What starts a comment that ends with its line.
fn remark(lang: Lang) -> &'static str {
    match lang {
        Lang::Elixir | Lang::Bash | Lang::Hcl | Lang::R => "#",
        Lang::Haskell => "--",
        _ => "//",
    }
}

fn items(lang: Lang, t: &[Item], depth: usize, blank: bool, out: &mut String) {
    for (n, i) in t.iter().enumerate() {
        if blank && n > 0 {
            out.push('\n');
        }
        let pad = indent(depth);
        let rem = remark(lang);
        out.push_str(&format!("{pad}{rem} {}\n", mark(i, COMMENT)));
        let (name, ty) = i.name;
        let first = mark(i, FIRST);
        if let Some(inner) = &i.items {
            let (head, end) = match lang {
                Lang::C => (format!("#ifdef S{name} // {first}\n"), format!("#endif // <{}.end>\n", i.id)),
                Lang::Php => (
                    // PHP has no classes in classes: a scope is a method's worth of a class beside the main one
                    format!("{pad}public function s{name}() {{ // {first}\n"),
                    format!("{pad}}} // <{}.end>\n", i.id),
                ),
                Lang::Cpp => (format!("{pad}struct S{name} {{ // {first}\n"), format!("{pad}}}; // <{}.end>\n", i.id)),
                Lang::Scala => (format!("{pad}object S{name} {{ // {first}\n"), format!("{pad}}} // <{}.end>\n", i.id)),
                Lang::Elixir => {
                    (format!("{pad}defmodule S{name} do # {first}\n"), format!("{pad}end # <{}.end>\n", i.id))
                }
                Lang::Zig => {
                    (format!("{pad}const S{name} = struct {{ // {first}\n"), format!("{pad}}}; // <{}.end>\n", i.id))
                }
                _ => (format!("{pad}class S{name} {{ // {first}\n"), format!("{pad}}} // <{}.end>\n", i.id)),
            };
            out.push_str(&head);
            let inside = if lang == Lang::C { depth } else { depth + 1 };
            items(lang, inner, inside, blank, out);
            out.push_str(&end);
            continue;
        }
        let head = match lang {
            Lang::Java => format!("void f{name}({} a)", ["int", "String", "List<Integer>", "int[]"][ty]),
            Lang::CSharp => format!("void f{name}({} a)", ["int", "string", "ref int", "List<int>"][ty]),
            Lang::Kotlin => format!("fun f{name}(a: {})", ["Int", "String", "List<Int>", "(Int) -> Int"][ty]),
            Lang::Swift => format!("func f{name}({})", ["_ a: Int", "_ a: String", "by a: Int", "_ a: [Int]"][ty]),
            Lang::Cpp => format!("void f{name}({} a)", ["int", "const std::string&", "std::vector<int>", "int*"][ty]),
            Lang::Php => format!("function f{name}({} $a)", ["int", "string", "array", "?int"][ty]),
            Lang::Scala => format!("def f{name}(a: {}): Unit =", ["Int", "String", "List[Int]", "Int => Int"][ty]),
            // told apart by the number of arguments
            Lang::Elixir => format!("def f{name}({})", ["a", "a, b", "a, b, c", ""][ty]),
            Lang::Dart => format!("void f{name}(int a)"),
            Lang::Zig => format!("fn f{name}(a: i32) void"),
            Lang::Bash => format!("f{name}()"),
            Lang::Hcl => format!("resource \"a\" \"f{name}\""),
            Lang::Haskell => format!("f{name} :: Int -> IO ()"),
            Lang::R => format!("f{name} <- function(a)"),
            _ => format!("void f{name}({} a)", ["int", "char *", "long", "struct s"][ty]),
        };
        let (open, close) = match lang {
            Lang::Elixir => (" do".to_string(), format!("{pad}end\n")),
            Lang::Haskell => (String::new(), String::new()),
            _ => (" {".to_string(), format!("{pad}}}\n")),
        };
        out.push_str(&format!("{pad}{head}{open} {rem} {first}\n"));
        if lang == Lang::Haskell {
            out.push_str(&format!("f{name} a = do\n"));
        }
        for p in FIRST + 1..PIECES {
            let m = mark(i, p);
            let line = match lang {
                Lang::Kotlin | Lang::Swift | Lang::Scala | Lang::Elixir | Lang::R => format!("run(\"{m}\")"),
                Lang::Bash | Lang::Haskell => format!("run \"{m}\""),
                Lang::Hcl => format!("k{p} = \"{m}\""),
                _ => format!("run(\"{m}\");"),
            };
            out.push_str(&format!("{pad}    {line}\n"));
        }
        out.push_str(&close);
    }
}

/// The tree a document holds: [`read`] of the text with an end behind each scope, which Markdown does not write.
fn read_sections(text: &str) -> Result<Tree, String> {
    let (mut out, mut open): (String, Vec<(usize, &str)>) = (String::new(), vec![]);
    for line in text.lines() {
        let level = line.len() - line.trim_start_matches('#').len();
        if level > 1 {
            while let Some((_, id)) = open.pop_if(|(l, _)| *l >= level) {
                out.push_str(&format!("<{id}.end>\n"));
            }
            if line[level..].starts_with(" S") {
                let id = line.split_once('<').and_then(|(_, m)| m.split_once('.')).map_or("", |(id, _)| id);
                open.push((level, id));
            }
        }
        // the line behind the heading of a scope is its first line
        let first = open.last().is_some_and(|(_, id)| line.starts_with(&format!("- <{id}.{FIRST}.")));
        out.push_str(&format!("{}{line}\n", if first { "object S " } else { "" }));
    }
    for (_, id) in open.into_iter().rev() {
        out.push_str(&format!("<{id}.end>\n"));
    }
    read(&out)
}

/// The tree a text holds, read from its marks; an error says what is out of place.
fn read(text: &str) -> Result<Tree, String> {
    let mut stack: Vec<Tree> = vec![vec![]];
    let mut open: Vec<Item> = vec![];
    // the item being read: how many of its pieces are there
    let mut now: Option<(Item, usize)> = None;
    for (n, line) in text.lines().enumerate() {
        // the last `<...>` of the line (there can be a `List<Integer>` or a `<-` before it)
        let Some(m) = line.rsplit_once('<').and_then(|(_, r)| r.split_once('>')).map(|(m, _)| m) else {
            continue; // brackets, blank lines
        };
        let at = |what: &str| format!("line {}: {what}: {line}", n + 1);
        let mut parts = m.split('.');
        let id: usize = parts.next().and_then(|x| x.parse().ok()).ok_or_else(|| at("no mark"))?;
        let piece = parts.next().ok_or_else(|| at("no piece"))?;
        if piece == "end" {
            if now.is_some() {
                return Err(at("a function is cut short"));
            }
            let mut scope = open.pop().ok_or_else(|| at("a scope ends that was not begun"))?;
            if scope.id != id {
                return Err(at("another scope ends"));
            }
            scope.items = stack.pop();
            stack.last_mut().unwrap().push(scope);
            continue;
        }
        let (piece, version): (usize, usize) = (piece.parse().unwrap(), parts.next().unwrap().parse().unwrap());
        if piece == COMMENT {
            if now.is_some() {
                return Err(at("a comment before the last function ends"));
            }
            let mut pieces = [0; PIECES];
            pieces[COMMENT] = version;
            now = Some((Item { id, name: (0, 0), pieces, items: None }, 1));
            continue;
        }
        let Some((item, seen)) = &mut now else { return Err(at("a line without its function")) };
        if item.id != id || *seen != piece {
            return Err(at("a line of another function, or out of order"));
        }
        item.pieces[piece] = version;
        *seen += 1;
        let words = ["class ", "struct S", "#ifdef ", "public function s", "object S", "defmodule S", "= struct {"];
        let scope = words.iter().any(|w| line.contains(w));
        if piece == FIRST && scope {
            open.push(now.take().unwrap().0);
            stack.push(vec![]);
        } else if *seen == PIECES {
            stack.last_mut().unwrap().push(now.take().unwrap().0);
        }
    }
    if now.is_some() || !open.is_empty() {
        return Err("the text ends inside a function or scope".into());
    }
    Ok(stack.pop().unwrap())
}

// ---------- what a merge has to be ----------

/// Every item with its scope, its versions and its place.
fn flat(t: &[Item]) -> BTreeMap<usize, (usize, [usize; PIECES])> {
    fn walk(t: &[Item], scope: usize, out: &mut BTreeMap<usize, (usize, [usize; PIECES])>) {
        for i in t {
            let mut pieces = i.pieces;
            if i.items.is_some() {
                pieces[FIRST + 1..].fill(0);
            }
            assert!(out.insert(i.id, (scope, pieces)).is_none(), "{} is there twice", i.id);
            walk(i.items.as_deref().unwrap_or(&[]), i.id, out);
        }
    }
    let mut out = BTreeMap::new();
    walk(t, usize::MAX, &mut out);
    out
}

/// The items a three-way merge has, or `None` when the two sides do not agree.
fn wanted(b: &Tree, o: &Tree, t: &Tree) -> Option<BTreeMap<usize, (usize, [usize; PIECES])>> {
    let (fb, fo, ft) = (flat(b), flat(o), flat(t));
    let mut out = BTreeMap::new();
    for id in fb.keys().chain(fo.keys()).chain(ft.keys()).copied().collect::<BTreeSet<_>>() {
        match (fb.get(&id), fo.get(&id), ft.get(&id)) {
            (Some(_), None, None) => {}
            (Some(z), Some(x), None) | (Some(z), None, Some(x)) => {
                if z != x {
                    return None; // removed on one side, changed on the other
                }
            }
            (None, Some(x), None) | (None, None, Some(x)) => {
                out.insert(id, *x);
            }
            (z, Some(x), Some(y)) => {
                let mut pieces = [0; PIECES];
                for (p, piece) in pieces.iter_mut().enumerate() {
                    let base = z.map(|z| z.1[p]);
                    *piece = match (x.1[p], y.1[p]) {
                        (a, b) if a == b => a,
                        (a, b) if base == Some(a) => b,
                        (a, b) if base == Some(b) => a,
                        _ => return None,
                    };
                }
                out.insert(id, (x.0, pieces));
            }
            (None, None, None) => unreachable!(),
        }
    }
    // something added to a scope the other side removed
    let known = |s: usize| s == usize::MAX || out.contains_key(&s);
    out.values().all(|(s, _)| known(*s)).then_some(out)
}

/// The order of the items of every scope, of those in `keep` only.
fn orders(t: &[Item], keep: &BTreeSet<usize>) -> BTreeMap<usize, Vec<usize>> {
    fn walk(t: &[Item], scope: usize, keep: &BTreeSet<usize>, out: &mut BTreeMap<usize, Vec<usize>>) {
        out.insert(scope, t.iter().map(|i| i.id).filter(|i| keep.contains(i)).collect());
        t.iter().for_each(|i| walk(i.items.as_deref().unwrap_or(&[]), i.id, keep, out));
    }
    let mut out = BTreeMap::new();
    walk(t, usize::MAX, keep, &mut out);
    out.retain(|_, l| !l.is_empty());
    out
}

struct Trial<'a> {
    lang: Lang,
    path: &'a str,
    seed: u64,
    texts: [String; 3],
    trees: [Tree; 3],
}

impl Trial<'_> {
    fn new(lang: Lang, path: &str, seed: u64, trees: [Tree; 3], blank: bool) -> Trial<'_> {
        let texts = trees.each_ref().map(|t| write(lang, t, blank));
        Trial { lang, path, seed, texts, trees }
    }

    fn fail(&self, why: &str, got: &str) -> ! {
        let [b, o, t] = &self.texts;
        panic!(
            "{why}\n{} with {}_SEED={}\n--- base\n{b}--- ours\n{o}--- theirs\n{t}--- got\n{got}",
            self.lang.name(),
            group(self.lang),
            self.seed
        );
    }

    /// A merge with conflicts: what both sides have as it is in the base is there once, and nothing any side has as it
    /// should be is missing from the text (it can be inside the markers).
    fn partial(&self, want: Option<&BTreeMap<usize, (usize, [usize; PIECES])>>, text: &str) {
        let (fb, fo, ft) = (flat(&self.trees[0]), flat(&self.trees[1]), flat(&self.trees[2]));
        let marks = |id: usize, pieces: &[usize; PIECES], scope: bool| -> Vec<String> {
            let n = if scope { FIRST + 1 } else { PIECES };
            (0..n).map(|p| format!("<{id}.{p}.{}>", pieces[p])).collect()
        };
        let mut every = vec![];
        self.trees.iter().for_each(|t| all(t, &mut every));
        let scopes: BTreeSet<usize> = every.iter().filter(|i| i.items.is_some()).map(|i| i.id).collect();
        for (id, (_, pieces)) in &fb {
            let (Some(x), Some(y)) = (fo.get(id), ft.get(id)) else { continue };
            for (p, m) in marks(*id, pieces, scopes.contains(id)).iter().enumerate() {
                if x.1[p] == pieces[p] && y.1[p] == pieces[p] && !text.contains(m) {
                    self.fail(&format!("{m}, which nobody changed, is lost"), text);
                }
            }
        }
        for (id, (_, pieces)) in want.into_iter().flatten() {
            if let Some(m) = marks(*id, pieces, scopes.contains(id)).iter().find(|m| !text.contains(*m)) {
                self.fail(&format!("{m} is lost"), text);
            }
        }
    }

    /// The order of sections means something: one that only ours adds and one that only theirs adds never meet.
    fn nobody_else_wrote_it(&self, got: &[Item], text: &str) {
        let [b, o, t] = self.trees.each_ref().map(|t| ids(t));
        let of = |i: &Item, x: &BTreeSet<usize>, y: &BTreeSet<usize>| {
            x.contains(&i.id) && !y.contains(&i.id) && !b.contains(&i.id)
        };
        for w in got.windows(2) {
            if (of(&w[0], &o, &t) && of(&w[1], &t, &o)) || (of(&w[0], &t, &o) && of(&w[1], &o, &t)) {
                self.fail("two new sections at one place, in an order nobody wrote", text);
            }
        }
        got.iter().for_each(|i| self.nobody_else_wrote_it(i.items.as_deref().unwrap_or(&[]), text));
    }

    /// Merge, and hold the result against the model. Whether the merge was clean, and how.
    fn run(&self) -> How {
        let [b, o, t] = &self.texts;
        let r = merge(self.path, b.as_bytes(), o.as_bytes(), t.as_bytes(), Mode::Builtin);
        let text = String::from_utf8(r.text.clone()).unwrap();
        let [tb, to, tt] = &self.trees;
        let want = wanted(tb, to, tt);
        if matches!(r.how, How::Conflict | How::Text) {
            // git's: its clean merges are not ours to judge, but to leave as they are
            let line = line_merge(b.as_bytes(), o.as_bytes(), t.as_bytes()).unwrap();
            if line != (r.text, r.how == How::Text) {
                self.fail("not the bytes and the status of git's merge", &text);
            }
            return r.how;
        }
        if r.how == How::Partial {
            self.partial(want.as_ref(), &text);
            return r.how;
        }
        let Some(want) = want else { self.fail("the sides do not agree, and the merge is clean", &text) };
        let mut p = tree_sitter::Parser::new();
        p.set_language(&self.lang.grammar().unwrap()).unwrap();
        if p.parse(&text, None).unwrap().root_node().has_error() {
            self.fail("a clean merge does not parse", &text);
        }
        let read = if self.lang == Lang::Markdown { read_sections } else { read };
        let got = read(&text).unwrap_or_else(|e| self.fail(&e, &text));
        let mut twice = vec![];
        all(&got, &mut twice);
        if twice.len() != ids(&got).len() {
            self.fail("something is there twice", &text);
        }
        if flat(&got) != want {
            self.fail(&format!("holds {:?}\nand should hold {want:?}", flat(&got)), &text);
        }
        // every side's order, unless the other one changed it
        let both: BTreeSet<usize> = ids(tb).intersection(&ids(to)).copied().collect();
        let both: BTreeSet<usize> = both.intersection(&ids(tt)).copied().collect();
        let of = |t| orders(t, &both);
        // what both sides add, each at a place of its own, can only be at one of them
        let twice: BTreeSet<usize> = ids(to).intersection(&ids(tt)).filter(|i| !both.contains(i)).copied().collect();
        let kept: BTreeSet<usize> = ids(&got).difference(&twice).copied().collect();
        let common = |t: &Tree| orders(&got, &ids(t).intersection(&kept).copied().collect()) == orders(t, &kept);
        let (moved_o, moved_t) = (of(to) != of(tb), of(tt) != of(tb));
        if (!moved_t && !common(to)) || (!moved_o && !common(tt)) {
            self.fail("in an order no side has", &text);
        }
        if self.lang == Lang::Markdown {
            self.nobody_else_wrote_it(&got, &text);
        }
        r.how
    }
}

// ---------- the properties ----------

/// What the variables for this language start with.
fn group(lang: Lang) -> &'static str {
    if LANGS2.iter().any(|l| l.0 == lang) { "LANGS2" } else { "LANGS1" }
}

fn asked(lang: Lang, what: &str) -> Option<u64> {
    std::env::var(format!("{}_{what}", group(lang))).ok().and_then(|s| s.parse().ok())
}

fn seeds(lang: Lang, property: u64) -> Vec<u64> {
    if let Some(s) = asked(lang, "SEED") {
        return vec![s];
    }
    let n = asked(lang, "CASES").unwrap_or(40);
    let first = (lang as u64 + 1) * 1_000_000_000 + property * 100_000_000;
    (first..first + n).collect()
}

fn maker(lang: Lang, seed: u64) -> Maker {
    let overloads =
        matches!(lang, Lang::Java | Lang::Kotlin | Lang::Swift | Lang::Cpp | Lang::CSharp | Lang::Scala | Lang::Elixir);
    Maker { lang, rng: Rng(seed), next: 1, overloads }
}

/// A base tree. PHP's and Dart's classes hold no classes; these scripts, Terraform's blocks and Haskell's modules hold
/// functions (or what stands for them) only.
fn base(lang: Lang, m: &mut Maker) -> Tree {
    m.tree(match lang {
        Lang::Php | Lang::Bash | Lang::R | Lang::Hcl | Lang::Haskell => 0,
        Lang::Dart => 1,
        _ => 2,
    })
}

/// Equal sides, and one side unchanged: the other side, byte for byte; also from the merge by declarations alone.
pub fn same(lang: Lang, path: &str) {
    for seed in seeds(lang, 0) {
        let mut m = maker(lang, seed);
        let b = base(lang, &mut m);
        let mut o = b.clone();
        for _ in 0..1 + m.rng.below(4) {
            edit(&mut m, &mut o);
        }
        for trees in
            [[b.clone(), o.clone(), o.clone()], [b.clone(), o.clone(), b.clone()], [b.clone(), b.clone(), o.clone()]]
        {
            let blank = m.rng.chance(50);
            let x = Trial::new(lang, path, seed, trees, blank);
            let want = write(lang, &o, blank);
            let [tb, to, tt] = &x.texts;
            let r = merge(path, tb.as_bytes(), to.as_bytes(), tt.as_bytes(), Mode::Builtin);
            if r.how != How::Text || r.text != want.as_bytes() {
                x.fail("not the side that changed", &String::from_utf8_lossy(&r.text));
            }
            // a scope the edits left empty: the Zig grammar has an error for a struct with nothing but a comment
            let readable = [tb, to, tt].iter().all(|s| parses(lang, s));
            assert!(readable || lang == Lang::Zig, "the model writes {} its grammar does not read", lang.name());
            match structural(lang, tb, to, tt) {
                Err(why) if !readable && why.contains("does not parse") => {}
                Ok((text, conflicts)) if conflicts.is_empty() && text == want => {}
                other => x.fail("by declarations: not the side that changed", &format!("{other:?}")),
            }
        }
    }
}

/// One random edit: something added, removed or changed.
fn edit(m: &mut Maker, t: &mut Tree) {
    match m.rng.below(3) {
        0 => {
            let f = m.function(&[]);
            let spot = m.spot();
            Maker::insert(t, f, spot);
        }
        1 if ids(t).len() > 2 => {
            if let Some(id) = m.pick(t, true) {
                remove(t, id);
            }
        }
        _ => {
            if let Some(id) = m.pick(t, true) {
                let piece = m.piece();
                find(t, id).unwrap().pieces[piece] = 1 + m.rng.below(3);
            }
        }
    }
}

/// Both sides add functions, most of them at one place, some of them the same: all kept, each side's in its order.
pub fn additions(lang: Lang, path: &str) {
    let mut structural = 0;
    for seed in seeds(lang, 1) {
        let mut m = maker(lang, seed);
        let b = base(lang, &mut m);
        let (mut o, mut t) = (b.clone(), b.clone());
        let place = m.spot();
        for _ in 0..1 + m.rng.below(3) {
            let (x, y) = (m.function(&b), m.function(&b));
            // two sides naming a function alike is another property
            let clash = |l: &Tree, i: &Item| {
                let mut v = vec![];
                all(l, &mut v);
                v.iter().any(|j| j.name == i.name)
            };
            let (at_o, at_t) =
                (if m.rng.chance(70) { place } else { m.spot() }, if m.rng.chance(70) { place } else { m.spot() });
            if m.rng.chance(20) && !clash(&o, &x) && !clash(&t, &x) {
                Maker::insert(&mut o, x.clone(), at_o);
                Maker::insert(&mut t, x, at_o);
                continue;
            }
            if !clash(&o, &x) && !clash(&t, &x) {
                Maker::insert(&mut o, x, at_o);
            }
            if !clash(&o, &y) && !clash(&t, &y) {
                Maker::insert(&mut t, y, at_t);
            }
        }
        let blank = m.rng.chance(60);
        let x = Trial::new(lang, path, seed, [b, o, t], blank);
        structural += usize::from(x.run() == How::Structural);
    }
    // two sections at one place are a conflict, and at different places git merges them
    if lang != Lang::Markdown {
        enough(lang, structural, 3, "additions");
    }
}

/// Both sides remove functions and change others: what one removed is gone, what one changed is changed.
pub fn deletions(lang: Lang, path: &str) {
    let mut structural = 0;
    for seed in seeds(lang, 2) {
        let mut m = maker(lang, seed);
        let b = base(lang, &mut m);
        let (mut o, mut t) = (b.clone(), b.clone());
        let mut left: Vec<usize> = {
            let mut v = vec![];
            all(&b, &mut v);
            v.iter().filter(|i| i.items.is_none()).map(|i| i.id).collect()
        };
        for side in [&mut o, &mut t] {
            for _ in 0..1 + m.rng.below(2) {
                if left.is_empty() {
                    break;
                }
                // the neighbour of what the other side touched more often than not: git conflicts there
                let id = left.remove(if m.rng.chance(60) { 0 } else { m.rng.below(left.len()) });
                if m.rng.chance(60) {
                    remove(side, id);
                } else {
                    let piece = m.piece();
                    find(side, id).unwrap().pieces[piece] = 1;
                }
            }
        }
        if o.is_empty() || t.is_empty() {
            continue;
        }
        let x = Trial::new(lang, path, seed, [b, o, t], m.rng.chance(40));
        structural += usize::from(x.run() == How::Structural);
    }
    enough(lang, structural, 10, "deletions");
}

/// Ours puts the functions of one scope in another order, theirs changes some: the new order, with the changes.
pub fn permutations(lang: Lang, path: &str) {
    let mut structural = 0;
    for seed in seeds(lang, 3) {
        let mut m = maker(lang, seed);
        let b = base(lang, &mut m);
        let (mut o, mut t) = (b.clone(), b.clone());
        let n = o.len();
        for i in (1..n).rev() {
            o.swap(i, m.rng.below(i + 1));
        }
        for _ in 0..1 + m.rng.below(3) {
            if let Some(id) = m.pick(&t, true) {
                let piece = m.piece();
                find(&mut t, id).unwrap().pieces[piece] = 1;
            }
        }
        // both ways round
        let sides = if m.rng.chance(50) { [b, o, t] } else { [b, t, o] };
        let x = Trial::new(lang, path, seed, sides, m.rng.chance(60));
        structural += usize::from(x.run() == How::Structural);
    }
    enough(lang, structural, 4, "permutations");
}

/// Edits that do not go together are never merged cleanly: one piece changed in two ways, a function removed on one
/// side and changed on the other, one new function in two versions; with other edits around them.
pub fn incompatible(lang: Lang, path: &str) {
    for seed in seeds(lang, 4) {
        let mut m = maker(lang, seed);
        let b = base(lang, &mut m);
        let (mut o, mut t) = (b.clone(), b.clone());
        let Some(id) = m.pick(&b, true) else { continue };
        match m.rng.below(3) {
            0 => {
                let piece = m.piece();
                find(&mut o, id).unwrap().pieces[piece] = 1;
                find(&mut t, id).unwrap().pieces[piece] = 2;
            }
            1 => {
                remove(&mut o, id);
                let piece = m.piece();
                find(&mut t, id).unwrap().pieces[piece] = 1;
            }
            _ => {
                // one name and signature, another body
                let mut f = m.function(&[]);
                let spot = m.spot();
                Maker::insert(&mut o, f.clone(), spot);
                f.pieces[PIECES - 1] = 1;
                let spot = if m.rng.chance(50) { spot } else { (spot.0, m.rng.below(100)) };
                Maker::insert(&mut t, f, spot);
            }
        }
        if m.rng.chance(50) {
            let (x, y) = (m.function(&[]), m.function(&[]));
            let spot = m.spot();
            Maker::insert(&mut o, x, spot);
            Maker::insert(&mut t, y, spot);
        }
        let trees = if m.rng.chance(50) { [b, o, t] } else { [b, t, o] };
        let x = Trial::new(lang, path, seed, trees, m.rng.chance(60));
        assert!(wanted(&x.trees[0], &x.trees[1], &x.trees[2]).is_none(), "the model finds no conflict (seed {seed})");
        let how = x.run();
        if how == How::Structural {
            x.fail("merged cleanly", "");
        }
    }
}

/// At least one in `one_in` of the cases reached the merge by declarations, or the property says nothing about it.
fn enough(lang: Lang, structural: usize, one_in: usize, what: &str) {
    if asked(lang, "SEED").is_none() {
        let n = asked(lang, "CASES").unwrap_or(40) as usize;
        assert!(structural * one_in >= n, "{what}: only {structural} of {n} were merged by declarations");
    }
}

/// `properties!(LIST: name index, ...)`: the tests of these languages, by their place in a list of `cases.rs`.
#[macro_export]
macro_rules! properties {
    ($list:ident: $($lang:ident $i:literal),*) => {$(
        mod $lang {
            use super::*;
            fn on(property: fn(spruce_vcs_merge::Lang, &str)) {
                let (lang, _, path) = cases::$list[$i];
                if lang.grammar().is_some() {
                    property(lang, path);
                }
            }
            #[test]
            fn equal_sides_and_one_unchanged_side() {
                on(model::same);
            }
            #[test]
            fn independent_additions() {
                on(model::additions);
            }
            #[test]
            fn deletions() {
                on(model::deletions);
            }
            #[test]
            fn permutations() {
                on(model::permutations);
            }
            #[test]
            fn incompatible_edits_are_never_clean() {
                on(model::incompatible);
            }
        }
    )*};
}
/// The model sees the damage it is there for.
pub fn sees_lost_doubled_and_moved_code(lang: Lang) {
    let read = if lang == Lang::Markdown { read_sections } else { read };
    let mut m = maker(lang, 7);
    let f = |m: &mut Maker| m.function(&[]);
    let scope = Item { id: 90, name: (90, 0), pieces: [0; PIECES], items: Some(vec![f(&mut m)]) };
    let t = vec![f(&mut m), scope, f(&mut m)];
    let text = write(lang, &t, true);
    assert_eq!(flat(&read(&text).unwrap()), flat(&t));
    let lines: Vec<&str> = text.lines().collect();
    let at = |m: &str| lines.iter().position(|l| l.contains(m)).unwrap();
    // a line lost, and a line at another function
    let lost: Vec<&str> = lines.iter().copied().filter(|l| !l.contains("<2.3.0>")).collect();
    assert!(read(&lost.join("\n")).is_err());
    let mut moved = lines.clone();
    let line = moved.remove(at("<2.4.0>"));
    moved.insert(at("<3.2.0>"), line);
    assert!(read(&moved.join("\n")).is_err());
    // a comment that stayed behind when its function went
    let mut comment = lines.clone();
    comment.swap(at("<2.0.0>"), at("<3.0.0>"));
    assert!(read(&comment.join("\n")).is_err());
    // a function in another scope is read, and differs
    let mut other = t.clone();
    let inner = other.pop().unwrap();
    find(&mut other, 90).unwrap().items.as_mut().unwrap().push(inner);
    assert_ne!(flat(&read(&write(lang, &other, true)).unwrap()), flat(&t));
}

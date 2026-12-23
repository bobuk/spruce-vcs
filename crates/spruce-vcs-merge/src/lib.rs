//! Structural three-way merge of source files, for spruce's git merge driver (`spruce merge-driver code`).
//!
//! 1. `git merge-file --diff3` (a plain line merge, as git does). Clean: done.
//! 2. Otherwise, with tree-sitter, every side is cut into its declarations (functions, classes and their methods,
//!    impls, imports, ...) with the comments and blank lines in front of them, and those are merged by name:
//!    - added on one side: taken; added on both under different names: both kept (ours first, theirs after the
//!      declaration it follows there);
//!    - changed on one side only: taken; changed on both: classes, impls and modules are merged member by member,
//!      anything else line by line inside that declaration only;
//!    - deleted on one side and changed on the other: a conflict;
//!    - imports: a union (an import one side removed and the other kept is removed);
//!    - other statements stay in order; only one side may change them in one list.
//!
//!    A conflict stays where it is: conflict markers only around that declaration (or the start or end of its
//!    class), everything else merged ([`How::Partial`]). Statements outside declarations changed on both sides give
//!    up the structural merge.
//! 3. The result must parse with no more syntax errors than the two sides have (with conflicts: taking ours in
//!    every conflict, and taking theirs); otherwise step 1's result (with its conflict markers) stands.
//!    All languages but the first nine ([`Lang::is_strict`]) are held to more: all three versions must parse
//!    without any error, no declaration, overload or `#if` branch may be ambiguous, and the result must parse without
//!    any error, keep what both sides have in the order they have it, and hold nothing twice. Otherwise step 1's
//!    result stands, byte for byte. A `.h` file is read with the one grammar, C or C++, that reads all three versions.
//! 4. `merge.structural = "mergiraf"` runs the external `mergiraf` instead when it is installed (it is GPL and never
//!    bundled); `"off"` stops after step 1.

mod lang;
mod markdown;
mod strict;

pub use lang::{Lang, PATTERNS};
use lang::{Role, Strict};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};
use tree_sitter::{Node, Parser, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Builtin,
    Mergiraf,
    Off,
}

impl Mode {
    pub fn parse(s: &str) -> Mode {
        match s {
            "off" | "false" | "none" => Mode::Off,
            "mergiraf" => Mode::Mergiraf,
            _ => Mode::Builtin,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The line merge was clean.
    Text,
    /// Merged by declarations.
    Structural,
    /// Merged by mergiraf.
    Mergiraf,
    /// Merged by declarations, with conflict markers only around the declarations changed on both sides.
    Partial,
    /// The line merge's result, with conflict markers.
    Conflict,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            How::Text => "text",
            How::Structural => "structural",
            How::Mergiraf => "mergiraf",
            How::Partial => "partial",
            How::Conflict => "conflict",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub how: How,
    pub text: Vec<u8>,
    /// Why the structural merge was not used, when it was tried and was not.
    pub note: Option<String>,
    /// With [`How::Partial`]: the declarations left with conflict markers.
    pub conflicts: Vec<String>,
}

impl Outcome {
    pub fn clean(&self) -> bool {
        !matches!(self.how, How::Conflict | How::Partial)
    }
    fn new(how: How, text: Vec<u8>, note: Option<String>) -> Outcome {
        Outcome { how, text, note, conflicts: vec![] }
    }
}

/// Merge one file (`path` picks the language).
pub fn merge(path: &str, base: &[u8], ours: &[u8], theirs: &[u8], mode: Mode) -> Outcome {
    merge_with(path, base, ours, theirs, None, || mode)
}

/// [`merge`] for a merge driver: `files` are the base, ours and theirs files git gave it (`%O %A %B`, holding
/// `base`, `ours` and `theirs`), so the line merge reads them where they are (no copies); `mode` is asked only when
/// the line merge leaves a conflict (a clean one needs no config). The outcome is [`merge`]'s.
pub fn merge_files(
    path: &str,
    files: [&Path; 3],
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    mode: impl FnOnce() -> Mode,
) -> Outcome {
    merge_with(path, base, ours, theirs, Some(files), mode)
}

fn merge_with(
    path: &str,
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    files: Option<[&Path; 3]>,
    mode: impl FnOnce() -> Mode,
) -> Outcome {
    // a merge driver parses the three versions while `git merge-file` runs: when the line merge conflicts, the
    // structural merge finds them parsed (when it is clean, the parses are left to finish on their own)
    let early = files.and_then(|_| Lang::of(path)).and_then(|lang| Early::start(lang, base, ours, theirs));
    let line = match files {
        Some([b, o, t]) => merge_file_at(b, o, t, ["ours", "base", "theirs"]),
        None => line_merge(base, ours, theirs),
    };
    let (text, clean) = match line {
        Ok(r) => r,
        Err(e) => return Outcome::new(How::Conflict, ours.to_vec(), Some(e)),
    };
    if clean {
        return Outcome::new(How::Text, text, None);
    }
    let conflict = |note: String| Outcome::new(How::Conflict, text.clone(), Some(note));
    match mode() {
        Mode::Off => return Outcome::new(How::Conflict, text.clone(), None),
        Mode::Mergiraf => match mergiraf(path, base, ours, theirs) {
            Some(t) => return Outcome::new(How::Mergiraf, t, None),
            None if which("mergiraf") => return conflict("mergiraf left a conflict".into()),
            None => {} // not installed: the built-in merge
        },
        Mode::Builtin => {}
    }
    if Lang::of(path).is_none() {
        return conflict("no grammar for this file".into());
    }
    let (Ok(b), Ok(o), Ok(t)) = (std::str::from_utf8(base), std::str::from_utf8(ours), std::str::from_utf8(theirs))
    else {
        return conflict("not UTF-8".into());
    };
    match Lang::of_versions(path, b, o, t).and_then(|lang| structural_with(lang, b, o, t, early)) {
        Ok((s, conflicts)) if conflicts.is_empty() => Outcome::new(How::Structural, s.into_bytes(), None),
        // a conflict kept to whole declarations can be larger than the line merge's: then the line merge is clearer
        Ok((s, conflicts)) if marked_lines(s.as_bytes()) > marked_lines(&text) => conflict(format!(
            "conflicts in {} would leave more lines to settle than the line merge",
            conflicts.join(", ")
        )),
        Ok((s, conflicts)) => Outcome {
            how: How::Partial,
            text: s.into_bytes(),
            note: Some(format!("conflicts only in {}", conflicts.join(", "))),
            conflicts,
        },
        Err(e) => conflict(e),
    }
}

/// A version parsed, and cut into its declarations.
type Parsed = Result<(Tree, File), String>;

/// The parses of base, ours and theirs, started on their own threads before the line merge.
struct Early {
    lang: Lang,
    trees: [std::thread::JoinHandle<Parsed>; 3],
}

impl Early {
    /// Inputs larger than this are not parsed before the line merge says a structural merge is needed.
    const MAX: usize = 4 << 20;

    fn start(lang: Lang, base: &[u8], ours: &[u8], theirs: &[u8]) -> Option<Early> {
        let grammar = lang.grammar()?;
        if base.len() + ours.len() + theirs.len() > Self::MAX {
            return None;
        }
        let text = |b: &[u8]| std::str::from_utf8(b).ok().map(String::from);
        let (b, o, t) = (text(base)?, text(ours)?, text(theirs)?);
        if b.trim().is_empty() {
            return None;
        }
        let spawn = |s: String| {
            let g = grammar.clone();
            std::thread::spawn(move || {
                let mut p = Parser::new();
                p.set_language(&g).map_err(|e| e.to_string())?;
                let tree = p.parse(&s, None).ok_or_else(|| "parse failed".to_string())?;
                let f = file(lang, &s, &tree);
                Ok((tree, f))
            })
        };
        Some(Early { lang, trees: [spawn(b), spawn(o), spawn(t)] })
    }

    fn join(self) -> [Parsed; 3] {
        self.trees.map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
    }
}

/// Step 2 and 3: the declaration-level merge of three versions, checked by parsing the result. Returns the text and
/// the declarations left with conflict markers.
pub fn structural(lang: Lang, base: &str, ours: &str, theirs: &str) -> Result<(String, Vec<String>), String> {
    structural_with(lang, base, ours, theirs, None)
}

/// [`structural`], with the three versions maybe parsed already (`early`, of these texts).
fn structural_with(
    lang: Lang,
    base: &str,
    ours: &str,
    theirs: &str,
    early: Option<Early>,
) -> Result<(String, Vec<String>), String> {
    if base.trim().is_empty() {
        // added on both sides: two versions of one new file, nothing to tell which parts belong together
        return Err("the file was added on both sides".into());
    }
    let grammar = lang.grammar().ok_or("grammar not compiled in")?;
    // the strict languages: no text a merge cannot be sure of, and one form of line ends for all three
    if lang.is_strict() {
        let form = strict::form(lang, [base, ours, theirs])?;
        if form.differs() {
            let (b, o, t) = (form.strip(base), form.strip(ours), form.strip(theirs));
            let (text, conflicts) = structural_with(lang, &b, &o, &t, None)?;
            return Ok((form.restore(&text), conflicts));
        }
    }
    let new_parser = || -> Result<Parser, String> {
        let mut p = Parser::new();
        p.set_language(&grammar).map_err(|e| e.to_string())?;
        Ok(p)
    };
    let mut parser = new_parser()?;
    // the three versions at once, each on its own thread (parsed and cut into declarations): parsing is most of the
    // merge's time
    let fresh = |s: &str| new_parser()?.parse(s, None).ok_or_else(|| "parse failed".to_string());
    let cut = |s: &str| -> Parsed {
        let tree = fresh(s)?;
        let f = file(lang, s, &tree);
        Ok((tree, f))
    };
    let (pb, po, pt) = match early.filter(|e| e.lang == lang) {
        Some(e) => {
            let [b, o, t] = e.join();
            (b, o, t)
        }
        None => std::thread::scope(|sc| {
            let o = sc.spawn(|| cut(ours));
            let t = sc.spawn(|| cut(theirs));
            let b = cut(base);
            let join = |h: std::thread::ScopedJoinHandle<'_, Parsed>| {
                h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
            };
            (b, join(o), join(t))
        }),
    };
    let ((tb, fb), (to, fo), (tt, ft)) = (pb?, po?, pt?);
    if lang.is_strict() {
        strict::readable(lang, [(&tb, &fb), (&to, &fo), (&tt, &ft)])?;
    }
    let mut parse = |s: &str| parser.parse(s, None).ok_or_else(|| "parse failed".to_string());
    let mut cx = Merging { strict: lang.strict(), conflicts: vec![], moved: HashSet::new() };
    let header = merge3_marked(&fb.header, &fo.header, &ft.header, "the file's header", &mut cx);
    let members = merge_list(&fb.members, &fo.members, &ft.members, &mut cx)?;
    let footer = merge3_marked(&fb.footer, &fo.footer, &ft.footer, "the file's end", &mut cx);
    let Merging { conflicts, moved, .. } = cx;
    let mut members = members;
    if lang == Lang::Json {
        json_commas(&mut members);
    }
    let out = format!("{header}{}{footer}", render_list(&members));
    // both sides inserting at one spot of an order-free list (enum variants, match arms, object keys): keep both
    let out = if conflicts.is_empty() {
        out
    } else {
        // lines both sides added alike (and base has not): what each side adjusted the same way
        let lines = |s: &str| s.lines().map(squash).filter(|l| !l.is_empty()).collect::<HashSet<_>>();
        let (lb, lo, lt) = (lines(base), lines(ours), lines(theirs));
        let both_added = lo.intersection(&lt).filter(|l| !lb.contains(*l)).cloned().collect();
        settle(lang, &out, &both_added, &mut parse)
    };
    let conflicts: Vec<String> = {
        let mut seen = HashSet::new();
        hunks(&out).into_iter().map(|h| h.label).filter(|l| seen.insert(l.clone())).collect()
    };
    let before = errors(&to).max(errors(&tt));
    // with conflicts, both ways of settling them must parse: the merge around them is sound
    let variants = if conflicts.is_empty() { vec![out.clone()] } else { vec![side(&out, true), side(&out, false)] };
    // the line counts are checked on another thread meanwhile; a syntax error is reported first, as before
    std::thread::scope(|sc| -> Result<(), String> {
        let ends: &[char] = if lang.is_strict() { &[',', ';'] } else { &[','] };
        let counted = sc.spawn(|| miscounted(ends, base, ours, theirs, &variants));
        let mut merged = vec![];
        for (i, v) in variants.iter().enumerate() {
            // in JSON, taking one side of a conflict can leave a comma missing or one too many where it meets the
            // merged rest: trivial to put right while settling it, so not held against the merge
            let v = if lang == Lang::Json && !conflicts.is_empty() { json_commas_text(v) } else { v.clone() };
            // the strict languages: a parse of its own (several of their scanners keep state an incremental parse
            // can miss), and every declaration and comment looked up in what it gives
            if lang.is_strict() {
                let tree = fresh(&v)?;
                let after = errors(&tree);
                if after > 0 {
                    return Err(format!("the merged file does not parse ({after} syntax errors)"));
                }
                let m = file(lang, &v, &tree);
                strict::preserved(lang, [&fb, &fo, &ft], &m, &moved)?;
                merged.push(m);
                continue;
            }
            // parsed again from the tree of the side it is closest to: only what changed is read anew
            let (src, tree) = if i == 0 { (ours, &to) } else { (theirs, &tt) };
            let tree = reparse(&mut parser, src, tree, &v)?;
            // debug builds (every test) check the incremental parse against a fresh one
            #[cfg(debug_assertions)]
            {
                let again = fresh(&v)?;
                debug_assert_eq!(tree.root_node().to_sexp(), again.root_node().to_sexp(), "incremental parse of {v:?}");
                debug_assert_eq!(errors(&tree), errors(&again));
            }
            let after = errors(&tree);
            if after > before {
                return Err(format!("the merged file does not parse ({after} syntax errors)"));
            }
        }
        strict::macros_hold(lang, [&fb, &fo, &ft], &merged)?;
        if let Some(line) = counted.join().unwrap_or_else(|e| std::panic::resume_unwind(e)) {
            return Err(format!("the merge would keep {line:?} a wrong number of times"));
        }
        Ok(())
    })?;
    // freeing the trees takes about as long as parsing one: on another thread, so the merge driver (a process that
    // exits next) does not wait for it
    std::thread::spawn(move || drop((tb, to, tt, parser)));
    Ok((out, conflicts))
}

/// `new` parsed incrementally from `old_tree`, the tree of `old`: the one edit that turns `old` into `new` (from the
/// first byte that differs to the last) is applied to the tree, and the parser reads anew only what it touches. The
/// tree is the one a fresh parse of `new` gives (tree-sitter's incremental parsing; `tests.rs` checks it on the
/// merge corpus).
pub(crate) fn reparse(parser: &mut Parser, old: &str, old_tree: &Tree, new: &str) -> Result<Tree, String> {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let max_tail = a.len().min(b.len()) - start;
    let tail = a.iter().rev().zip(b.iter().rev()).take(max_tail).take_while(|(x, y)| x == y).count();
    let point = |s: &[u8], at: usize| {
        let row = s[..at].iter().filter(|&&c| c == b'\n').count();
        let col = at - s[..at].iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
        tree_sitter::Point { row, column: col }
    };
    let (old_end, new_end) = (a.len() - tail, b.len() - tail);
    let mut tree = old_tree.clone();
    tree.edit(&tree_sitter::InputEdit {
        start_byte: start,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: point(a, start),
        old_end_position: point(a, old_end),
        new_end_position: point(b, new_end),
    });
    parser.parse(new, Some(&tree)).ok_or_else(|| "parse failed".to_string())
}

/// A line the merge keeps a wrong number of times, judged by counting lines alone: where only one side changed how
/// often a line occurs, the merge must have it as often as that side. Moving code keeps the counts, so this sees
/// what matching by keys can miss: a deletion lost because the other side moved the code under a new key, or code
/// kept twice. Lines with no letter or digit are not counted, nor a trailing separator (a comma; in the strict
/// languages a semicolon too: it ends the entries of an enum). With conflicts, `merged` holds both ways of settling
/// them, and the count must be reachable by one of them.
fn miscounted(ends: &[char], base: &str, ours: &str, theirs: &str, merged: &[String]) -> Option<String> {
    let count = |s| count(s, ends);
    fn count<'a>(s: &'a str, ends: &[char]) -> HashMap<&'a str, usize> {
        let mut m = HashMap::new();
        // a trailing comma separates, it is not content: putting one in between two kept elements is no change
        let lines = s.lines().map(|l| l.trim().trim_end_matches(ends).trim_end());
        for l in lines.filter(|l| l.chars().any(char::is_alphanumeric)) {
            *m.entry(l).or_insert(0) += 1;
        }
        m
    }
    let (cb, co, ct) = (count(base), count(ours), count(theirs));
    let cm: Vec<_> = merged.iter().map(|m| count(m)).collect();
    let get = |m: &HashMap<&str, usize>, l: &str| m.get(l).copied().unwrap_or(0);
    for &l in cb.keys().chain(co.keys()).chain(ct.keys()) {
        let (b, o, t) = (get(&cb, l), get(&co, l), get(&ct, l));
        let want = match (o == b, t == b) {
            (true, _) => t,
            (_, true) => o,
            _ => continue, // both sides changed it: no count to expect
        };
        let got = cm.iter().map(|m| get(m, l));
        let (lo, hi) = (got.clone().min().unwrap_or(0), got.max().unwrap_or(0));
        if !(lo..=hi).contains(&want) {
            return Some(l.to_string());
        }
    }
    None
}

/// Lines inside conflict markers, the markers included; a base section (`|||||||` .. `=======`) is not counted, so
/// texts with and without base sections compare.
pub fn marked_lines(text: &[u8]) -> usize {
    let mut n = 0;
    let (mut inside, mut base) = (false, false);
    for l in String::from_utf8_lossy(text).lines() {
        inside |= l.starts_with("<<<<<<< ");
        if inside && l.starts_with("||||||| ") {
            base = true;
        } else if base && l == "=======" {
            base = false;
        }
        n += usize::from(inside && !base);
        if l.starts_with(">>>>>>> ") {
            inside = false;
        }
    }
    n
}

/// One conflict in a text with markers: byte ranges of the whole of it and of each side's lines.
pub struct Hunk {
    /// What `<<<<<<< ours (…)` names: the declaration it is in; empty for git's own markers.
    pub label: String,
    pub whole: std::ops::Range<usize>,
    pub ours: std::ops::Range<usize>,
    /// The base section, when the markers carry one (`|||||||`).
    pub base: Option<std::ops::Range<usize>>,
    pub theirs: std::ops::Range<usize>,
}

/// The conflicts in a text with conflict markers, in order.
pub fn hunks(text: &str) -> Vec<Hunk> {
    /// A conflict being read: its label, where it and its ours lines start, and its `|||||||` and `=======` lines.
    struct Open {
        label: String,
        start: usize,
        ours: usize,
        base: Option<std::ops::Range<usize>>,
        sep: Option<std::ops::Range<usize>>,
    }
    let mut out = vec![];
    let mut pos = 0;
    let mut cur: Option<Open> = None;
    for line in text.split_inclusive('\n') {
        let l = line.trim_end_matches(['\n', '\r']);
        let end = pos + line.len();
        match &mut cur {
            None if l.starts_with("<<<<<<< ") => {
                let label = l[8..].trim().strip_prefix("ours").unwrap_or("").trim();
                let label = label.strip_prefix('(').and_then(|x| x.strip_suffix(')')).unwrap_or(label);
                cur = Some(Open { label: label.to_string(), start: pos, ours: end, base: None, sep: None });
            }
            Some(c) if c.base.is_none() && c.sep.is_none() && l.starts_with("||||||| ") => c.base = Some(pos..end),
            Some(c) if c.sep.is_none() && l == "=======" => c.sep = Some(pos..end),
            Some(c) if c.sep.is_some() && l.starts_with(">>>>>>> ") => {
                let sep = c.sep.clone().unwrap_or_default();
                out.push(Hunk {
                    label: std::mem::take(&mut c.label),
                    whole: c.start..end,
                    ours: c.ours..c.base.as_ref().map_or(sep.start, |b| b.start),
                    base: c.base.as_ref().map(|b| b.end..sep.start),
                    theirs: sep.end..pos,
                });
                cur = None;
            }
            _ => {}
        }
        pos = end;
    }
    out
}

/// Conflicts that lie inside one order-free list (enum variants, match arms, object keys) and consist of whole
/// elements in all three versions: merged element by element, by key, as declarations are.
fn settle(
    lang: Lang,
    text: &str,
    both_added: &HashSet<String>,
    parse: &mut impl FnMut(&str) -> Result<Tree, String>,
) -> String {
    let mut text = text.to_string();
    let mut skip = 0;
    loop {
        let hs = hunks(&text);
        let Some(i) = (skip..hs.len()).find(|&i| hs[i].base.is_some()) else { break };
        match settle_one(lang, &text, &hs, i, both_added, parse) {
            Some(t) => text = t,
            None => skip = i + 1,
        }
    }
    text
}

/// An element of a list inside a conflict.
struct Elem {
    key: String,
    /// Its text, with the separator after it, without the blank in front of it.
    text: String,
    comma: bool,
    /// Where in its text a comma goes: before a comment that ends its line.
    end: usize,
    /// The last of its side's section.
    last: bool,
    /// The value an enumerator of a strict language is given.
    value: Option<String>,
}

/// One side's section of a conflict as elements of an order-free list: (where that list starts, whether it separates
/// its elements with commas, its elements, the blank in front of the first, what follows the last). Judged in a text
/// where every other conflict takes our side. Last, the list's other lines (outside the conflict), squashed.
type Elems = (usize, bool, Vec<Elem>, String, String, HashSet<String>);

fn elements(
    lang: Lang,
    text: &str,
    hs: &[Hunk],
    i: usize,
    section: &str,
    parse: &mut impl FnMut(&str) -> Result<Tree, String>,
) -> Option<Option<Elems>> {
    if section.trim().is_empty() {
        return Some(None);
    }
    let mut probe = String::with_capacity(text.len());
    let (mut at, mut s) = (0, 0);
    for (j, x) in hs.iter().enumerate() {
        probe.push_str(&text[at..x.whole.start]);
        if j == i {
            s = probe.len();
            probe.push_str(section);
        } else {
            probe.push_str(&text[x.ours.clone()]);
        }
        at = x.whole.end;
    }
    probe.push_str(&text[at..]);
    let e = s + section.len();
    let tree = parse(&probe).ok()?;
    let (ts, te) = (s + section.len() - section.trim_start().len(), s + section.trim_end().len());
    let mut list = tree.root_node().descendant_for_byte_range(ts, te)?;
    while !lang.order_free(list.kind()) {
        list = list.parent()?;
    }
    // the conflict reaches out of the list (its opening or closing bracket is part of it)
    if list.has_error() || list.start_byte() > s || list.end_byte() < e {
        return None;
    }
    let src = probe.as_bytes();
    let commas = (0..list.child_count()).filter_map(|j| list.child(j)).any(|c| !c.is_named() && c.kind() == ",");
    let mut out: Vec<Elem> = vec![];
    let mut prev = s;
    let mut lead = String::new();
    for j in 0..list.named_child_count() {
        let k = list.named_child(j)?;
        if k.end_byte() <= ts || k.start_byte() >= te || k.kind().contains("comment") {
            continue; // outside, or a comment: it goes with the element after it
        }
        if let Some(st) = lang.strict() {
            if st.list_end.contains(&k.kind()) {
                continue; // what follows the enumerators in the same body
            }
            if k.start_byte() < prev || k.kind().starts_with("preproc_") {
                return None; // conditions inside the list
            }
        }
        if k.start_byte() < ts || k.end_byte() > te {
            return None; // an element only partly in the conflict
        }
        let mut end = k.end_byte();
        let next = k.next_sibling().filter(|n| !n.is_named() && n.kind() == ",");
        if let Some(n) = next {
            end = n.end_byte().min(e);
        }
        let code = end;
        if lang.is_strict() {
            // the comment behind an element on its line is about it
            let after: Vec<Node> = (0..list.child_count()).filter_map(|j| list.child(j)).collect();
            end = strict::line_comment(&probe, &after, end).min(e);
        }
        let seg = &probe[prev..end];
        if out.is_empty() {
            lead = seg[..seg.len() - seg.trim_start().len()].to_string();
        }
        let comma = probe[..code].trim_end().ends_with(',');
        let key = if lang.is_strict() { strict::element_key(lang, k, src) } else { element_key(k, src) };
        let text = seg.trim_start().to_string();
        let value = lang.strict().and_then(|_| strict::value(k, src)).map(String::from);
        out.push(Elem { key, end: text.len() - (end - code), text, comma, last: false, value });
        prev = end;
    }
    let last = out.last_mut()?;
    last.last = true;
    let around = probe[list.start_byte()..s].lines().chain(probe[e..list.end_byte()].lines()).map(squash).collect();
    Some(Some((list.start_byte(), commas, out, lead, probe[prev..e].to_string(), around)))
}

fn settle_one(
    lang: Lang,
    text: &str,
    hs: &[Hunk],
    i: usize,
    both_added: &HashSet<String>,
    parse: &mut impl FnMut(&str) -> Result<Tree, String>,
) -> Option<String> {
    let h = &hs[i];
    let section = |r: &std::ops::Range<usize>| text[r.clone()].to_string();
    let (bs, os, ts) = (section(h.base.as_ref()?), section(&h.ours), section(&h.theirs));
    let b = elements(lang, text, hs, i, &bs, parse)?;
    let o = elements(lang, text, hs, i, &os, parse)?;
    let t = elements(lang, text, hs, i, &ts, parse)?;
    // all in one list (the text in front of the conflict is the same in all three probes)
    let starts: HashSet<usize> = [&b, &o, &t].iter().filter_map(|x| x.as_ref().map(|x| x.0)).collect();
    if starts.len() != 1 {
        return None;
    }
    let commas = [&b, &o, &t].iter().any(|x| x.as_ref().is_some_and(|x| x.1));
    let around: HashSet<String> = [&o, &t].iter().filter_map(|x| x.as_ref()).flat_map(|x| x.5.clone()).collect();
    let none = || (0, false, vec![], String::new(), String::new(), HashSet::new());
    let ((_, _, be, ..), (_, _, oe, olead, otail, _), (_, _, te, tlead, ttail, _)) =
        (b.unwrap_or_else(none), o.unwrap_or_else(none), t.unwrap_or_else(none));
    for l in [&be, &oe, &te] {
        let keys: HashSet<&str> = l.iter().map(|e| e.key.as_str()).collect();
        if keys.len() != l.len() {
            return None;
        }
    }
    let find = |l: &[Elem], k: &str| l.iter().position(|e| e.key == k);
    let mut decided: HashMap<&str, Option<&Elem>> = HashMap::new();
    // an element both sides changed the same way, while both also added some: likely an adjustment to each one's
    // own addition (renumbering), which the other's addition needs done again
    let (mut alike, mut added) = (false, [false; 2]);
    for e in oe.iter().chain(&te).chain(&be) {
        let k = e.key.as_str();
        if decided.contains_key(k) {
            continue;
        }
        let (x, y, z) = (find(&oe, k).map(|i| &oe[i]), find(&te, k).map(|i| &te[i]), find(&be, k).map(|i| &be[i]));
        // in the strict languages the comma an element gets when another one follows it is not a change
        let bare = |e: &Elem| match lang.is_strict() {
            true => squash(&format!("{} {}", e.text[..e.end].trim_end().trim_end_matches(','), &e.text[e.end..])),
            false => squash(&e.text),
        };
        let same = |p: &Elem, q: &Elem| bare(p) == bare(q);
        alike |= matches!((z, x, y), (Some(z), Some(x), Some(y)) if same(x, y) && !same(z, x));
        added[0] |= z.is_none() && x.is_some() && y.is_none_or(|y| !same(x.unwrap(), y));
        added[1] |= z.is_none() && y.is_some() && x.is_none_or(|x| !same(x, y.unwrap()));
        let d = match (z, x, y) {
            (_, Some(x), Some(y)) if same(x, y) => Some(x),
            (Some(z), Some(x), y) if same(z, x) => y,
            (Some(z), x, Some(y)) if same(z, y) => x,
            (Some(z), Some(x), None) | (Some(z), None, Some(x)) if same(z, x) => None,
            (None, Some(x), None) | (None, None, Some(x)) => Some(x),
            (Some(_), None, None) => None,
            _ => return None, // changed on both sides, or deleted on one and changed on the other
        };
        decided.insert(k, d);
    }
    // two enumerators added with one value: each side took the next free one
    let new = |l: &[Elem]| -> HashSet<String> {
        l.iter().filter(|e| find(&be, &e.key).is_none()).filter_map(|e| e.value.clone()).collect()
    };
    let twice = |l: &[Elem], m: &[Elem]| {
        let add = l.iter().filter(|e| find(&be, &e.key).is_none() && find(m, &e.key).is_none());
        add.filter_map(|e| e.value.clone()).any(|v| new(m).contains(&v))
    };
    if twice(&oe, &te) || twice(&te, &oe) {
        return None;
    }
    // the same, where git's line merge took a change made alike on both sides outside this conflict
    alike |= around.iter().any(|l| both_added.contains(l));
    if alike && added[0] && added[1] {
        return None;
    }
    // ours' order; theirs' additions after the element they follow there
    let mut out: Vec<&Elem> = oe.iter().filter_map(|e| decided[e.key.as_str()]).collect();
    // past ours' own additions from `c` on
    let skip = |out: &[&Elem], mut c: usize| {
        while out.get(c).is_some_and(|x| find(&te, &x.key).is_none() && find(&be, &x.key).is_none()) {
            c += 1;
        }
        c
    };
    let mut cursor = skip(&out, 0);
    for e in &te {
        if let Some(p) = out.iter().position(|x| x.key == e.key) {
            cursor = skip(&out, p + 1);
        } else if find(&oe, &e.key).is_none()
            && let Some(Some(x)) = decided.get(e.key.as_str())
        {
            out.insert(cursor, x);
            cursor += 1;
        }
    }
    let (lead, tail) = if oe.is_empty() { (tlead, ttail) } else { (olead, otail) };
    let indent = lead.rsplit('\n').next().unwrap_or("").to_string();
    let mut merged = String::new();
    for (n, e) in out.iter().enumerate() {
        merged.push_str(if n == 0 { &lead } else { "\n" });
        if n > 0 {
            merged.push_str(&indent);
        }
        merged.push_str(&e.text[..e.end]);
        // it was last where it came from, so it had no comma; now something follows it
        if commas && !e.comma && e.last && n + 1 < out.len() {
            merged.push(',');
        }
        merged.push_str(&e.text[e.end..]);
    }
    merged.push_str(&tail);
    Some(format!("{}{merged}{}", &text[..h.whole.start], &text[h.whole.end..]))
}

/// What names an element of a list: its name, key, field or pattern, else its first part.
fn element_key(n: Node, src: &[u8]) -> String {
    let k = ["name", "key", "field", "pattern", "value"]
        .iter()
        .find_map(|f| n.child_by_field_name(f))
        .or_else(|| n.named_child(0))
        .unwrap_or(n);
    squash(std::str::from_utf8(&src[k.byte_range()]).unwrap_or(""))
}

/// One side of every conflict in `text`: ours (`<<<<<<<` .. `=======`) or theirs (`=======` .. `>>>>>>>`).
fn side(text: &str, ours: bool) -> String {
    #[derive(PartialEq)]
    enum S {
        Out,
        Ours,
        Base,
        Theirs,
    }
    let mut st = S::Out;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let l = line.trim_end_matches(['\n', '\r']);
        match st {
            S::Out if l.starts_with("<<<<<<< ") => st = S::Ours,
            S::Ours | S::Base if l == "=======" => st = S::Theirs,
            S::Ours if l.starts_with("||||||| ") => st = S::Base,
            S::Theirs if l.starts_with(">>>>>>> ") => st = S::Out,
            S::Out => out.push_str(line),
            S::Ours if ours => out.push_str(line),
            S::Theirs if !ours => out.push_str(line),
            _ => {}
        }
    }
    out
}

// ---------- cutting a file into declarations ----------

#[derive(Clone, Debug, PartialEq)]
struct Chunk {
    key: String,
    /// A statement that is not a declaration (merged by sequence, see `merge_list`).
    anon: bool,
    /// First in the list it was cut from (its prefix then has no line break in front).
    first: bool,
    /// Comments, attributes and blank lines in front of it.
    prefix: String,
    body: Body,
    more: Option<Box<More>>,
}

/// What is kept of a declaration of a strict language beside its text.
#[derive(Clone, Debug, PartialEq)]
struct More {
    /// Where in its text the line on which its body opens ends: its signature is before that.
    split: usize,
    /// First in its list: what separates it from the next one there.
    gap: String,
    /// The name it takes in its scope, and whether overloads can share it.
    slot: Option<(String, bool)>,
    /// `public:` and the like: it rules what follows it.
    label: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Body {
    Leaf(String),
    Container { header: String, members: Vec<Chunk>, footer: String },
}

impl Body {
    fn render(&self) -> String {
        match self {
            Body::Leaf(s) => s.clone(),
            Body::Container { header, members, footer } => format!("{header}{}{footer}", render_list(members)),
        }
    }
}

impl Chunk {
    fn text(&self) -> String {
        format!("{}{}", self.prefix, self.body.render())
    }
}

struct File {
    header: String,
    members: Vec<Chunk>,
    footer: String,
}

fn file(lang: Lang, src: &str, tree: &Tree) -> File {
    if lang == Lang::Markdown {
        return markdown::file(src, tree);
    }
    let (mut members, end) = list(lang, src, tree.root_node(), 0);
    // a licence or module comment separated by a blank line from the first declaration is the file's header
    let mut header = String::new();
    if let Some(first) = members.first_mut()
        && let Some(i) = match lang.is_strict() {
            true => strict::header_end(lang, src, tree.root_node(), first.prefix.len()),
            false => first.prefix.rfind("\n\n").map(|i| i + 2),
        }
    {
        header = first.prefix[..i].to_string();
        first.prefix = first.prefix[i..].to_string();
    }
    File { header, members, footer: src[end..].to_string() }
}

/// Where the line holding `pos` starts, when only blanks precede it on that line (not before `min`).
fn line_start(src: &str, pos: usize, min: usize) -> usize {
    let b = src.as_bytes();
    let mut k = pos;
    while k > min && matches!(b[k - 1], b' ' | b'\t') {
        k -= 1;
    }
    if k > min && b[k - 1] == b'\n' { k } else { pos }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The declarations among `parent`'s children, each with the text in front of it from `start` on; returns them
/// and where the last one ends.
fn list(lang: Lang, src: &str, parent: Node, start: usize) -> (Vec<Chunk>, usize) {
    let kids: Vec<Node> = match lang.strict() {
        Some(s) => strict::kids(s, parent),
        None => (0..parent.child_count()).filter_map(|i| parent.child(i)).collect(),
    };
    items(lang, src, &kids, start)
}

/// [`list`] of some neighbouring nodes.
fn items(lang: Lang, src: &str, kids: &[Node], start: usize) -> (Vec<Chunk>, usize) {
    let bytes = src.as_bytes();
    let strict = lang.strict();
    let mut out: Vec<Chunk> = vec![];
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut names = strict.map(|_| strict::Names::new(lang, kids, bytes));
    let mut prev = start;
    let mut next = 0;
    while let Some(&c) = kids.get(next) {
        let i = next;
        next += 1;
        if !c.is_named() || c.start_byte() < prev {
            continue;
        }
        // Swift's `#if` ... `#endif` are single nodes in the list: together they are one scope
        if let Some(group) = strict.and_then(|_| strict::Group::at(lang, kids, i, bytes)) {
            let (body, end) = group.cut(lang, src, kids);
            next = group.close + 1;
            let end = strict::line_comment(src, &kids[next..], end);
            let body = match body {
                Body::Container { header, members, footer } => {
                    Body::Container { header, members, footer: footer + &src[group.end(kids)..end] }
                }
                leaf => leaf,
            };
            let more = More { split: 0, gap: String::new(), slot: None, label: false };
            let prefix = src[prev..c.start_byte()].to_string();
            let key = numbered(&mut seen, group.key);
            out.push(Chunk { key, anon: false, first: out.is_empty(), prefix, body, more: Some(Box::new(more)) });
            prev = end;
            continue;
        }
        let role = lang.role(c, bytes);
        if matches!(role, Role::Trivia) {
            continue;
        }
        let mut end = c.end_byte();
        // a separator right after a declaration goes with it
        if let Some(nx) = kids.get(i + 1)
            && !nx.is_named()
            && (matches!(nx.kind(), ";" | ",") || (strict.is_some() && nx.kind() == ":"))
        {
            end = nx.end_byte();
        }
        // a TOML table or key ends with its last line's break (the grammar gives a table the blank lines after it
        // as well, the file's last one none): the blank lines go in front of what follows, as in code
        if lang == Lang::Toml {
            end = c.start_byte() + src[c.start_byte()..end].trim_end().len();
            if src[end..].starts_with('\n') {
                end += 1;
            }
        }
        let mut role = role;
        if let Some(s) = strict {
            // the clauses of one function, its signature and its equations: one declaration
            if let Some((last, to)) = strict::cluster(lang, s, kids, i, bytes) {
                next = last + 1;
                end = to;
            }
            if lang == Lang::Scala {
                end = strict::without_next_comments(src, c, end);
            }
            // a directive's node holds its line break; a comment behind a declaration on its line is about it
            end = c.start_byte() + src[c.start_byte()..end].trim_end().len();
            end = strict::line_comment(src, &kids[next..], end);
            // a body with nothing to merge member by member
            if let Role::Container(_, b) = &role
                && strict::members_start(lang, src, *b).is_none()
                && let Role::Container(key, _) = role
            {
                role = Role::Entity(key);
            }
        }
        let prefix = src[prev..c.start_byte()].to_string();
        let text = &src[c.start_byte()..end];
        let (key, anon, body) = match role {
            Role::Container(key, b) => {
                let s = match strict.and_then(|_| strict::members_start(lang, src, b)) {
                    Some(s) => s,
                    None => {
                        let mut parts = (0..b.named_child_count()).filter_map(|j| b.named_child(j));
                        let first = parts.find(|f| !lang.header_part(b, *f));
                        first.map(|f| line_start(src, f.start_byte(), b.start_byte())).unwrap_or(b.start_byte())
                    }
                };
                // an empty `#else` ends before the line break its members would start behind
                let s = s.min(end);
                let (members, mend) = list(lang, src, b, s);
                let body = Body::Container {
                    header: src[c.start_byte()..s].to_string(),
                    members,
                    footer: src[mend.max(s)..end].to_string(),
                };
                (key, false, body)
            }
            Role::Entity(key) => (key, false, Body::Leaf(text.to_string())),
            Role::Import => (format!("import {}", lang.import_key(c, bytes)), false, Body::Leaf(text.to_string())),
            _ => (format!("anon {}", squash(text)), true, Body::Leaf(text.to_string())),
        };
        let more = strict.map(|s| {
            Box::new(More {
                split: strict::signature_end(src, c, end),
                gap: String::new(),
                slot: if anon { None } else { (s.slot)(&key, c, bytes) },
                label: c.kind() == "access_specifier",
            })
        });
        let key = match &mut names {
            Some(n) if !anon => n.of(key, c, bytes),
            _ => key,
        };
        let key = numbered(&mut seen, key);
        out.push(Chunk { key, anon, first: out.is_empty(), prefix, body, more });
        prev = end;
    }
    strict::set_gap(&mut out);
    (out, prev)
}

/// `key`, or `key #2` for the second of that name in one list.
fn numbered(seen: &mut HashMap<String, usize>, key: String) -> String {
    let n = seen.entry(key.clone()).or_insert(0);
    *n += 1;
    if *n > 1 { format!("{key} #{n}") } else { key }
}

fn render_list(chunks: &[Chunk]) -> String {
    let mut out = String::new();
    for (i, c) in chunks.iter().enumerate() {
        let mut s = c.text();
        let lead = s.len() - s.trim_start().len();
        if i > 0 && c.first && !s[..lead].contains('\n') {
            // it was first where it came from: nothing separates it from what is now in front of it
            match &c.more {
                Some(m) => s.insert_str(0, &m.gap),
                None => s.insert(0, '\n'),
            }
        } else if i > 0 && c.more.is_some() && !s[..lead].contains('\n') && strict::needs_line(&out, &s) {
            s.insert(0, '\n');
        }
        if i == 0 && !c.first {
            s = s.trim_start_matches(['\n', '\r']).to_string();
        }
        out.push_str(&s);
    }
    out
}

fn errors(t: &Tree) -> usize {
    let mut n = 0;
    let mut cur = t.walk();
    'walk: loop {
        let node = cur.node();
        if node.is_error() || node.is_missing() {
            n += 1;
        }
        if node.has_error() && cur.goto_first_child() {
            continue;
        }
        loop {
            if cur.goto_next_sibling() {
                continue 'walk;
            }
            if !cur.goto_parent() {
                break 'walk;
            }
        }
    }
    n
}

// ---------- merging ----------

/// The state of one merge.
struct Merging {
    strict: Option<&'static Strict>,
    /// The declarations left with conflict markers.
    conflicts: Vec<String>,
    /// The declarations matched as moved, old key and new.
    moved: HashSet<String>,
}

/// Three-way merge of a piece of text: one side's change, else a clean line merge.
fn merge3(b: &str, o: &str, t: &str) -> Option<String> {
    if o == t || b == t {
        return Some(o.to_string());
    }
    if b == o {
        return Some(t.to_string());
    }
    match line_merge(b.as_bytes(), o.as_bytes(), t.as_bytes()) {
        Ok((m, true)) => String::from_utf8(m).ok(),
        _ => None,
    }
}

/// `merge3`, or when both sides changed the same lines: a line merge with conflict markers kept to this piece
/// (`what` is added to the conflicts).
fn merge3_marked(b: &str, o: &str, t: &str, what: &str, cx: &mut Merging) -> String {
    if let Some(m) = merge3(b, o, t) {
        return m;
    }
    cx.conflicts.push(what.to_string());
    // a piece begins with the line break that ends the line before it: keep that out of the markers
    let lead = |s: &str| s.len() - s.trim_start_matches(['\n', '\r']).len();
    let l = if o.is_empty() { lead(t) } else { lead(o) };
    let cut = |s: &str| s[lead(s).min(l)..].to_string();
    let (b, o2, t2) = (cut(b), cut(o), cut(t));
    // markers need whole lines: merge with a final line break, then drop it again
    let pad = |s: &str| if s.is_empty() || s.ends_with('\n') { s.to_string() } else { format!("{s}\n") };
    let padded = !o.ends_with('\n') && !t.ends_with('\n');
    let ours_label = format!("ours ({what})");
    let labels = [ours_label.as_str(), "base", "theirs"];
    let merged = match merge_file(pad(&b).as_bytes(), pad(&o2).as_bytes(), pad(&t2).as_bytes(), labels) {
        Ok((m, _)) => String::from_utf8_lossy(&m).into_owned(),
        Err(_) => {
            format!("<<<<<<< {ours_label}\n{}||||||| base\n{}=======\n{}>>>>>>> theirs\n", pad(&o2), pad(&b), pad(&t2))
        }
    };
    let merged = if padded { merged.strip_suffix('\n').unwrap_or(&merged).to_string() } else { merged };
    format!("{}{merged}", &(if o.is_empty() { t } else { o })[..l])
}

fn merge_chunk(b: Option<&Chunk>, o: &Chunk, t: &Chunk, cx: &mut Merging) -> Result<Chunk, String> {
    if let (
        Some(Chunk { prefix: bp, body: Body::Container { header: bh, members: bm, footer: bf }, .. }),
        Body::Container { header: oh, members: om, footer: of },
        Body::Container { header: th, members: tm, footer: tf },
    ) = (b, &o.body, &t.body)
    {
        let start = format!("the start of {}", o.key);
        let body = Body::Container {
            header: merge3_marked(bh, oh, th, &start, cx),
            members: merge_list(bm, om, tm, cx)?,
            footer: merge3_marked(bf, of, tf, &format!("the end of {}", o.key), cx),
        };
        let prefix = merge3_marked(bp, &o.prefix, &t.prefix, &format!("the comments before {}", o.key), cx);
        return Ok(Chunk { prefix, body, first: o.first || (cx.strict.is_some() && t.first), ..o.clone() });
    }
    let text = merge_leaf(b, o, t, &o.key, cx)?;
    let first = o.first || (cx.strict.is_some() && t.first);
    Ok(Chunk { prefix: String::new(), body: Body::Leaf(text), first, ..o.clone() })
}

/// `s` with commas put right line by line: none before a closing `}` / `]`, one after a value followed by another
/// key or value on the next line. Only to judge whether a way of settling a JSON conflict parses.
fn json_commas_text(s: &str) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let mut out = String::with_capacity(s.len());
    for (i, l) in lines.iter().enumerate() {
        let next = lines[i + 1..].iter().map(|x| x.trim()).find(|x| !x.is_empty()).unwrap_or("");
        let t = l.trim_end();
        let closes = next.starts_with('}') || next.starts_with(']');
        let opens = t.ends_with('{') || t.ends_with('[') || t.ends_with(',') || t.ends_with(':') || t.is_empty();
        if t.ends_with(',') && closes {
            out.push_str(&t[..t.len() - 1]);
        } else if !opens && !closes && !next.is_empty() && !t.trim_start().starts_with("//") {
            out.push_str(t);
            out.push(',');
        } else {
            out.push_str(t);
        }
        out.push('\n');
    }
    out
}

/// JSON separates members with commas and allows none after the last: put them right after a merge that put
/// members in new places (both sides adding keys at the end of an object). Members with conflict markers are left.
fn json_commas(members: &mut [Chunk]) {
    let n = members.len();
    for (i, c) in members.iter_mut().enumerate() {
        if let Body::Container { members: inner, .. } = &mut c.body {
            json_commas(inner);
        }
        if c.text().contains("<<<<<<< ") {
            continue;
        }
        let tail = match &mut c.body {
            Body::Leaf(s) => s,
            Body::Container { footer, .. } => footer,
        };
        let end = tail.trim_end().len();
        let has = tail[..end].ends_with(',');
        if i + 1 < n && !has {
            tail.insert(end, ',');
        } else if i + 1 == n && has {
            tail.remove(end - 1);
        }
    }
}

/// Its text up to the end of the first line of the declaration itself (the signature, with the comments and
/// attributes in front), and the rest.
fn head(c: &Chunk) -> (String, String) {
    let t = c.text();
    let body = &t[c.prefix.len()..];
    let at = c.prefix.len() + body.find('\n').map_or(body.len(), |i| i + 1);
    (t[..at].to_string(), t[at..].to_string())
}

/// A declaration's three versions merged: the signature line and the rest each on their own when both merge
/// cleanly so (a changed signature on one side and a changed first line of the body on the other are next to each
/// other, a conflict to git's line merge, and no conflict here), else `merge3_marked` of the whole.
fn merge_leaf(b: Option<&Chunk>, o: &Chunk, t: &Chunk, what: &str, cx: &mut Merging) -> Result<String, String> {
    if cx.strict.is_some() {
        // comments, signature and body each on their own
        if let Some(b) = b
            && let Some(text) = strict::merge_parts(b, o, t, what)?
        {
            return Ok(text);
        }
        let base = b.map(Chunk::text).unwrap_or_default();
        return Ok(merge3_marked(&base, &o.text(), &t.text(), what, cx));
    }
    let none = (String::new(), String::new());
    let (bh, br) = b.map(head).unwrap_or(none);
    let ((oh, or), (th, tr)) = (head(o), head(t));
    if !bh.is_empty()
        && let (Some(h), Some(r)) = (merge3(&bh, &oh, &th), merge3(&br, &or, &tr))
    {
        return Ok(format!("{h}{r}"));
    }
    Ok(merge3_marked(&format!("{bh}{br}"), &o.text(), &t.text(), what, cx))
}

/// `l` with each run of statements outside declarations joined into one piece, keyed by what comes before it.
fn runs(l: &[Chunk]) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = vec![];
    let mut seen: HashMap<String, usize> = HashMap::new();
    for c in l {
        match out.last_mut() {
            Some(last) if c.anon && last.key.starts_with(strict::RUN) => {
                let Body::Leaf(s) = &mut last.body else { unreachable!("runs are leaves") };
                s.push_str(&c.text());
            }
            _ if c.anon => {
                let after = out.last().map_or("at the start".to_string(), |p| format!("after {}", p.key));
                let n = seen.entry(after.clone()).or_insert(0);
                *n += 1;
                let key =
                    if *n > 1 { format!("the statements {after} #{n}") } else { format!("the statements {after}") };
                out.push(Chunk { key, anon: false, body: Body::Leaf(c.body.render()), ..c.clone() });
            }
            _ => out.push(c.clone()),
        }
    }
    out
}

/// Declarations `x` moved, base key → `x`'s new key: gone from `x` or mostly emptied there, while a declaration new
/// in `x` holds most of its lines, and changed by `y` (else there is nothing to carry over). Containers and
/// declarations of fewer than three lines are not matched: too little to tell a move by.
fn moves(b: &[Chunk], x: &[Chunk], y: &[Chunk]) -> HashMap<String, String> {
    let has = |l: &[Chunk], k: &str| l.iter().any(|c| c.key == k);
    let leaf = |c: &Chunk| !c.anon && matches!(c.body, Body::Leaf(_));
    let mut out = HashMap::new();
    let mut taken = HashSet::new();
    for z in b.iter().filter(|z| leaf(z)) {
        let Some(zy) = y.iter().find(|c| c.key == z.key) else { continue };
        let zt = z.text();
        // the cheap tests first: unchanged by `y`, or too short
        if !leaf(zy) || zy.text() == zt || content(&zt).len() < 3 {
            continue;
        }
        let stays = x.iter().find(|c| c.key == z.key).is_some_and(|zx| share(&zt, &zx.text()) >= 0.5);
        if stays {
            continue;
        }
        let best = x
            .iter()
            .filter(|n| leaf(n) && !has(b, &n.key) && !has(y, &n.key) && !taken.contains(&n.key))
            .map(|n| (share(&zt, &n.text()), n))
            .filter(|(sh, _)| *sh >= 0.5)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, n)) = best {
            taken.insert(n.key.clone());
            out.insert(z.key.clone(), n.key.clone());
        }
    }
    out
}

/// The lines of `s` with a letter or digit, trimmed.
fn content(s: &str) -> Vec<&str> {
    s.lines().map(str::trim).filter(|l| l.chars().any(char::is_alphanumeric)).collect()
}

/// The share of `a`'s content lines that `b` has too (as many times).
fn share(a: &str, b: &str) -> f64 {
    let la = content(a);
    let mut lb: HashMap<&str, usize> = HashMap::new();
    for l in content(b) {
        *lb.entry(l).or_insert(0) += 1;
    }
    let hit =
        la.iter().filter(|l| lb.get(*l).is_some_and(|n| *n > 0) && lb.get_mut(*l).map(|n| *n -= 1).is_some()).count();
    if la.is_empty() { 0.0 } else { hit as f64 / la.len() as f64 }
}

/// Merge three lists of declarations by key.
fn merge_list(b: &[Chunk], o: &[Chunk], t: &[Chunk], cx: &mut Merging) -> Result<Vec<Chunk>, String> {
    let anon = |l: &[Chunk]| l.iter().filter(|c| c.anon).map(Chunk::text).collect::<Vec<_>>();
    let (ab, ao, at) = (anon(b), anon(o), anon(t));
    if ao != ab && at != ab && ao != at {
        // both sides changed statements: merge each run of them as one piece, named by the declaration before it
        let (b, o, t) = (runs(b), runs(o), runs(t));
        if let Some(s) = cx.strict {
            strict::same_runs(s, &b, &o, &t)?;
        }
        return merge_list(&b, &o, &t, cx);
    }
    if cx.strict.is_some() {
        strict::unambiguous(b, o, t)?;
        strict::edited_imports(b, o, t)?;
        strict::edited_signatures(b, o, t)?;
    }
    let find = |l: &[Chunk], k: &str| l.iter().position(|c| c.key == k);
    // declarations one side moved (renamed, or extracted into a new one) while the other changed them in place
    let (mut mo, mut mt) = match cx.strict {
        Some(_) => (strict::moves(b, o, t)?, strict::moves(b, t, o)?),
        None => (moves(b, o, t), moves(b, t, o)),
    };
    let both: Vec<String> = mo.keys().filter(|k| mt.contains_key(*k)).cloned().collect();
    for k in both {
        mo.remove(&k);
        mt.remove(&k);
    }
    cx.moved.extend(mo.iter().chain(&mt).flat_map(|(from, to)| [from.clone(), to.clone()]));
    let moved_to: HashMap<&str, &str> = mo.iter().chain(&mt).map(|(from, to)| (to.as_str(), from.as_str())).collect();
    let strict = cx.strict.is_some();
    // what becomes of each key: Some(chunk) kept, None dropped
    let mut decided: HashMap<String, Option<Chunk>> = HashMap::new();
    let mut keys: Vec<&str> = vec![];
    let mut seen = HashSet::new();
    for c in o.iter().chain(t).chain(b) {
        if seen.insert(c.key.as_str()) {
            keys.push(&c.key);
        }
    }
    for k in keys {
        let (cb, co, ct) = (find(b, k).map(|i| &b[i]), find(o, k).map(|i| &o[i]), find(t, k).map(|i| &t[i]));
        // in the strict languages the blank lines in front of a declaration are not part of it
        let lines = |c: &Chunk| c.text().trim_start_matches(['\n', '\r']).to_string();
        let same = |x: &Chunk, y: &Chunk| if strict { lines(x) == lines(y) } else { x.text() == y.text() };
        if mo.contains_key(k) || mt.contains_key(k) {
            // what stayed of it on the side that moved it out; the other side's changes went with it
            let stayed = if mo.contains_key(k) { co } else { ct };
            decided.insert(k.to_string(), stayed.cloned());
            continue;
        }
        if let Some(from) = moved_to.get(k) {
            let z = &b[find(b, from).expect("moved from base")];
            let (x, y) = if mo.contains_key(*from) {
                (co.expect("moved to ours"), &t[find(t, from).expect("changed by theirs")])
            } else {
                (&o[find(o, from).expect("changed by ours")], ct.expect("moved to theirs"))
            };
            let text = merge_leaf(Some(z), x, y, k, cx)?;
            let at = co.or(ct).expect("added on one side");
            decided.insert(k.to_string(), Some(Chunk { prefix: String::new(), body: Body::Leaf(text), ..at.clone() }));
            continue;
        }
        let d = match (cb, co, ct) {
            // (the blank lines in front of it as the side that changed them has them)
            (Some(z), Some(x), Some(y)) if strict && same(x, y) && x.text() == z.text() => {
                Some(Chunk { first: x.first || y.first, ..y.clone() })
            }
            (_, Some(x), Some(y)) if same(x, y) => Some(x.clone()),
            (Some(z), Some(x), Some(y)) if same(z, x) => {
                Some(Chunk { first: x.first || (strict && y.first), ..y.clone() })
            }
            (Some(z), Some(x), Some(y)) if same(z, y) => Some(x.clone()),
            (z, Some(x), Some(y)) => Some(merge_chunk(z, x, y, cx)?),
            (Some(z), Some(x), None) | (Some(z), None, Some(x)) if strict && !same(z, x) && strict::conditional(k) => {
                return Err(format!("{k} was changed on one side and is gone, or has another condition, on the other"));
            }
            // deleted on one side, changed on the other: a conflict between the change and nothing
            (Some(z), Some(x), None) if !same(z, x) => {
                let text = merge3_marked(&z.text(), &x.text(), "", &format!("{k} (deleted by theirs)"), cx);
                Some(Chunk { prefix: String::new(), body: Body::Leaf(text), ..x.clone() })
            }
            (Some(z), None, Some(y)) if !same(z, y) => {
                let text = merge3_marked(&z.text(), "", &y.text(), &format!("{k} (deleted by ours)"), cx);
                Some(Chunk { prefix: String::new(), body: Body::Leaf(text), ..y.clone() })
            }
            (Some(_), Some(_), None) | (Some(_), None, Some(_)) => None,
            (None, Some(x), None) => Some(x.clone()),
            (None, None, Some(y)) => Some(y.clone()),
            (_, None, None) => None,
        };
        decided.insert(k.to_string(), d);
    }
    if let Some(s) = cx.strict {
        return strict::arrange(s, b, o, t, &decided);
    }
    // ours' order; theirs' additions after the declaration they follow there
    let mut out: Vec<Chunk> = o.iter().filter_map(|c| decided[&c.key].clone()).collect();
    let mut cursor = 0;
    for c in t {
        if let Some(i) = out.iter().position(|x| x.key == c.key) {
            cursor = i + 1;
            // after ours' own additions that follow it
            while out.get(cursor).is_some_and(|x| find(t, &x.key).is_none() && find(b, &x.key).is_none()) {
                cursor += 1;
            }
        } else if find(o, &c.key).is_none()
            && let Some(Some(k)) = decided.get(&c.key)
        {
            out.insert(cursor, k.clone());
            cursor += 1;
        }
    }
    Ok(out)
}

// ---------- external tools ----------

/// The git binary: the one in `GIT_EXEC_PATH` when git started this process (a merge driver), else `git` from the
/// path (on macOS `/usr/bin/git` is an `xcrun` shim that costs ~10 ms per call).
fn git_program() -> std::ffi::OsString {
    static PROGRAM: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();
    PROGRAM
        .get_or_init(|| {
            std::env::var_os("GIT_EXEC_PATH")
                .filter(|d| !d.is_empty())
                .map(|d| Path::new(&d).join("git"))
                .filter(|g| g.is_file())
                .map(|g| g.into_os_string())
                .unwrap_or_else(|| "git".into())
        })
        .clone()
}

fn which(tool: &str) -> bool {
    Command::new(tool).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// `git merge-file -p --diff3`: (result, clean).
pub fn line_merge(base: &[u8], ours: &[u8], theirs: &[u8]) -> Result<(Vec<u8>, bool), String> {
    merge_file(base, ours, theirs, ["ours", "base", "theirs"])
}

/// `git merge-file -p --diff3` with these marker labels (ours, base, theirs). Always with base sections, whatever
/// the user's `merge.conflictStyle`: without it git takes that setting, and a `merge`-style conflict is trimmed to
/// fewer lines than a `diff3` one, so whether a structural result beats the line merge would depend on who runs it.
fn merge_file(base: &[u8], ours: &[u8], theirs: &[u8], labels: [&str; 3]) -> Result<(Vec<u8>, bool), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let p = |n: &str, d: &[u8]| -> Result<std::path::PathBuf, String> {
        let f = dir.path().join(n);
        std::fs::write(&f, d).map_err(|e| e.to_string())?;
        Ok(f)
    };
    let (b, o, t) = (p("base", base)?, p("ours", ours)?, p("theirs", theirs)?);
    merge_file_at(&b, &o, &t, labels)
}

/// [`merge_file`] of three files as they are (only read).
fn merge_file_at(b: &Path, o: &Path, t: &Path, labels: [&str; 3]) -> Result<(Vec<u8>, bool), String> {
    let out = Command::new(git_program())
        .args(["merge-file", "-p", "-L", labels[0], "-L", labels[1], "-L", labels[2]])
        .arg("--diff3")
        .args([o, b, t])
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("git merge-file: {e}"))?;
    match out.status.code() {
        Some(0) => Ok((out.stdout, true)),
        Some(n) if (1..=127).contains(&n) => Ok((out.stdout, false)),
        _ => Err("git merge-file failed".into()),
    }
}

/// `mergiraf merge --git`, when installed: the merged text if it is clean.
fn mergiraf(path: &str, base: &[u8], ours: &[u8], theirs: &[u8]) -> Option<Vec<u8>> {
    let dir = tempfile::tempdir().ok()?;
    let ext = Path::new(path).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let f = |n: &str, d: &[u8]| {
        let p = dir.path().join(format!("{n}{ext}"));
        std::fs::write(&p, d).ok().map(|_| p)
    };
    let (b, o, t) = (f("base", base)?, f("ours", ours)?, f("theirs", theirs)?);
    let st = Command::new("mergiraf")
        .args(["merge", "--git"])
        .args([&b, &o, &t])
        .args(["-p", path])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if st.success() { std::fs::read(&o).ok() } else { None }
}

#[cfg(test)]
mod tests;

//! The exact cases of `tests/langs1/<language>.txt` and `tests/langs2/<language>.txt`, and what is asked of all of
//! them: used by `langs1.rs`, `langs2.rs` and the property tests.
//!
//! ```text
//! ## what it shows
//! covers: additions, imports          the kinds of case it stands for
//! file: a.h                           the path merged (default: the language's own)
//! how: structural                     text | structural | partial | conflict
//! conflicts: method f(); class A      with partial: the declarations left with markers
//! note: is declared more than once    with conflict: a part of the reason
//! @@ base
//! ...
//! @@ ours
//! ...
//! @@ theirs
//! ...
//! @@ expected                         not with conflict: that is git's line merge, byte for byte
//! ...
//! ```
//!
//! In a text, a line that starts with `## ` is written `\\## ` (Markdown), for that starts a case.

#![allow(dead_code)] // each of the tests uses a part of it

use spruce_vcs_merge::{How, Lang, Mode, Outcome, hunks, line_merge, merge};
use std::path::PathBuf;

/// A language, its name, and the path its cases merge.
pub type Tested = (Lang, &'static str, &'static str);

/// The languages of langs1.
pub const LANGS1: [Tested; 7] = [
    (Lang::Java, "java", "src/A.java"),
    (Lang::Kotlin, "kotlin", "src/a.kt"),
    (Lang::Swift, "swift", "Sources/a.swift"),
    (Lang::C, "c", "src/a.c"),
    (Lang::Cpp, "cpp", "src/a.cpp"),
    (Lang::CSharp, "csharp", "src/A.cs"),
    (Lang::Php, "php", "src/A.php"),
];

/// The languages of langs2.
pub const LANGS2: [Tested; 9] = [
    (Lang::Scala, "scala", "src/A.scala"),
    (Lang::Dart, "dart", "lib/a.dart"),
    (Lang::Elixir, "elixir", "lib/a.ex"),
    (Lang::Zig, "zig", "src/a.zig"),
    (Lang::Bash, "bash", "bin/a.sh"),
    (Lang::Markdown, "markdown", "docs/a.md"),
    (Lang::Hcl, "hcl", "infra/main.tf"),
    (Lang::Haskell, "haskell", "src/A.hs"),
    (Lang::R, "r", "R/a.R"),
];

/// A comment in this language.
pub fn comment(lang: Lang, text: &str) -> String {
    match lang {
        Lang::Elixir | Lang::Bash | Lang::R => format!("# {text}\n"),
        Lang::Zig => format!("// {text}\n"),
        Lang::Haskell => format!("{{- {text} -}}\n"),
        Lang::Markdown => format!("<!-- {text} -->\n"),
        _ => format!("/* {text} */\n"),
    }
}

/// The names of the languages in the table that merge under the strict rules, in its order.
pub fn strict() -> Vec<&'static str> {
    Lang::known().into_iter().filter(|l| l.is_strict()).map(Lang::name).collect()
}

#[derive(Debug, Clone)]
pub struct Exact {
    pub name: String,
    pub covers: Vec<String>,
    pub path: String,
    pub how: How,
    pub conflicts: Vec<String>,
    pub note: String,
    pub base: String,
    pub ours: String,
    pub theirs: String,
    pub expected: Option<String>,
}

pub fn file(lang: &str) -> PathBuf {
    let dir = if LANGS2.iter().any(|l| l.1 == lang) { "tests/langs2" } else { "tests/langs1" };
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(dir).join(format!("{lang}.txt"))
}

/// A text as the case means it.
fn plain(text: &str) -> String {
    format!("\n{text}").replace("\n\\## ", "\n## ")[1..].to_string()
}

/// A text as the file holds it.
fn escaped(text: &str) -> String {
    format!("\n{text}").replace("\n## ", "\n\\## ")[1..].to_string()
}

pub fn load(lang: &str, path: &str) -> Vec<Exact> {
    let text = std::fs::read_to_string(file(lang)).unwrap();
    let mut out: Vec<Exact> = vec![];
    for block in text.split("\n## ").skip(1) {
        let (head, rest) = block.split_once("\n@@ base\n").expect("a base");
        let (base, rest) = rest.split_once("@@ ours\n").expect("ours");
        let (ours, rest) = rest.split_once("@@ theirs\n").expect("theirs");
        let (theirs, expected) = match rest.split_once("@@ expected\n") {
            Some((t, e)) => (t, Some(e.to_string())),
            None => (rest, None),
        };
        let mut lines = head.lines();
        let name = format!("{lang}: {}", lines.next().unwrap());
        let mut x = Exact {
            name: name.clone(),
            covers: vec![],
            path: path.to_string(),
            how: How::Structural,
            conflicts: vec![],
            note: String::new(),
            base: plain(base),
            ours: plain(ours),
            theirs: plain(theirs),
            expected: expected.as_deref().map(plain),
        };
        for l in lines.filter(|l| !l.is_empty()) {
            let (key, value) = l.split_once(": ").unwrap_or_else(|| panic!("{name}: {l}"));
            match key {
                "covers" => x.covers = value.split(", ").map(String::from).collect(),
                "file" => x.path = value.into(),
                "conflicts" => x.conflicts = value.split("; ").map(String::from).collect(),
                "note" => x.note = value.into(),
                "how" => {
                    x.how = match value {
                        "text" => How::Text,
                        "structural" => How::Structural,
                        "partial" => How::Partial,
                        "conflict" => How::Conflict,
                        _ => panic!("{name}: how: {value}"),
                    }
                }
                _ => panic!("{name}: {l}"),
            }
        }
        out.push(x);
    }
    out
}

// ---------- what is asked of every case ----------

pub fn compiled(lang: Lang) -> bool {
    lang.grammar().is_some()
}

/// A `.h` case is about choosing between the two grammars: both have to be there.
pub fn readable(x: &Exact) -> bool {
    !x.path.ends_with(".h") || (compiled(Lang::C) && compiled(Lang::Cpp))
}

pub fn run(x: &Exact) -> Outcome {
    merge(&x.path, x.base.as_bytes(), x.ours.as_bytes(), x.theirs.as_bytes(), Mode::Builtin)
}

pub fn check(lang: Lang, name: &str, path: &str) {
    if !compiled(lang) {
        return;
    }
    let mut wrong = vec![];
    let mut update = std::fs::read_to_string(file(name)).unwrap();
    for x in load(name, path).into_iter().filter(readable) {
        let (line, clean) = line_merge(x.base.as_bytes(), x.ours.as_bytes(), x.theirs.as_bytes()).unwrap();
        let r = run(&x);
        let text = String::from_utf8_lossy(&r.text).into_owned();
        if clean != (x.how == How::Text) {
            wrong.push(format!("{}: the line merge is {}", x.name, if clean { "clean" } else { "not clean" }));
            continue;
        }
        if r.how != x.how {
            wrong.push(format!("{}: {:?}, not {:?}: {:?}\n{text}", x.name, r.how, x.how, r.note));
            continue;
        }
        assert_eq!(r.clean(), matches!(x.how, How::Text | How::Structural), "{}", x.name);
        if matches!(x.how, How::Text | How::Conflict) && r.text != line {
            wrong.push(format!("{}: not the bytes of the line merge\n{text}", x.name));
        }
        if x.how == How::Conflict {
            assert!(x.expected.is_none(), "{}: a refused merge is git's, nothing to expect", x.name);
            if !r.note.as_ref().is_some_and(|n| n.contains(&x.note)) || x.note.is_empty() {
                wrong.push(format!("{}: refused for another reason: {:?}", x.name, r.note));
            }
            continue;
        }
        let labels: Vec<String> = hunks(&text).into_iter().map(|h| h.label).collect();
        if r.conflicts != x.conflicts || (x.how == How::Partial && !labels.iter().all(|l| x.conflicts.contains(l))) {
            wrong.push(format!("{}: conflicts in {:?} (markers: {labels:?})", x.name, r.conflicts));
        }
        let expected = x.expected.as_ref().unwrap_or_else(|| panic!("{}: nothing expected", x.name));
        let (got, want) = (&text, expected);
        if got != want {
            if std::env::var_os("SPRUCE_UPDATE_FIXTURES").is_some() {
                let head = format!("\n## {}\n", x.name.split_once(": ").unwrap().1);
                let at = update.find(&head).unwrap();
                let from = at + update[at..].find("@@ expected\n").unwrap() + "@@ expected\n".len();
                update.replace_range(from..from + escaped(want).len(), &escaped(got));
            } else {
                wrong.push(format!("{}: expected\n{want}\n--- got\n{got}", x.name));
            }
        }
    }
    if std::env::var_os("SPRUCE_UPDATE_FIXTURES").is_some() {
        std::fs::write(file(name), update).unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// All cases, of the languages of this build.
pub fn all_cases(langs: &[Tested]) -> Vec<(Lang, Exact)> {
    let of = |(lang, name, path): &Tested| {
        load(name, path).into_iter().filter(readable).map(|x| (*lang, x)).collect::<Vec<_>>()
    };
    langs.iter().filter(|(l, ..)| compiled(*l)).flat_map(of).collect()
}

/// What git leaves is what comes out: the same bytes, markers and status.
pub fn is_gits(x: &Exact, versions: [&str; 3], what: &str) -> Outcome {
    let [b, o, t] = versions.map(str::as_bytes);
    let (line, clean) = line_merge(b, o, t).unwrap();
    let r = merge(&x.path, b, o, t, Mode::Builtin);
    let want = if clean { How::Text } else { How::Conflict };
    assert_eq!(r.how, want, "{}, {what}: {:?}\n{}", x.name, r.note, String::from_utf8_lossy(&r.text));
    assert_eq!(r.text, line, "{}, {what}", x.name);
    assert_eq!(r.clean(), clean, "{}, {what}", x.name);
    assert!(r.conflicts.is_empty(), "{}, {what}", x.name);
    r
}

/// A table row with an empty cell, which the Markdown grammar gives an error for: one of the few texts it does.
const UNREADABLE_MARKDOWN: &str = "\n| a | b |\n|---|---|\n| x || y |\n";

/// Whether the grammar reads this without an error.
pub fn parses(lang: Lang, text: &str) -> bool {
    let mut p = tree_sitter::Parser::new();
    p.set_language(&lang.grammar().unwrap()).unwrap();
    !p.parse(text, None).unwrap().root_node().has_error()
}

/// A version with a syntax error, whichever of the three it is, leaves the file to git. How many merges were refused
/// for that.
pub fn a_version_that_does_not_parse_is_gits(langs: &[Tested]) -> usize {
    let mut refused = 0;
    for (lang, x) in all_cases(langs) {
        for (i, who) in ["base", "ours", "theirs"].iter().enumerate() {
            // at the end, and a bracket lost somewhere in the middle
            let mut end = [x.base.clone(), x.ours.clone(), x.theirs.clone()];
            end[i].push_str(if lang == Lang::Markdown { UNREADABLE_MARKDOWN } else { ") } ( ]\n" });
            let mut versions = vec![end];
            if let Some(at) = x.base.rfind('{').filter(|_| i == 0) {
                let mut lost = [x.base.clone(), x.ours.clone(), x.theirs.clone()];
                lost[0].replace_range(at..at + 1, " ");
                // (a brace in a string, or one the language can do without)
                if x.path.ends_with(".h") || !parses(lang, &lost[0]) {
                    versions.push(lost);
                }
            }
            for v in versions {
                let r = is_gits(&x, [&v[0], &v[1], &v[2]], who);
                if r.how == How::Conflict {
                    let note = r.note.unwrap();
                    let parse =
                        ["does not parse", "does not read as", "no grammar of"].iter().any(|n| note.contains(n));
                    assert!(parse, "{}, {who}: {note}", x.name);
                    refused += 1;
                }
            }
        }
    }
    refused
}

/// Text a merge cannot be sure of: conflict markers in a version, a NUL byte, two kinds of line ends, a byte order
/// mark in one version only.
pub fn text_a_merge_cannot_be_sure_of_is_gits(langs: &[Tested]) {
    for (_, x) in all_cases(langs).into_iter().filter(|(_, x)| x.how == How::Structural) {
        let crlf = |s: &str| s.replace('\n', "\r\n");
        // git takes a file with a NUL byte near its start for binary and merges nothing: here it is far behind
        let marked = format!("{}/*\n=======\n*/\n", x.theirs);
        for (what, versions) in [
            ("markers", [x.base.clone(), x.ours.clone(), marked]),
            ("NUL", [x.base.clone(), format!("{}/* {}\0 */\n", x.ours, " ".repeat(9000)), x.theirs.clone()]),
            ("line ends", [x.base.clone(), crlf(&x.ours), x.theirs.clone()]),
            ("a lone return", [x.base.clone(), format!("{}/* \r */\n", x.ours), x.theirs.clone()]),
            ("one mark", [x.base.clone(), x.ours.clone(), format!("\u{feff}{}", x.theirs)]),
        ] {
            is_gits(&x, [&versions[0], &versions[1], &versions[2]], what);
        }
    }
}

/// The same line ends or byte order mark in all three versions stay, and change nothing else.
pub fn crlf_and_a_byte_order_mark_stay(langs: &[Tested]) {
    for (_, x) in all_cases(langs).into_iter().filter(|(_, x)| matches!(x.how, How::Structural | How::Partial)) {
        let expected = x.expected.clone().unwrap();
        for form in [(|s: &str| s.replace('\n', "\r\n")) as fn(&str) -> String, |s: &str| format!("\u{feff}{s}")] {
            let [b, o, t] = [&x.base, &x.ours, &x.theirs].map(|s| form(s));
            let r = merge(&x.path, b.as_bytes(), o.as_bytes(), t.as_bytes(), Mode::Builtin);
            assert_eq!(r.how, x.how, "{}: {:?}", x.name, r.note);
            assert_eq!(String::from_utf8(r.text).unwrap(), form(&expected), "{}", x.name);
            assert_eq!(r.conflicts, x.conflicts, "{}", x.name);
        }
    }
}

/// What git merges cleanly stays git's, also in files no grammar reads; `merge.structural = off` keeps git's result.
pub fn clean_text_and_mode_off_are_gits(langs: &[Tested]) {
    for (_, x) in all_cases(langs) {
        if x.how == How::Text {
            let broken = |s: &str| format!(") }} ( ]\n{s}");
            let r = is_gits(&x, [&broken(&x.base), &broken(&x.ours), &broken(&x.theirs)], "broken");
            assert_eq!(r.how, How::Text, "{}", x.name);
        }
        let (b, o, t) = (x.base.as_bytes(), x.ours.as_bytes(), x.theirs.as_bytes());
        let (line, clean) = line_merge(b, o, t).unwrap();
        let r = merge(&x.path, b, o, t, Mode::Off);
        assert_eq!((r.clean(), r.text), (clean, line), "{}", x.name);
    }
}

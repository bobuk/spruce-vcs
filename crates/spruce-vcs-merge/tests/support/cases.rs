//! The exact cases of `tests/langs1/<language>.txt`: used by `langs1.rs` and `langs1_properties.rs`.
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

#![allow(dead_code)] // each of the tests uses a part of it

use spruce_vcs_merge::{How, Lang};
use std::path::PathBuf;

/// The languages these tests are about, with the path their cases merge.
pub const LANGS: [(Lang, &str, &str); 7] = [
    (Lang::Java, "java", "src/A.java"),
    (Lang::Kotlin, "kotlin", "src/a.kt"),
    (Lang::Swift, "swift", "Sources/a.swift"),
    (Lang::C, "c", "src/a.c"),
    (Lang::Cpp, "cpp", "src/a.cpp"),
    (Lang::CSharp, "csharp", "src/A.cs"),
    (Lang::Php, "php", "src/A.php"),
];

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
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/langs1").join(format!("{lang}.txt"))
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
            base: base.into(),
            ours: ours.into(),
            theirs: theirs.into(),
            expected,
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

//! Exact merges of the seven languages of langs1: the whole text and the [`How`] of every case in
//! `tests/langs1/<language>.txt`, and git's own result, byte for byte, wherever a structural merge is refused.
//! `SPRUCE_UPDATE_FIXTURES=1` writes the expected texts: read what changed.

#[path = "support/cases.rs"]
mod cases;

use cases::{Exact, LANGS, file, load};
use spruce_vcs_merge::{How, Lang, Mode, hunks, line_merge, merge};

fn compiled(lang: Lang) -> bool {
    lang.grammar().is_some()
}

/// A `.h` case is about choosing between the two grammars: both have to be there.
fn readable(x: &Exact) -> bool {
    !x.path.ends_with(".h") || (compiled(Lang::C) && compiled(Lang::Cpp))
}

fn run(x: &Exact) -> spruce_vcs_merge::Outcome {
    merge(&x.path, x.base.as_bytes(), x.ours.as_bytes(), x.theirs.as_bytes(), Mode::Builtin)
}

fn check(lang: Lang, name: &str, path: &str) {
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
                let head = format!("## {}\n", x.name.split_once(": ").unwrap().1);
                let at = update.find(&head).unwrap();
                let from = at + update[at..].find("@@ expected\n").unwrap() + "@@ expected\n".len();
                update.replace_range(from..from + want.len(), got);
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

macro_rules! exact {
    ($($test:ident $i:literal),*) => {$(
        #[test]
        fn $test() {
            let (lang, name, path) = LANGS[$i];
            check(lang, name, path);
        }
    )*};
}
exact!(java 0, kotlin 1, swift 2, c 3, cpp 4, csharp 5, php 6);

/// Every kind of case the languages are asked for has one that stands for it.
#[test]
fn every_language_has_every_kind_of_case() {
    let all = "constructs additions imports identical compatible incompatible delete-edit trivia order nested \
               attributes ambiguous unsafe text";
    for (_, name, path) in LANGS {
        let cases = load(name, path);
        let has = |k: &str| cases.iter().any(|c| c.covers.iter().any(|x| x == k));
        let mut want: Vec<&str> = all.split_whitespace().collect();
        if !matches!(name, "c" | "php") {
            want.push("overloads");
        }
        if matches!(name, "c" | "cpp") {
            want.extend(["conditions", "macro", "header"]);
        }
        let missing: Vec<&&str> = want.iter().filter(|k| !has(k)).collect();
        assert!(missing.is_empty(), "{name} has no case for {missing:?}");
        let structural = cases.iter().filter(|c| c.how == How::Structural).count();
        assert!(structural >= 8, "{name}: {structural} structural cases");
        // the names are what an update writes by
        let names: std::collections::HashSet<&str> = cases.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.len(), cases.len(), "{name}: two cases of one name");
    }
}

/// All cases, of the languages of this build.
fn all_cases() -> Vec<(Lang, Exact)> {
    let of =
        |(lang, name, path): (Lang, &str, &str)| load(name, path).into_iter().filter(readable).map(move |x| (lang, x));
    LANGS.into_iter().filter(|(l, ..)| compiled(*l)).flat_map(of).collect()
}

/// What git leaves is what comes out: the same bytes, markers and status.
fn is_gits(x: &Exact, versions: [&str; 3], what: &str) -> spruce_vcs_merge::Outcome {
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

/// A version with a syntax error, whichever of the three it is, leaves the file to git.
#[test]
fn a_version_that_does_not_parse_is_gits() {
    let mut refused = 0;
    for (_, x) in all_cases() {
        for (i, who) in ["base", "ours", "theirs"].iter().enumerate() {
            // at the end, and a bracket lost somewhere in the middle
            let mut end = [x.base.clone(), x.ours.clone(), x.theirs.clone()];
            end[i].push_str(") } ( ]\n");
            let mut versions = vec![end];
            if let Some(at) = x.base.rfind('{').filter(|_| i == 0) {
                let mut lost = [x.base.clone(), x.ours.clone(), x.theirs.clone()];
                lost[0].replace_range(at..at + 1, " ");
                versions.push(lost);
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
    assert!(refused > 300 || Lang::all().len() < 17, "{refused} refusals");
}

/// Text a merge cannot be sure of: conflict markers in a version, a NUL byte, two kinds of line ends, a byte order
/// mark in one version only.
#[test]
fn text_a_merge_cannot_be_sure_of_is_gits() {
    for (_, x) in all_cases().into_iter().filter(|(_, x)| x.how == How::Structural) {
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
#[test]
fn crlf_and_a_byte_order_mark_stay() {
    for (_, x) in all_cases().into_iter().filter(|(_, x)| matches!(x.how, How::Structural | How::Partial)) {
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
#[test]
fn clean_text_and_mode_off_are_gits() {
    for (_, x) in all_cases() {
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

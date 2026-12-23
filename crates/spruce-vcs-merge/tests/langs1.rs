//! Exact merges of the seven languages of langs1: the whole text and the [`How`] of every case in
//! `tests/langs1/<language>.txt`, and git's own result, byte for byte, wherever a structural merge is refused.
//! `SPRUCE_UPDATE_FIXTURES=1` writes the expected texts: read what changed.

#[path = "support/cases.rs"]
mod cases;

use cases::{LANGS1, check, load};
use spruce_vcs_merge::{How, Lang};

macro_rules! exact {
    ($($test:ident $i:literal),*) => {$(
        #[test]
        fn $test() {
            let (lang, name, path) = LANGS1[$i];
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
    for (_, name, path) in LANGS1 {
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

#[test]
fn a_version_that_does_not_parse_is_gits() {
    let refused = cases::a_version_that_does_not_parse_is_gits(&LANGS1);
    assert!(refused > 300 || Lang::all().len() < Lang::known().len(), "{refused} refusals");
}

#[test]
fn text_a_merge_cannot_be_sure_of_is_gits() {
    cases::text_a_merge_cannot_be_sure_of_is_gits(&LANGS1);
}

#[test]
fn crlf_and_a_byte_order_mark_stay() {
    cases::crlf_and_a_byte_order_mark_stay(&LANGS1);
}

#[test]
fn clean_text_and_mode_off_are_gits() {
    cases::clean_text_and_mode_off_are_gits(&LANGS1);
}

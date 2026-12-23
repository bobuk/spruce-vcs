//! Merges of real projects, recorded in `tests/fixtures/langs1/manifest.json` with where they are from, merged
//! again with no network. For each language at least three merges whose file conflicts in git's line merge, and
//! for every clean result what a reader of it found. `examples/replay.rs --recorded` prints the same table.

#[path = "support/replay_report.rs"]
mod replay_report;

use replay_report::{Case, Totals, score, table};
use serde_json::Value;
use spruce_vcs_merge::{How, Lang, line_merge};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const LANGS: [&str; 7] = ["java", "kotlin", "swift", "c", "cpp", "csharp", "php"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/langs1")
}

fn manifest() -> Vec<Value> {
    let v: Value = serde_json::from_slice(&std::fs::read(root().join("manifest.json")).unwrap()).unwrap();
    v["cases"].as_array().unwrap().clone()
}

fn s<'a>(c: &'a Value, k: &str) -> &'a str {
    c[k].as_str().unwrap_or_else(|| panic!("{}: no {k}", c["dir"]))
}

fn version(c: &Value, name: &str) -> Option<Vec<u8>> {
    let ext = s(c, "path").rsplit('.').next().unwrap();
    std::fs::read(root().join(s(c, "dir")).join(format!("{name}.{ext}"))).ok()
}

/// The cases of the languages of this build.
fn here() -> Vec<Value> {
    let known: Vec<&str> = Lang::all().into_iter().map(Lang::name).collect();
    manifest().into_iter().filter(|c| known.contains(&s(c, "language"))).collect()
}

#[test]
fn every_case_says_where_it_is_from() {
    let cases = manifest();
    assert!(cases.len() >= 21, "{} cases", cases.len());
    let mut dirs = BTreeSet::new();
    let mut merges: BTreeMap<&str, BTreeSet<(&str, &str)>> = BTreeMap::new();
    for c in &cases {
        let dir = s(c, "dir");
        assert!(dirs.insert(dir), "{dir} twice");
        assert!(LANGS.contains(&s(c, "language")) && dir.starts_with(s(c, "language")), "{dir}");
        let of = Lang::known().into_iter().find(|l| l.name() == s(c, "language")).unwrap();
        let ext = format!("*.{}", s(c, "path").rsplit('.').next().unwrap());
        assert!(of.patterns().contains(&ext.as_str()), "{dir}: {ext}");
        assert!(s(c, "repository").starts_with("https://github.com/"), "{dir}");
        let revisions: Vec<&str> = ["base", "ours", "theirs", "merge"].iter().map(|k| s(c, k)).collect();
        for r in &revisions {
            assert!(r.len() == 40 && r.bytes().all(|b| b.is_ascii_hexdigit()), "{dir}: {r}");
        }
        assert_eq!(revisions.iter().collect::<BTreeSet<_>>().len(), 4, "{dir}: four revisions");
        // the commands fetch every revision of that file and show git's conflict
        let commands: Vec<&str> = c["reproduce"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        assert!(commands[0].contains(s(c, "repository")), "{dir}");
        for r in &revisions {
            let show = format!("show {r}:{}", s(c, "path"));
            assert!(commands.iter().any(|x| x.contains(&show)), "{dir}: no command for {r}");
        }
        assert!(commands.iter().any(|x| x.starts_with("git merge-file")), "{dir}");
        assert!(!s(c, "license").is_empty(), "{dir}");
        let license = std::fs::read_to_string(root().join(s(c, "license_file"))).unwrap();
        assert!(license.len() > 400, "{dir}: {}", s(c, "license_file"));
        merges.entry(s(c, "language")).or_default().insert((s(c, "repository"), s(c, "merge")));
    }
    for l in LANGS {
        let n = merges.get(l).map_or(0, BTreeSet::len);
        assert!(n >= 3, "{l}: {n} different merges");
    }
    // and no file that belongs to no case
    for l in LANGS {
        for d in std::fs::read_dir(root().join(l)).unwrap() {
            let name = format!("{l}/{}", d.unwrap().file_name().to_string_lossy());
            assert!(dirs.contains(name.as_str()), "{name} is not in the manifest");
        }
    }
}

#[test]
fn every_case_conflicts_for_git_and_merges_as_it_was_reviewed() {
    for c in here() {
        let dir = s(&c, "dir");
        let [b, o, t, m] = ["base", "ours", "theirs", "committed"].map(|n| version(&c, n).unwrap());
        let (line, clean) = line_merge(&b, &o, &t).unwrap();
        assert!(!clean, "{dir}: git merges it");
        let r = score(&Case { path: s(&c, "path"), base: &b, ours: &o, theirs: &t, committed: Some(&m) }).unwrap();
        assert_eq!(r.how.as_str(), s(&c, "how"), "{dir}: {:?}", r.note);
        let text = String::from_utf8_lossy(&r.text);
        match r.how {
            How::Structural | How::Partial => {
                let expected = version(&c, "expected").unwrap_or_else(|| m.clone());
                assert_eq!(text, String::from_utf8_lossy(&expected), "{dir}");
                assert!(r.conflicts <= r.line_conflicts, "{dir}");
            }
            _ => assert_eq!(text, String::from_utf8_lossy(&line), "{dir}"),
        }
        assert_eq!(version(&c, "expected").is_some(), r.differs() || r.how == How::Partial, "{dir}: expected");
    }
}

/// A clean result counts only with what a reader found in it, and none may be wrong.
#[test]
fn every_clean_result_has_a_verdict_and_none_is_wrong() {
    let mut correct: BTreeMap<&str, usize> = BTreeMap::new();
    let cases = manifest();
    let mut reasons = BTreeSet::new();
    for c in &cases {
        let (dir, v) = (s(c, "dir"), &c["verdict"]);
        if s(c, "how") != "structural" {
            assert!(v.is_null(), "{dir}: a verdict on a merge that is not clean");
            continue;
        }
        assert_eq!(v["result"], "correct", "{dir}");
        let same = version(c, "expected").is_none();
        assert_eq!(v["same_as_committed"], same, "{dir}");
        let why = v["why"].as_str().unwrap();
        assert!(why.len() > 60 && reasons.insert(why), "{dir}: a reason of its own");
        // a difference to the commit is named
        assert!(same || why.contains("commit") || why.contains("person who merged"), "{dir}: {why}");
        *correct.entry(s(c, "language")).or_default() += 1;
    }
    for l in LANGS {
        assert!(correct.get(l).is_some_and(|n| *n >= 1), "{l}: no correct result");
    }
}

/// The table in the report is what the recorded cases give.
#[test]
fn the_report_has_the_counts_of_these_cases() {
    if Lang::all().len() < Lang::known().len() {
        return; // the report is about the whole build
    }
    let mut totals: BTreeMap<&'static str, Totals> = BTreeMap::new();
    for c in manifest() {
        let [b, o, t, m] = ["base", "ours", "theirs", "committed"].map(|n| version(&c, n).unwrap());
        let r = score(&Case { path: s(&c, "path"), base: &b, ours: &o, theirs: &t, committed: Some(&m) }).unwrap();
        totals.entry(r.lang).or_default().add(&r);
    }
    for t in totals.values() {
        assert_eq!(t.clean, t.same + t.differs);
        assert!(t.cases >= t.clean + t.partial && t.line_conflicts >= t.conflicts);
    }
    let report = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/langs1-report.md");
    let report = std::fs::read_to_string(report).unwrap();
    let table = table(&totals);
    assert!(report.contains(&table), "docs/langs1-report.md does not hold this table:\n{table}");
}

//! What every set of recorded merges has to show (`tests/fixtures/<set>/manifest.json`): where each merge is from,
//! that git conflicts in it, that it merges today as it was reviewed, a verdict on every clean result, and the counts
//! in `docs/<set>-report.md`. The tests `langs1_replay.rs` and `langs2_replay.rs` ask it of their set.

use super::replay_report::{Case, Scored, Totals, score, table};
use serde_json::Value;
use spruce_vcs_merge::{How, Lang, line_merge};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The recorded merges of some languages.
pub struct Set {
    /// The folder in `tests/fixtures`, and the beginning of the report's name.
    pub name: &'static str,
    pub langs: Vec<&'static str>,
}

fn s<'a>(c: &'a Value, k: &str) -> &'a str {
    c[k].as_str().unwrap_or_else(|| panic!("{}: no {k}", c["dir"]))
}

impl Set {
    fn root(&self) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(self.name)
    }

    fn cases(&self) -> Vec<Value> {
        let v: Value = serde_json::from_slice(&std::fs::read(self.root().join("manifest.json")).unwrap()).unwrap();
        v["cases"].as_array().unwrap().clone()
    }

    fn version(&self, c: &Value, name: &str) -> Option<Vec<u8>> {
        let ext = s(c, "path").rsplit('.').next().unwrap();
        std::fs::read(self.root().join(s(c, "dir")).join(format!("{name}.{ext}"))).ok()
    }

    /// Base, ours, theirs and what was committed.
    fn versions(&self, c: &Value) -> [Vec<u8>; 4] {
        ["base", "ours", "theirs", "committed"]
            .map(|n| self.version(c, n).unwrap_or_else(|| panic!("{}: no {n}", c["dir"])))
    }

    fn score(&self, c: &Value) -> Scored {
        let [b, o, t, m] = self.versions(c);
        score(&Case { path: s(c, "path"), base: &b, ours: &o, theirs: &t, committed: Some(&m) }).unwrap()
    }

    pub fn every_case_says_where_it_is_from(&self) {
        let cases = self.cases();
        let mut dirs = BTreeSet::new();
        let mut merges: BTreeMap<&str, BTreeSet<(&str, &str)>> = BTreeMap::new();
        for c in &cases {
            let dir = s(c, "dir");
            assert!(dirs.insert(dir), "{dir} twice");
            assert!(self.langs.contains(&s(c, "language")), "{dir}");
            assert!(dir.starts_with(&format!("{}/", s(c, "language"))), "{dir}");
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
            let license = std::fs::read_to_string(self.root().join(s(c, "license_file"))).unwrap();
            assert!(license.len() > 400, "{dir}: {}", s(c, "license_file"));
            merges.entry(s(c, "language")).or_default().insert((s(c, "repository"), s(c, "merge")));
        }
        for l in &self.langs {
            let n = merges.get(l).map_or(0, BTreeSet::len);
            assert!(n >= 3, "{l}: {n} different merges");
        }
        // and no file that belongs to no case
        for l in &self.langs {
            for d in std::fs::read_dir(self.root().join(l)).unwrap() {
                let name = format!("{l}/{}", d.unwrap().file_name().to_string_lossy());
                assert!(dirs.contains(name.as_str()), "{name} is not in the manifest");
            }
        }
        let used: BTreeSet<&str> = cases.iter().map(|c| s(c, "license_file")).collect();
        for f in std::fs::read_dir(self.root().join("licenses")).unwrap() {
            let name = format!("licenses/{}", f.unwrap().file_name().to_string_lossy());
            assert!(used.contains(name.as_str()), "{name} is the license of no case");
        }
    }

    /// The cases of the languages of this build, merged both ways.
    pub fn every_case_conflicts_for_git_and_merges_as_it_was_reviewed(&self) {
        let known: Vec<&str> = Lang::all().into_iter().map(Lang::name).collect();
        for c in self.cases().iter().filter(|c| known.contains(&s(c, "language"))) {
            let dir = s(c, "dir");
            let [b, o, t, m] = self.versions(c);
            let (line, clean) = line_merge(&b, &o, &t).unwrap();
            assert!(!clean, "{dir}: git merges it");
            let r = self.score(c);
            assert_eq!(r.how.as_str(), s(c, "how"), "{dir}: {:?}", r.note);
            if known.len() == Lang::known().len() {
                assert_eq!(r.lang, s(c, "language"), "{dir}: the language it counts for");
            }
            let text = String::from_utf8_lossy(&r.text);
            let expected = self.version(c, "expected");
            assert_eq!(expected.is_some(), r.differs() || r.how == How::Partial, "{dir}: expected");
            match r.how {
                How::Structural | How::Partial => {
                    assert_eq!(text, String::from_utf8_lossy(expected.as_ref().unwrap_or(&m)), "{dir}");
                    assert!(r.conflicts <= r.line_conflicts, "{dir}");
                }
                _ => assert_eq!(text, String::from_utf8_lossy(&line), "{dir}"),
            }
        }
    }

    /// A clean result counts only with what a reader found in it, and none may be wrong.
    pub fn every_clean_result_has_a_verdict_and_none_is_wrong(&self) {
        let mut correct: BTreeMap<&str, usize> = BTreeMap::new();
        let cases = self.cases();
        let mut reasons = BTreeSet::new();
        for c in &cases {
            let (dir, v) = (s(c, "dir"), &c["verdict"]);
            if s(c, "how") != "structural" {
                assert!(v.is_null(), "{dir}: a verdict on a merge that is not clean");
                continue;
            }
            assert_eq!(v["result"], "correct", "{dir}");
            let same = self.version(c, "expected").is_none();
            assert_eq!(v["same_as_committed"], same, "{dir}");
            let why = v["why"].as_str().unwrap();
            assert!(why.len() > 60 && reasons.insert(why), "{dir}: a reason of its own");
            // a difference to the commit is named
            assert!(same || why.contains("commit") || why.contains("person who merged"), "{dir}: {why}");
            *correct.entry(s(c, "language")).or_default() += 1;
        }
        for l in &self.langs {
            assert!(correct.get(l).is_some_and(|n| *n >= 1), "{l}: no correct result");
        }
    }

    /// The table in the report is what the recorded cases give.
    pub fn the_report_has_the_counts_of_these_cases(&self) {
        if Lang::all().len() < Lang::known().len() {
            return; // the report is about the whole build
        }
        let mut totals: BTreeMap<&'static str, Totals> = BTreeMap::new();
        for c in self.cases() {
            let r = self.score(&c);
            totals.entry(r.lang).or_default().add(&r);
        }
        for t in totals.values() {
            assert_eq!(t.clean, t.same + t.differs);
            assert!(t.cases >= t.clean + t.partial && t.line_conflicts >= t.conflicts);
        }
        let name = format!("docs/{}-report.md", self.name);
        let report = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(&name)).unwrap();
        let table = table(&totals);
        assert!(report.contains(&table), "{name} does not hold this table:\n{table}");
    }
}

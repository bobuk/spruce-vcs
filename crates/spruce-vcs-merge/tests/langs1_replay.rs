//! Merges of real projects, recorded in `tests/fixtures/langs1/manifest.json` with where they are from, merged
//! again with no network. For each language at least three merges whose file conflicts in git's line merge, and
//! for every clean result what a reader of it found. `examples/replay.rs --recorded` prints the same table.

#[path = "support/recorded.rs"]
mod recorded;
#[path = "support/replay_report.rs"]
mod replay_report;

use recorded::Set;
use replay_report::{Case, language, score, selected};
use spruce_vcs_merge::Lang;

fn set() -> Set {
    Set { name: "langs1", langs: vec!["java", "kotlin", "swift", "c", "cpp", "csharp", "php"] }
}

#[test]
fn every_case_says_where_it_is_from() {
    set().every_case_says_where_it_is_from();
}

#[test]
fn every_case_conflicts_for_git_and_merges_as_it_was_reviewed() {
    set().every_case_conflicts_for_git_and_merges_as_it_was_reviewed();
}

#[test]
fn every_clean_result_has_a_verdict_and_none_is_wrong() {
    set().every_clean_result_has_a_verdict_and_none_is_wrong();
}

#[test]
fn the_report_has_the_counts_of_these_cases() {
    set().the_report_has_the_counts_of_these_cases();
}

/// A `.h` file counts for the language it is merged as, in the totals and for `--lang`, and not for C because of its
/// name.
#[test]
fn a_header_counts_for_the_language_it_is_read_as() {
    if [Lang::C, Lang::Cpp].iter().any(|l| l.grammar().is_none()) {
        return;
    }
    let of = |path: &str, texts: [&str; 3]| language(path, texts.map(str::as_bytes)).map(Lang::name);
    let class = "namespace a {\nclass B : public C {\n    B() = default;\n    ~B();\n};\n}\n";
    let only_c = "static inline int f(int x) { int new = x; return new; }\n";
    let both = "#ifndef A_H\n#define A_H\nint f(int x);\n#endif\n";
    assert_eq!(of("a.h", [class; 3]), Some("cpp"));
    assert_eq!(of("a.h", [only_c; 3]), Some("c"));
    assert_eq!(of("a.h", [both; 3]), Some("c"), "the first of the two, as the merge takes it");
    assert_eq!(of("a.h", [both, both, class]), Some("cpp"), "one version tells");
    // not merged at all, for one version has a syntax error in both languages: the grammar that understands more of it
    let broken = format!("{class}int f( {{ ;\n");
    assert_eq!(of("a.h", [class, class, &broken]), Some("cpp"));
    assert_eq!(of("a.h", [only_c, only_c, "int f( { ;\n"]), Some("c"));
    assert_eq!(of("a.c", [class; 3]), Some("c"), "the name says it");
    assert_eq!(of("a.hpp", [both; 3]), Some("cpp"));
    assert_eq!(of("a.xyz", [both; 3]), None);

    let picks = |lang: &str, text: &str| selected(&[lang.to_string()], "a.h", [text.as_bytes(); 3]).is_some();
    assert!(picks("cpp", class) && !picks("c", class));
    assert!(picks("c", only_c) && !picks("cpp", only_c));
    assert!(selected(&[], "a.h", [class.as_bytes(); 3]).is_some());

    let (ours, theirs) = (class.replace("~B();", "~B();\n    int o();"), class.replace("~B();", "~B();\n    int t();"));
    let case = Case {
        path: "include/a.h",
        base: class.as_bytes(),
        ours: ours.as_bytes(),
        theirs: theirs.as_bytes(),
        committed: None,
    };
    let s = score(&case).unwrap();
    assert!(s.clean(), "{:?}", s.note);
    assert_eq!(s.lang, "cpp");
}

/// Every clean result of the searched histories that differs from the commit has a verdict of its own, none is wrong,
/// and the report says the same as `survey.json`.
#[test]
fn the_report_has_a_verdict_on_every_difference_of_the_histories() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
    let survey: serde_json::Value = serde_json::from_str(&read("tests/fixtures/langs1/survey.json")).unwrap();
    let report = read("../../docs/langs1-report.md");
    let list = |k: &str| survey[k].as_array().unwrap().clone();
    let id =
        |v: &serde_json::Value| v.as_str().is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));

    let mut repositories = std::collections::BTreeSet::new();
    for r in list("repositories") {
        let url = r["repository"].as_str().unwrap().to_string();
        let name = url.strip_prefix("https://github.com/").unwrap();
        assert!(id(&r["head"]) && report.contains(name), "{url}");
        assert!(repositories.insert(url.clone()), "{url} twice");
    }

    let differences = list("differences");
    let mut seen = std::collections::BTreeSet::new();
    let mut rows = vec![];
    for d in &differences {
        let s = |k: &str| d[k].as_str().unwrap();
        let what = format!("{} {}", s("merge"), s("path"));
        assert!(repositories.contains(s("repository")) && id(&d["merge"]), "{what}");
        assert!(seen.insert(what.clone()), "{what} twice");
        assert_eq!(s("verdict"), "correct", "{what}");
        assert!(d["adapted_by_hand"].is_boolean() && s("why").len() > 40, "{what}");
        let (repository, merge) = (s("repository"), s("merge"));
        let name = repository.strip_prefix("https://github.com/").unwrap();
        rows.push(format!(
            "| {} | [{name} {}]({repository}/commit/{merge}) | `{}` | {} |\n",
            s("language"),
            &merge[..10],
            s("path"),
            s("why")
        ));
    }
    let table = format!("| Language | Merge | File | Verdict |\n|---|---|---|---|\n{}\n", rows.concat());
    assert!(report.contains(&table), "the report does not hold this table:\n{table}");

    const COUNTS: [&str; 7] = ["files", "headers", "clean", "same", "partial", "kept", "unparsed"];
    let mut sums = [0; 7];
    let mut lines = String::new();
    let mut row = |name: &str, n: [u64; 7]| {
        let [files, headers, clean, same, partial, kept, unparsed] = n;
        let cells = [files, headers, clean, same, clean - same, partial, kept, unparsed].map(|x| x.to_string());
        lines.push_str(&format!("| {name} | {} |\n", cells.join(" | ")));
    };
    let totals = list("totals");
    let mut languages: Vec<&str> = totals.iter().map(|t| t["language"].as_str().unwrap()).collect();
    for t in &totals {
        let name = t["language"].as_str().unwrap();
        let n = COUNTS.map(|k| t[k].as_u64().unwrap());
        let [files, _, clean, same, partial, kept, _] = n;
        assert_eq!(files, clean + partial + kept, "{name}");
        let judged = differences.iter().filter(|d| d["language"] == name).count() as u64;
        assert_eq!(judged, clean - same, "{name}: a verdict on every difference");
        row(name, n);
        sums = std::array::from_fn(|i| sums[i] + n[i]);
    }
    row("all", sums);
    assert!(report.contains(&format!("--:|\n{lines}\n")), "the report does not hold this table:\n{lines}");
    languages.sort();
    let mut all = set().langs;
    all.sort();
    assert_eq!(languages, all);
}

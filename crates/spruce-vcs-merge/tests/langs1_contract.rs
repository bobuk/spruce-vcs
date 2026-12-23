//! What has to agree with the table of languages (`src/lang.rs`): the file patterns, the cargo features of this
//! crate and of `spruce-vcs`, what this very build recognizes, docs/configuration.md, and the evidence in
//! `docs/langs1-report.md`.

#[path = "support/report.rs"]
mod report;
#[path = "support/samples.rs"]
mod samples;

use report::{repo, table};
use samples::{FEATURES, SAMPLES, known};
use spruce_vcs_merge::{How, Lang, Mode, PATTERNS, line_merge, merge};
use std::collections::BTreeSet;

/// What this build recognizes is what its features say, with real merges; `scripts/langs1_features.sh` runs this
/// test in builds with other features.
#[test]
fn this_build_recognizes_the_languages_of_its_features() {
    let features = features_of_this_build!();
    let all: Vec<&str> = FEATURES.into_iter().filter(|f| Lang::all().iter().any(|l| l.feature() == *f)).collect();
    assert_eq!(all, features, "Lang::all");
    for l in Lang::known() {
        assert_eq!(l.grammar().is_some(), features.contains(&l.feature()), "the grammar of {}", l.name());
    }
    for s in SAMPLES {
        let (base, one, two) = (s.base(), s.side("one"), s.side("two"));
        let (line, clean) = line_merge(base.as_bytes(), one.as_bytes(), two.as_bytes()).unwrap();
        assert!(!clean, "{}: the line merge conflicts", s.path);
        let r = merge(s.path, base.as_bytes(), one.as_bytes(), two.as_bytes(), Mode::Builtin);
        let text = String::from_utf8_lossy(&r.text);
        if known(s, &features) {
            assert_eq!((r.how, &*text), (How::Structural, &*s.merged()), "{}: {:?}", s.path, r.note);
        } else {
            assert_eq!((r.how, &r.text), (How::Conflict, &line), "{}: {text}", s.path);
        }
        // a path is a language's exactly when the feature of one with that pattern is there
        let ext = format!("*.{}", s.path.rsplit_once('.').unwrap().1);
        let of = Lang::known().into_iter().filter(|l| l.patterns().contains(&&*ext));
        let want: Vec<Lang> = of.filter(|l| features.contains(&l.feature())).collect();
        assert_eq!(Lang::candidates(s.path), want, "{}", s.path);
        assert_eq!(Lang::of(s.path), want.first().copied(), "{}", s.path);
    }
}

#[test]
fn every_language_is_registered_once() {
    let known = Lang::known();
    let mut names: Vec<&str> = known.iter().map(|l| l.name()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), known.len(), "a name of its own each");
    // TypeScript and TSX share a feature, the others have one each
    let mut features: Vec<&str> = known.iter().map(|l| l.feature()).collect();
    features.sort();
    features.dedup();
    let mut want = FEATURES.to_vec();
    want.sort();
    assert_eq!(features, want);

    // PATTERNS: every pattern of the table once, and only `*.h` belongs to two languages
    let of = |p: &str| known.iter().filter(|l| l.patterns().contains(&p)).map(|l| l.name()).collect::<Vec<_>>();
    for (i, p) in PATTERNS.iter().enumerate() {
        assert!(!PATTERNS[..i].contains(p), "{p} twice");
        assert_eq!(of(p).len(), if *p == "*.h" { 2 } else { 1 }, "{p}: {:?}", of(p));
    }
    assert_eq!(of("*.h"), ["c", "cpp"]);
    let listed: usize = known.iter().map(|l| l.patterns().len()).sum();
    assert_eq!(listed, PATTERNS.len() + 1);
    assert!(PATTERNS.iter().all(|p| p.starts_with("*.") && !p[2..].contains(['*', '/', ' '])), "{PATTERNS:?}");
    // each pattern of a new language has a sample
    for l in known.iter().filter(|l| l.is_strict()) {
        for p in l.patterns() {
            assert!(SAMPLES.iter().any(|s| s.path.ends_with(&p[1..])), "no sample of {p}");
        }
    }
}

#[test]
fn each_grammar_is_a_feature_of_both_crates_and_a_default() {
    let merge = repo("crates/spruce-vcs-merge/Cargo.toml");
    let cli = repo("crates/spruce-vcs/Cargo.toml");
    let (of_merge, of_cli) = (report::features_in(&merge), report::features_in(&cli));
    let mut names: Vec<&str> = FEATURES.to_vec();
    names.push("default");
    names.sort();
    for (what, features) in [("spruce-vcs-merge", &of_merge), ("spruce-vcs", &of_cli)] {
        assert_eq!(features.keys().map(String::as_str).collect::<Vec<_>>(), names, "{what}");
        assert_eq!(features["default"], FEATURES, "{what}");
    }
    let mut crates = BTreeSet::new();
    for f in FEATURES {
        assert_eq!(of_cli[f], [format!("spruce-vcs-merge/{f}")], "{f}");
        let [dep] = &of_merge[f][..] else { panic!("{f}: {:?}", of_merge[f]) };
        let dep = dep.strip_prefix("dep:").unwrap_or_else(|| panic!("{f}: {dep}"));
        assert!(crates.insert(dep.to_string()), "{dep} for two features");
        let line = merge.lines().find(|l| l.starts_with(&format!("{dep} = "))).unwrap_or_else(|| panic!("no {dep}"));
        assert!(line.contains("optional = true"), "{line}");
    }
    // a build without a grammar is possible only when no crate asks for the defaults behind the user's back
    let workspace = repo("Cargo.toml");
    let line = workspace.lines().find(|l| l.starts_with("spruce-vcs-merge = ")).unwrap();
    assert!(line.contains("default-features = false"), "{line}");
    for user in ["spruce-vcs", "spruce-vcs-core"] {
        let manifest = repo(&format!("crates/{user}/Cargo.toml"));
        let lines: Vec<&str> = manifest.lines().filter(|l| l.starts_with("spruce-vcs-merge")).collect();
        assert_eq!(lines, ["spruce-vcs-merge.workspace = true"], "{user}");
    }
}

#[test]
fn the_table_of_the_reference_has_every_language() {
    let reference = repo("docs/configuration.md");
    let rows = table(&reference, "| Language | Files | Merged by declarations | Cargo feature | Limits |");
    let ticked = |cell: &str| -> Vec<String> {
        cell.split('`').skip(1).step_by(2).map(String::from).collect() // the parts in backticks
    };
    let mut seen = vec![];
    for row in &rows {
        let [name, files, constructs, feature, limits] = row[..] else { panic!("{row:?}") };
        let feature = ticked(feature).join(",");
        let langs: Vec<Lang> = Lang::known().into_iter().filter(|l| l.feature() == feature).collect();
        assert!(!langs.is_empty(), "{name}: feature {feature}");
        let patterns: Vec<&str> = langs.iter().flat_map(|l| l.patterns().iter().copied()).collect();
        assert_eq!(ticked(files), patterns, "{name}");
        assert!(constructs.len() > 5, "{name}");
        assert_eq!(limits.starts_with("strict"), langs[0].is_strict(), "{name}: {limits}");
        seen.push(feature);
    }
    assert_eq!(seen, FEATURES, "one row each, in the order of the table of languages");
    let crate_readme = repo("crates/spruce-vcs-merge/README.md");
    for f in FEATURES {
        assert!(crate_readme.contains(&format!("`{f}`")), "{f} in the README of the crate");
    }
    let changes = repo("CHANGELOG.md");
    assert!(changes.contains("`PATTERNS`") && changes.contains("`Lang` has seven new variants"));
}

/// The measured builds are there with all it takes to repeat them, and the differences are those of the numbers.
#[test]
fn the_report_has_both_builds_and_their_differences() {
    report::has_both_builds("docs/langs1-report.md", "f3248dca0b5dbfcc5715e9330fe1a09795cab819");
}

/// The matrix of `scripts/langs1_features.sh` as it was then, with sixteen languages, was run whole, and passed. (What
/// the script has now: `langs2_contract.rs`.)
#[test]
fn the_report_has_the_whole_feature_matrix() {
    let sets = report::sets();
    let at = sets.iter().position(|(n, _)| n == "mixed-3").unwrap();
    let mut sets = sets[..=at].to_vec();
    assert_eq!(sets[0].0, "defaults");
    sets[0].1.truncate(16);

    // the sets cover what they have to
    let has = |want: &[&str]| sets.iter().any(|(_, f)| f == want);
    let strict = &FEATURES[9..16];
    assert!(has(&FEATURES[..16]) && has(&[]) && has(&FEATURES[..9]) && has(strict), "{sets:?}");
    assert!(strict.iter().all(|f| has(&[*f])), "{sets:?}");
    let in_part = |f: &String, part: &[&str]| part.contains(&f.as_str());
    let mixed = sets.iter().filter(|(_, fs)| {
        fs.len() < 9 && fs.iter().any(|f| in_part(f, strict)) && fs.iter().any(|f| in_part(f, &FEATURES[..9]))
    });
    assert!(mixed.count() >= 2, "{sets:?}");
    report::has_the_matrix("docs/langs1-report.md", &sets);
}

/// Every recorded merge is in the report, with where it is from, what became of it and the verdict on it.
#[test]
fn the_report_names_every_recorded_merge() {
    report::names_every_recorded_merge("langs1");
}

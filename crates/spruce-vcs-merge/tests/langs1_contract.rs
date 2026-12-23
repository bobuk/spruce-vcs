//! What has to agree with the table of languages (`src/lang.rs`): the file patterns, the cargo features of this
//! crate and of `spruce-vcs`, what this very build recognizes, the README, and the evidence in
//! `docs/langs1-report.md`.

#[path = "support/samples.rs"]
mod samples;

use samples::{FEATURES, SAMPLES, known};
use spruce_vcs_merge::{How, Lang, Mode, PATTERNS, line_merge, merge};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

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

/// A file of the repository.
fn repo(path: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// `[features]` of a manifest: each feature with what it turns on.
fn features_in(manifest: &str) -> BTreeMap<String, Vec<String>> {
    let part = manifest.split("\n[features]\n").nth(1).expect("[features]");
    let part = part.split("\n[").next().unwrap();
    let text: String = part.lines().filter(|l| !l.starts_with('#')).collect();
    let mut out = BTreeMap::new();
    for def in text.split(']').filter(|d| !d.trim().is_empty()) {
        let (name, on) = def.split_once("= [").expect("a feature is a list");
        let on = on.split(',').map(|x| x.trim().trim_matches('"').to_string()).filter(|x| !x.is_empty());
        assert!(out.insert(name.trim().to_string(), on.collect()).is_none(), "{name} twice");
    }
    out
}

#[test]
fn each_grammar_is_a_feature_of_both_crates_and_a_default() {
    let merge = repo("crates/spruce-vcs-merge/Cargo.toml");
    let cli = repo("crates/spruce-vcs/Cargo.toml");
    let (of_merge, of_cli) = (features_in(&merge), features_in(&cli));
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

/// The rows of the Markdown table under this header, cell by cell.
fn table<'a>(text: &'a str, header: &str) -> Vec<Vec<&'a str>> {
    let mut lines = text.lines().skip_while(|l| *l != header);
    assert!(lines.next().is_some(), "no table {header}");
    lines
        .skip(1)
        .take_while(|l| l.starts_with('|'))
        .map(|l| l.trim_matches('|').split('|').map(str::trim).collect())
        .collect()
}

#[test]
fn the_readme_table_has_every_language() {
    let readme = repo("README.md");
    let rows = table(&readme, "| Language | Files | Merged by declarations | Cargo feature | Limits |");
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

fn number(cell: &str) -> f64 {
    cell.replace([',', '`'], "").parse().unwrap_or_else(|_| panic!("not a number: {cell}"))
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// The measured builds are there with all it takes to repeat them, and the differences are those of the numbers.
#[test]
fn the_report_has_both_builds_and_their_differences() {
    let report = repo("docs/langs1-report.md");
    let commit = |what: &str| {
        let line = report.lines().find(|l| l.starts_with(what)).unwrap_or_else(|| panic!("no line {what}"));
        let id = line.split('`').nth(1).unwrap_or_default().to_string();
        assert!(id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit()), "{line}");
        id
    };
    assert_eq!(commit("- Baseline revision:"), "f3248dca0b5dbfcc5715e9330fe1a09795cab819");
    assert_ne!(commit("- Measured revision:"), "f3248dca0b5dbfcc5715e9330fe1a09795cab819");
    assert!(report.contains("cargo build --release --locked --offline -p spruce-vcs"), "the command");
    for what in ["CPU:", "OS:", "rustc:", "cargo:", "C compiler:", "Linker:", "Profile:", "Cache:", "Other load:"] {
        assert!(report.contains(&format!("- {what} ")), "the environment: {what}");
    }
    let runs = table(&report, "| Pair | Build | Elapsed, s | User, s | System, s | Binary, bytes | Load at start |");
    let of = |build: &str, col: usize| -> Vec<f64> {
        runs.iter().filter(|r| r[1] == build).map(|r| number(r[col])).collect()
    };
    let (n, m) = (of("before", 2).len(), of("after", 2).len());
    assert!(n >= 3 && n == m, "{n} builds before, {m} after");
    let sums = table(&report, "| | Before | After | Difference | |");
    let names: Vec<&str> = sums.iter().map(|r| r[0]).collect();
    assert_eq!(names, ["Elapsed, s (median)", "Processor time, s (median)", "Binary, bytes"]);
    let cpu = |b: &str| of(b, 3).into_iter().zip(of(b, 4)).map(|(u, s)| u + s).collect::<Vec<f64>>();
    for (row, col, digits) in [(0, 2, 1), (1, 0, 1), (2, 5, 0)] {
        let of = |b: &str| median(if col == 0 { cpu(b) } else { of(b, col) });
        let (before, after) = (of("before"), of("after"));
        let near = |cell: &str, want: f64| (number(cell) - want).abs() <= 0.51 * 10f64.powi(-digits);
        let r = &sums[row];
        assert!(near(r[1], before) && near(r[2], after), "{r:?}: medians {before} and {after}");
        let shown = number(r[3].trim_start_matches('+'));
        assert!((shown - (number(r[2]) - number(r[1]))).abs() < 0.001, "{r:?}");
        let percent = number(r[4].trim_start_matches('+').trim_end_matches(" %"));
        assert!((percent - (after / before - 1.0) * 100.0).abs() < 0.2, "{r:?}");
    }
}

/// The matrix of `scripts/langs1_features.sh` was run whole, and passed.
#[test]
fn the_report_has_the_whole_feature_matrix() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/langs1_features.sh");
    let out = Command::new("bash").arg(&script).arg("--list").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let list = String::from_utf8(out.stdout).unwrap();
    let sets: Vec<(&str, &str)> =
        list.lines().map(|l| l.split_once(':').unwrap()).map(|(n, f)| (n, f.trim())).collect();

    // the sets cover what they have to
    let has = |want: &[&str]| sets.iter().any(|(_, f)| f.split(',').filter(|x| !x.is_empty()).eq(want.iter().copied()));
    let strict: Vec<&str> = Lang::known().iter().filter(|l| l.is_strict()).map(|l| l.feature()).collect();
    assert_eq!(strict.len(), 7);
    assert!(has(&FEATURES) && has(&[]) && has(&FEATURES[..9]), "{list}");
    assert!(strict.iter().all(|f| has(&[*f])), "{list}");
    let mixed = sets.iter().filter(|(_, fs)| {
        let fs: Vec<&str> = fs.split(',').collect();
        fs.len() < 9 && fs.iter().any(|f| strict.contains(f)) && fs.iter().any(|f| FEATURES[..9].contains(f))
    });
    assert!(mixed.count() >= 2, "{list}");

    let report = repo("docs/langs1-report.md");
    let rows = table(&report, "| Package | Set | Features | Build | Grammars resolved | Recognition |");
    let mut want = vec![];
    for package in ["spruce-vcs-merge", "spruce-vcs"] {
        for (name, features) in &sets {
            let n = features.split(',').filter(|f| !f.is_empty()).count().to_string();
            let features = if features.is_empty() { "(none)" } else { features };
            want.push([package, name, features, "ok", &n, "ok"].map(String::from).to_vec());
        }
    }
    assert_eq!(rows, want);
}

/// Every recorded merge is in the report, with where it is from, what became of it and the verdict on it.
#[test]
fn the_report_names_every_recorded_merge() {
    let manifest = repo("crates/spruce-vcs-merge/tests/fixtures/langs1/manifest.json");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let report = repo("docs/langs1-report.md");
    let rows = table(&report, "| Case | Merge | File | By declarations | Verdict |");
    let cases = manifest["cases"].as_array().unwrap();
    assert_eq!(rows.len(), cases.len());
    for (row, c) in rows.iter().zip(cases) {
        let s = |k: &str| c[k].as_str().unwrap();
        assert_eq!(row[0], format!("`{}`", s("dir")));
        assert_eq!(row[1], format!("[{}]({}/commit/{})", &s("merge")[..10], s("repository"), s("merge")));
        assert_eq!(row[2], format!("`{}`", s("path")));
        assert_eq!(row[3], s("how"));
        assert_eq!(row[4], c["verdict"]["why"].as_str().unwrap_or("not clean: nothing to judge"), "{}", s("dir"));
    }
}

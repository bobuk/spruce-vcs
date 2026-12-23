//! What the reports in `docs/` and the manifests have to say, read from their text: used by the contract tests.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A file of the repository.
pub fn repo(path: &str) -> String {
    let p = root().join(path);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// `[features]` of a manifest: each feature with what it turns on.
pub fn features_in(manifest: &str) -> BTreeMap<String, Vec<String>> {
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

/// The rows of the Markdown table under this header, cell by cell.
pub fn table<'a>(text: &'a str, header: &str) -> Vec<Vec<&'a str>> {
    let mut lines = text.lines().skip_while(|l| *l != header);
    assert!(lines.next().is_some(), "no table {header}");
    lines
        .skip(1)
        .take_while(|l| l.starts_with('|'))
        .map(|l| l.trim_matches('|').split('|').map(str::trim).collect())
        .collect()
}

pub fn number(cell: &str) -> f64 {
    cell.replace([',', '`'], "").parse().unwrap_or_else(|_| panic!("not a number: {cell}"))
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// The measured builds of the report at `path` are there with all it takes to repeat them, and the differences are
/// those of the numbers.
pub fn has_both_builds(path: &str, baseline: &str) {
    let report = repo(path);
    let commit = |what: &str| {
        let line = report.lines().find(|l| l.starts_with(what)).unwrap_or_else(|| panic!("no line {what}"));
        let id = line.split('`').nth(1).unwrap_or_default().to_string();
        assert!(id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit()), "{line}");
        id
    };
    assert_eq!(commit("- Baseline revision:"), baseline);
    assert_ne!(commit("- Measured revision:"), baseline);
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

/// The sets of `scripts/langs1_features.sh --list`: a name and its features.
pub fn sets() -> Vec<(String, Vec<String>)> {
    let script = root().join("scripts/langs1_features.sh");
    let out = Command::new("bash").arg(&script).arg("--list").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let list = String::from_utf8(out.stdout).unwrap();
    let of = |l: &str| {
        let (name, features) = l.split_once(':').unwrap();
        let features = features.trim().split(',').filter(|f| !f.is_empty());
        (name.to_string(), features.map(String::from).collect())
    };
    list.lines().map(of).collect()
}

/// The report at `path` has the matrix of these sets, whole and passed.
pub fn has_the_matrix(path: &str, sets: &[(String, Vec<String>)]) {
    let report = repo(path);
    let rows = table(&report, "| Package | Set | Features | Build | Grammars resolved | Recognition |");
    let mut want = vec![];
    for package in ["spruce-vcs-merge", "spruce-vcs"] {
        for (name, features) in sets {
            let listed = if features.is_empty() { "(none)".to_string() } else { features.join(",") };
            let n = features.len().to_string();
            want.push([package, name, &listed, "ok", &n, "ok"].map(String::from).to_vec());
        }
    }
    assert_eq!(rows, want);
}

/// Every recorded merge of the set is in `docs/<set>-report.md`, with where it is from, what became of it and the
/// verdict on it.
pub fn names_every_recorded_merge(set: &str) {
    let manifest = repo(&format!("crates/spruce-vcs-merge/tests/fixtures/{set}/manifest.json"));
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let report = repo(&format!("docs/{set}-report.md"));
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

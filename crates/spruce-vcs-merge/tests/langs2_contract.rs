//! What has to agree with the languages added after `langs1_contract.rs`: the list of candidates and the evidence in
//! `docs/langs2-report.md`, the tests each enabled language needs, and the example in `docs/adding-a-language.md`.
//! That features, patterns and docs/configuration.md agree with the table of languages is in `langs1_contract.rs`, for all.

#[path = "support/report.rs"]
mod report;
#[path = "support/samples.rs"]
#[allow(dead_code)]
mod samples;

use report::{features_in, number, repo, table};
use samples::{FEATURES, SAMPLES};
use spruce_vcs_merge::{Lang, PATTERNS};
use std::collections::BTreeSet;
use std::path::Path;

const REPORT: &str = "docs/langs2-report.md";
const GUIDE: &str = "docs/adding-a-language.md";

/// The languages the work had to add, and those it had to judge.
const MANDATORY: [&str; 6] = ["Scala", "Dart", "Elixir", "Zig", "Bash", "Markdown"];
const ASSESSED: [&str; 12] =
    ["Haskell", "OCaml", "R", "Julia", "Perl", "HTML", "CSS", "SQL", "YAML", "HCL", "PowerShell", "Objective-C"];

/// The strict languages after the seven of langs1.
fn added() -> Vec<Lang> {
    Lang::known().into_iter().filter(|l| l.is_strict()).skip(7).collect()
}

fn ticked(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

fn is_date(s: &str) -> bool {
    let n: Vec<&str> = s.split('-').collect();
    n.len() == 3 && n[0].len() == 4 && n[1].len() == 2 && n[2].len() == 2 && n.concat().parse::<u32>().is_ok()
}

/// One row of the list of candidates.
struct Candidate<'a> {
    name: &'a str,
    files: Vec<&'a str>,
    krate: &'a str,
    version: &'a str,
    upstream: &'a str,
    license: &'a str,
    dates: [&'a str; 2],
    size: &'a str,
    unread: &'a str,
    decision: &'a str,
}

fn candidates(report: &str) -> Vec<Candidate<'_>> {
    let rows = table(
        report,
        "| Candidate | Files | Crate | Grammar | License | Released | Last commit | Code and data, bytes | Not read | Decision |",
    );
    rows.into_iter()
        .map(|r| {
            let [name, files, krate, upstream, license, released, commit, size, unread, decision] = r[..] else {
                panic!("{r:?}")
            };
            let (krate, version) = ticked(krate)[0].split_once(' ').unwrap_or_else(|| panic!("{name}: {krate}"));
            let files = ticked(files);
            Candidate {
                name,
                files,
                krate,
                version,
                upstream,
                license,
                dates: [released, commit],
                size,
                unread,
                decision,
            }
        })
        .collect()
}

/// The section of a candidate: its merge unit, benefit, risks and decision.
fn section<'a>(report: &'a str, name: &str) -> [&'a str; 4] {
    let part = report.split(&format!("\n### {name}\n")).nth(1).unwrap_or_else(|| panic!("no section {name}"));
    let part = part.split("\n## ").next().unwrap().split("\n### ").next().unwrap();
    ["Merge unit", "Benefit", "Risks", "Decision"].map(|what| {
        let text = part.split(&format!("- **{what}:** ")).nth(1).unwrap_or_else(|| panic!("{name}: no {what}"));
        text.split("\n- **").next().unwrap().trim()
    })
}

#[test]
fn the_report_judges_every_candidate_with_evidence() {
    let report = repo(REPORT);
    let lock = repo("Cargo.lock");
    let all = candidates(&report);
    let names: Vec<&str> = all.iter().map(|c| c.name).collect();
    for name in MANDATORY.iter().chain(&ASSESSED) {
        assert_eq!(names.iter().filter(|n| *n == name).count(), 1, "{name}");
    }
    let mut reasons = BTreeSet::new();
    let mut enabled = vec![];
    for c in &all {
        let name = c.name;
        // where the grammar is, at which revision, and its license read there
        let (_, link) = c.upstream.split_once("](https://github.com/").unwrap_or_else(|| panic!("{name}: upstream"));
        let (source, revision) = link.trim_end_matches(')').split_once("/tree/").unwrap();
        assert!(source.split('/').count() == 2 && revision.len() == 40, "{name}: {link}");
        assert!(revision.bytes().all(|b| b.is_ascii_hexdigit()), "{name}: {revision}");
        let license = c.license.split(']').next().unwrap().trim_start_matches('[');
        assert!(["MIT", "Apache-2.0"].contains(&license), "{name}: {license}");
        assert!(c.license.contains(&format!("](https://github.com/{source}/blob/{revision}/LICENSE")), "{name}");
        assert!(c.dates.iter().all(|d| is_date(d)), "{name}: {:?}", c.dates);
        assert!(number(c.size) > 10_000.0, "{name}: {}", c.size);
        assert!(c.unread.contains('%'), "{name}: {}", c.unread);

        let [unit, benefit, risks, decision] = section(&report, name);
        for text in [unit, benefit, risks, decision] {
            assert!(text.len() > 40, "{name}: {text}");
        }
        assert!(reasons.insert(decision), "{name}: a reason of its own");

        let locked = format!("name = \"{}\"\nversion = \"{}\"\n", c.krate, c.version);
        let langs: Vec<Lang> = Lang::known().into_iter().filter(|l| l.patterns() == c.files).collect();
        match c.decision {
            "enabled" => {
                let [lang] = langs[..] else { panic!("{name}: no language with the files {:?}", c.files) };
                assert!(added().contains(&lang) && FEATURES.contains(&lang.feature()), "{name}");
                assert!(lock.contains(&locked), "{name}: Cargo.lock has not {} {}", c.krate, c.version);
                assert!(decision.starts_with("enabled"), "{name}: {decision}");
                enabled.push(lang);
            }
            "rejected" => {
                assert!(!lock.contains(&format!("name = \"{}\"\n", c.krate)), "{name}: {} is linked", c.krate);
                for p in &c.files {
                    assert!(!PATTERNS.contains(p), "{name}: {p} has a language");
                    assert!(Lang::candidates(&p.replace('*', "a")).is_empty(), "{name}: {p} has a language");
                }
                assert!(decision.starts_with("rejected") && decision.len() > 120, "{name}: {decision}");
            }
            other => panic!("{name}: {other}"),
        }
    }
    assert_eq!(enabled, added(), "the enabled candidates are the languages added, in their order");
    for name in MANDATORY {
        assert!(all.iter().any(|c| c.name == name && c.decision == "enabled"), "{name} has to be there");
    }
}

/// The ranking the popular languages were taken from: each one is a language of spruce or a candidate.
#[test]
fn the_report_covers_the_ranking() {
    let report = repo(REPORT);
    let line = |what: &str| {
        let of = |l: &str| l.strip_prefix(&format!("- {what}: ")).map(String::from);
        report.lines().find_map(of).unwrap_or_else(|| panic!("no line {what}"))
    };
    assert!(line("Ranking").contains("](https://"), "{}", line("Ranking"));
    assert!(is_date(&line("Published")) && is_date(&line("Read")));
    let cutoff: usize = line("Cutoff").strip_prefix("the first ").unwrap().split(' ').next().unwrap().parse().unwrap();
    let rows = table(&report, "| Place | Language | In spruce |");
    assert_eq!(rows.len(), cutoff);
    let judged: Vec<&str> = candidates(&report).iter().map(|c| c.name).collect();
    let mut last = 0.0;
    for r in rows {
        assert!(number(r[0]) >= last && number(r[0]) <= cutoff as f64, "{r:?}");
        last = number(r[0]);
        match ticked(r[2])[..] {
            [feature] => assert!(FEATURES.contains(&feature), "{r:?}"),
            _ => assert!(judged.contains(&r[2].trim_start_matches("candidate ")), "{r:?}"),
        }
    }
}

/// YAML and SQL keep the line merge, and the report shows the cases that are why.
#[test]
fn the_report_says_why_yaml_and_sql_stay_line_based() {
    let report = repo(REPORT);
    let tests = repo("crates/spruce-vcs-merge/tests/langs2.rs");
    let rows = table(&report, "| Format | Unsafe case | Why both additions cannot just be kept |");
    for format in ["YAML", "SQL"] {
        assert!(rows.iter().filter(|r| r[0] == format).count() >= 3, "{format}");
    }
    for r in &rows {
        assert!(tests.contains(&format!("\"{}\"", r[1])), "langs2.rs has no case {}", r[1]);
        assert!(r[2].len() > 40, "{r:?}");
    }
}

/// Each language added has all its kinds of test: exact cases, seeded merges, recorded merges, a fixture, a sample of
/// each file pattern and the driver the whole way. `langs2.rs` asks what the exact cases have to cover.
#[test]
fn every_added_language_is_tested() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let properties = repo("crates/spruce-vcs-merge/tests/langs2_properties.rs");
    let driver = repo("crates/spruce-vcs/tests/langs2_driver.rs");
    let manifest = repo("crates/spruce-vcs-merge/tests/fixtures/langs2/manifest.json");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    for l in added() {
        let name = l.name();
        assert!(tests.join(format!("langs2/{name}.txt")).is_file(), "{name}: no exact cases");
        assert!(tests.join(format!("fixtures/{name}")).is_dir(), "{name}: no fixture");
        let seeded = properties.lines().find(|p| p.starts_with("properties!")).unwrap();
        assert!(seeded.split([' ', ',']).any(|w| w == name), "{name}: no seeded merges");
        let recorded = manifest["cases"].as_array().unwrap().iter().filter(|c| c["language"] == name).count();
        assert!(recorded >= 3, "{name}: {recorded} recorded merges");
        assert!(driver.contains(&format!("#[test]\nfn {name}() {{")), "{name}: no test with the driver");
        for p in l.patterns() {
            assert!(driver.contains(&format!("\"{p}\"")), "{name}: the driver test has not {p}");
            assert!(SAMPLES.iter().any(|s| s.path.ends_with(&p[1..])), "{name}: no sample of {p}");
        }
    }
}

#[test]
fn the_report_has_both_builds_and_their_differences() {
    report::has_both_builds(REPORT, "c0d101458ebc5ac42a2a4c58139120413236a6ab");
    // what each added grammar weighs
    let report = repo(REPORT);
    let sizes = table(&report, "| Grammar | Crate | Code and data, bytes |");
    let enabled: Vec<Candidate> = candidates(&report).into_iter().filter(|c| c.decision == "enabled").collect();
    assert_eq!(sizes.len(), enabled.len());
    for (row, c) in sizes.iter().zip(enabled) {
        assert_eq!(row[..], [c.name, &format!("{} {}", c.krate, c.version), c.size]);
    }
}

#[test]
fn the_report_has_the_whole_feature_matrix() {
    let sets = report::sets();
    let has = |want: &[&str]| sets.iter().any(|(_, f)| f == want);
    assert_eq!(sets[0].1, FEATURES, "the defaults");
    assert!(has(&[]) && has(&FEATURES[..9]) && has(&FEATURES[..16]) && has(&FEATURES[16..]), "{sets:?}");
    for l in Lang::known().iter().filter(|l| l.is_strict()) {
        assert!(has(&[l.feature()]), "no build with {} alone", l.feature());
    }
    let mixed = sets.iter().filter(|(_, fs)| {
        fs.len() < 9
            && [0..9, 9..16, 16..25].into_iter().all(|p| fs.iter().any(|f| FEATURES[p.clone()].contains(&&**f)))
    });
    assert!(mixed.count() >= 2, "{sets:?}");
    report::has_the_matrix(REPORT, &sets);
}

#[test]
fn the_report_names_every_recorded_merge() {
    report::names_every_recorded_merge("langs2");
}

/// The fenced blocks of this kind in a Markdown text.
fn blocks<'a>(text: &'a str, kind: &str) -> Vec<&'a str> {
    text.split(&format!("\n```{kind}\n")).skip(1).map(|b| b.split("\n```").next().unwrap()).collect()
}

/// The guide adds HCL as an example: what it shows is what is there, and its commands name what exists.
#[test]
fn the_guide_shows_a_registered_language_and_commands_that_run() {
    let guide = repo(GUIDE);
    let lang = Lang::known().into_iter().find(|l| l.name() == "hcl").unwrap();
    for p in lang.patterns() {
        assert!(guide.contains(&format!("`{p}`")), "{p}");
    }

    // the code is that of the sources, line for line
    let source = repo("crates/spruce-vcs-merge/src/lang.rs");
    let rust = blocks(&guide, "rust");
    assert!(rust.iter().any(|b| b.contains("lang: Lang::Hcl,") && b.contains("grammar: ")), "the row of the table");
    assert!(rust.iter().any(|b| b.contains("const HCL: Rules")), "its rules");
    for b in rust {
        assert!(source.contains(b), "src/lang.rs has not:\n{b}");
    }
    let manifests = [repo("crates/spruce-vcs-merge/Cargo.toml"), repo("crates/spruce-vcs/Cargo.toml")];
    let toml = blocks(&guide, "toml");
    assert_eq!(toml.len(), 2, "one per crate");
    for (b, manifest) in toml.iter().zip(&manifests) {
        for l in b.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            assert!(manifest.lines().any(|m| m == l), "no line {l}");
        }
    }
    let cases = blocks(&guide, "text");
    assert!(!cases.is_empty());
    for b in cases {
        assert!(repo("crates/spruce-vcs-merge/tests/langs2/hcl.txt").contains(b), "hcl.txt has not:\n{b}");
    }

    // the commands
    let sets = report::sets();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let commands: Vec<&str> = blocks(&guide, "sh").iter().flat_map(|b| b.lines()).collect();
    let mut seen = BTreeSet::new();
    for c in commands.iter().filter(|c| !c.is_empty() && !c.starts_with('#')) {
        let words: Vec<&str> = c.split_whitespace().skip_while(|w| w.contains('=')).collect();
        let after = |flag: &str| -> Vec<&str> { words.windows(2).filter(|w| w[0] == flag).map(|w| w[1]).collect() };
        let packages = after("-p");
        for p in &packages {
            assert!(crates.join(p).is_dir(), "{c}: no package {p}");
        }
        for t in after("--test") {
            assert!(crates.join(packages[0]).join(format!("tests/{t}.rs")).is_file(), "{c}: no test {t}");
            seen.insert(t);
        }
        for e in after("--example") {
            assert!(crates.join(packages[0]).join(format!("examples/{e}.rs")).is_file(), "{c}: no example {e}");
            seen.insert(e);
        }
        for f in after("--features").iter().flat_map(|f| f.split(',')) {
            let manifest = repo(&format!("crates/{}/Cargo.toml", packages[0]));
            assert!(features_in(&manifest).contains_key(f), "{c}: no feature {f}");
        }
        for path in words.iter().filter(|w| w.starts_with("crates/") || w.starts_with("scripts/")) {
            assert!(crates.join("..").join(path).exists(), "{c}: no {path}");
        }
        if let Some(at) = words.iter().position(|w| *w == "scripts/langs1_features.sh") {
            seen.insert("matrix");
            for set in words[at + 1..].iter().filter(|w| !w.starts_with("--")) {
                assert!(sets.iter().any(|(n, _)| n == set) || set.starts_with("spruce-vcs"), "{c}: no set {set}");
            }
        }
    }
    let want = ["fixtures", "langs1_contract", "langs2", "langs2_contract", "langs2_driver", "langs2_properties"];
    for t in want.iter().chain(&["langs2_replay", "matrix", "replay"]) {
        assert!(seen.contains(t), "the guide has no command for {t}");
    }
    assert!(
        repo("docs/configuration.md").contains("(adding-a-language.md)")
            && repo("docs/configuration.md").contains("(langs2-report.md)")
    );
    assert!(repo("CHANGELOG.md").contains("`Lang` has nine new variants"));
}

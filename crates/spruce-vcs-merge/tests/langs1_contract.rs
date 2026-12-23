//! What has to agree with the table of languages (`src/lang.rs`): the file patterns, the cargo features of this
//! crate and of `spruce-vcs`, what this very build recognizes, the README, and the evidence in
//! `docs/langs1-report.md`.

#[path = "support/samples.rs"]
mod samples;

use samples::{FEATURES, SAMPLES, known};
use spruce_vcs_merge::{How, Lang, Mode, PATTERNS, line_merge, merge};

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

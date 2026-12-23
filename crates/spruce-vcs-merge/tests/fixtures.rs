//! Fixture triples per language (`tests/fixtures/<lang>/{base,ours,theirs,expected}.<ext>`): a plain line merge
//! conflicts, the structural merge does not, and gives `expected`. `SPRUCE_UPDATE_FIXTURES=1` writes `expected`.

use spruce_vcs_merge::{How, Lang, Mode, line_merge, merge};
use std::path::Path;

#[test]
fn every_fixture_merges_structurally() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut done = vec![];
    for d in std::fs::read_dir(&root).unwrap() {
        let dir = d.unwrap().path();
        if dir.ends_with("langs1") || dir.ends_with("langs2") {
            continue; // recorded merges: `langs1_replay.rs`, `langs2_replay.rs`
        }
        let ext = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|f| f.ok())
            .find_map(|f| f.path().file_name()?.to_str()?.strip_prefix("base.").map(String::from))
            .unwrap();
        let read = |n: &str| std::fs::read(dir.join(format!("{n}.{ext}"))).unwrap();
        let (b, o, t) = (read("base"), read("ours"), read("theirs"));
        let path = format!("src/file.{ext}");
        let lang = Lang::of(&path).unwrap_or_else(|| panic!("no grammar for {path}"));
        assert!(!line_merge(&b, &o, &t).unwrap().1, "{}: the line merge should conflict", dir.display());
        let r = merge(&path, &b, &o, &t, Mode::Builtin);
        assert_eq!(r.how, How::Structural, "{}: {:?}\n{}", dir.display(), r.note, String::from_utf8_lossy(&r.text));
        let exp = dir.join(format!("expected.{ext}"));
        if std::env::var_os("SPRUCE_UPDATE_FIXTURES").is_some() {
            std::fs::write(&exp, &r.text).unwrap();
        }
        assert_eq!(
            String::from_utf8_lossy(&r.text),
            String::from_utf8_lossy(&std::fs::read(&exp).unwrap()),
            "{}",
            dir.display()
        );
        // off: the line merge's conflict stands
        assert_eq!(merge(&path, &b, &o, &t, Mode::Off).how, How::Conflict);
        done.push(lang.name());
    }
    done.sort();
    let mut all: Vec<&str> = Lang::all().iter().map(|l| l.name()).collect();
    all.sort();
    assert_eq!(done, all, "a fixture for every compiled-in grammar");
}

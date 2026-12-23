//! Exact merges of the nine languages of langs2: the whole text and the [`How`] of every case in
//! `tests/langs2/<language>.txt`, and git's own result, byte for byte, wherever a structural merge is refused. Also
//! what stays with the line merge: YAML and SQL, by comparison with it. `SPRUCE_UPDATE_FIXTURES=1` writes the
//! expected texts: read what changed.

#[path = "support/cases.rs"]
mod cases;

use cases::{LANGS1, LANGS2, check, load};
use spruce_vcs_merge::{How, Lang, Mode, line_merge, merge};

macro_rules! exact {
    ($($test:ident $i:literal),*) => {$(
        #[test]
        fn $test() {
            let (lang, name, path) = LANGS2[$i];
            check(lang, name, path);
        }
    )*};
}
exact!(scala 0, dart 1, elixir 2, zig 3, bash 4, markdown 5, hcl 6, haskell 7, r 8);

/// What every language needs a case of; then what only this one has.
fn kinds(name: &str) -> Vec<&'static str> {
    let own = match name {
        "scala" => "imports nested overloads indentation script",
        "dart" => "imports nested overloads methods",
        "elixir" => "imports nested overloads clauses attributes",
        "zig" => "imports nested containers layout",
        "bash" => "commands heredoc first-line",
        "markdown" => "nested setext atx preamble code duplicate changelog",
        "hcl" => "nested pinned",
        "haskell" => "imports nested clauses layout",
        "r" => "commands replaced",
        // a language somebody adds: its cases, and the kinds only it has, come first
        _ => panic!("no kinds of cases for {name}: add them here"),
    };
    let all = "constructs additions identical compatible incompatible delete-edit trivia order ambiguous unsafe text";
    all.split_whitespace().chain(own.split_whitespace()).collect()
}

/// Every strict language of the table is tested here or in langs1, and has every kind of case.
#[test]
fn every_language_has_every_kind_of_case() {
    let tested: Vec<&str> = LANGS1.iter().chain(&LANGS2).map(|l| l.1).collect();
    assert_eq!(cases::strict(), tested, "an enabled language without cases");
    for (_, name, path) in LANGS2 {
        let cases = load(name, path);
        let missing: Vec<&str> =
            kinds(name).into_iter().filter(|k| !cases.iter().any(|c| c.covers.iter().any(|x| x == k))).collect();
        assert!(missing.is_empty(), "{name} has no case for {missing:?}");
        for how in [How::Structural, How::Partial, How::Conflict, How::Text] {
            assert!(cases.iter().any(|c| c.how == how), "{name}: no case ends as {how:?}");
        }
        let structural = cases.iter().filter(|c| c.how == How::Structural).count();
        assert!(structural >= 5, "{name}: {structural} structural cases");
        // the names are what an update writes by
        let names: std::collections::HashSet<&str> = cases.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.len(), cases.len(), "{name}: two cases of one name");
    }
}

#[test]
fn a_version_that_does_not_parse_is_gits() {
    let refused = cases::a_version_that_does_not_parse_is_gits(&LANGS2);
    assert!(refused > 200 || Lang::all().len() < Lang::known().len(), "{refused} refusals");
}

#[test]
fn text_a_merge_cannot_be_sure_of_is_gits() {
    cases::text_a_merge_cannot_be_sure_of_is_gits(&LANGS2);
}

#[test]
fn crlf_and_a_byte_order_mark_stay() {
    cases::crlf_and_a_byte_order_mark_stay(&LANGS2);
}

#[test]
fn clean_text_and_mode_off_are_gits() {
    cases::clean_text_and_mode_off_are_gits(&LANGS2);
}

/// YAML and SQL have no merge by declarations, and no exception from that (`docs/langs2-report.md` says why). Each of
/// these is a merge that taking both sides' entries, as the other languages do, would get wrong: what comes out is
/// git's result, with its conflict.
#[test]
fn yaml_and_sql_migrations_are_gits() {
    let cases = [
        (
            "steps run in the order they stand in",
            ".github/workflows/ci.yml",
            "steps:\n  - run: build\n  - run: deploy\n",
            "steps:\n  - run: build\n  - run: test\n  - run: deploy\n",
            "steps:\n  - run: build\n  - run: migrate\n  - run: deploy\n",
        ),
        (
            "a key under another parent is another key, and only blanks say which",
            "values.yaml",
            "a:\n  b: 1\n",
            "a:\n  b: 1\n  c: 2\n",
            "a:\n  b: 1\nc: 3\n",
        ),
        (
            "an alias means the anchor above it",
            "values.yaml",
            "one: &x 1\nuse: *x\n",
            "one: &x 1\ntwo: &x 2\nuse: *x\n",
            "one: &x 1\ncopy: *x\nuse: *x\n",
        ),
        (
            "of two merge keys the first one wins",
            "docker-compose.yml",
            "web:\n  <<: *base\n  image: web\n",
            "web:\n  <<: *base\n  <<: *ours\n  image: web\n",
            "web:\n  <<: *base\n  <<: *theirs\n  image: web\n",
        ),
        (
            "two migrations in one file run one after the other",
            "db/migrations/0007.sql",
            "CREATE TABLE a (id int);\n",
            "CREATE TABLE a (id int);\nALTER TABLE a RENAME TO b;\n",
            "CREATE TABLE a (id int);\nALTER TABLE a ADD COLUMN n int;\n",
        ),
        (
            "an index needs the column another statement adds",
            "db/schema.sql",
            "CREATE TABLE a (id int);\nCOMMIT;\n",
            "CREATE TABLE a (id int);\nCREATE INDEX i ON a (n);\nCOMMIT;\n",
            "CREATE TABLE a (id int);\nALTER TABLE a ADD n int;\nCOMMIT;\n",
        ),
        (
            "columns of a table have an order, and INSERT without names goes by it",
            "db/schema.sql",
            "CREATE TABLE a (\n  id int,\n  z int\n);\nINSERT INTO a VALUES (1, 2);\n",
            "CREATE TABLE a (\n  id int,\n  x int,\n  z int\n);\nINSERT INTO a VALUES (1, 2);\n",
            "CREATE TABLE a (\n  id int,\n  y int,\n  z int\n);\nINSERT INTO a VALUES (1, 2);\n",
        ),
    ];
    for (what, path, base, ours, theirs) in cases {
        assert!(Lang::candidates(path).is_empty(), "{path}");
        let [b, o, t] = [base, ours, theirs].map(str::as_bytes);
        let (line, clean) = line_merge(b, o, t).unwrap();
        assert!(!clean, "{what}: git merges it");
        let r = merge(path, b, o, t, Mode::Builtin);
        assert_eq!((r.how, r.clean()), (How::Conflict, false), "{what}");
        assert_eq!(r.text, line, "{what}");
        assert_eq!(r.note.as_deref(), Some("no grammar for this file"), "{what}");
        assert!(r.conflicts.is_empty(), "{what}");
    }
}

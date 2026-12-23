use super::*;

fn m(path: &str, b: &str, o: &str, t: &str) -> Outcome {
    merge(path, b.as_bytes(), o.as_bytes(), t.as_bytes(), Mode::Builtin)
}

fn s(o: &Outcome) -> String {
    String::from_utf8_lossy(&o.text).into_owned()
}

const BASE: &str = "import os\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n";

#[test]
fn clean_line_merges_stay_text_merges() {
    let o = "import os\n\n\ndef a():\n    return 10\n\n\ndef b():\n    return 2\n";
    let t = "import os\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 20\n";
    assert_eq!(m("x.py", BASE, o, t).how, How::Text);
}

#[test]
fn deleted_on_one_side_changed_on_the_other_is_a_conflict_there_only() {
    let o = "import os\n\n\ndef b():\n    return 2\n\n\ndef c():\n    pass\n";
    let t = "import os\n\n\ndef a():\n    return 100\n\n\ndef b():\n    return 2\n\n\ndef d():\n    pass\n";
    let r = m("x.py", BASE, o, t);
    assert_eq!(r.how, How::Partial);
    assert_eq!(r.conflicts, ["def a (deleted by ours)"]);
    assert!(!r.clean());
    assert_eq!(s(&r).matches("<<<<<<<").count(), 1);
    assert!(s(&r).contains("def c") && s(&r).contains("def d"), "the rest is merged");
}

#[test]
fn deleted_on_one_side_unchanged_on_the_other_is_dropped_and_imports_too() {
    let o = "\n\ndef b():\n    return 2\n\n\ndef c():\n    pass\n";
    let t = "import os\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef d():\n    pass\n";
    let r = m("x.py", BASE, o, t);
    assert_eq!(r.how, How::Structural, "{:?}", r.note);
    assert!(!s(&r).contains("def a") && !s(&r).contains("import os"));
    assert!(s(&r).contains("def c") && s(&r).contains("def d"));
}

#[test]
fn the_same_line_changed_on_both_sides_is_a_conflict_in_that_function_only() {
    let o = "import os\n\n\ndef a():\n    return 10\n\n\ndef b():\n    return 2\n\n\ndef c():\n    pass\n";
    let t = "import os\n\n\ndef a():\n    return 11\n\n\ndef b():\n    return 2\n\n\ndef d():\n    pass\n";
    let r = m("x.py", BASE, o, t);
    assert_eq!(r.how, How::Partial);
    assert_eq!(r.conflicts, ["def a"]);
    let text = s(&r);
    // the markers sit inside def a, around its one changed line; def c and def d are both merged in
    let (start, end) = (text.find("<<<<<<<").unwrap(), text.find(">>>>>>>").unwrap());
    assert!(text.find("def a").unwrap() < start && end < text.find("def b").unwrap(), "{text}");
    assert!(text[start..end].contains("return 10") && text[start..end].contains("return 11"));
    assert!(text.contains("def c") && text.contains("def d"));
    // settling the conflict either way gives a file that parses
    assert_eq!(side(&text, true).matches("return 10").count(), 1);
    assert!(!side(&text, false).contains("return 10") && !side(&text, false).contains("<<<<<<<"));
}

#[test]
fn a_method_changed_on_both_sides_leaves_the_rest_of_the_class_merged() {
    let b = "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n        return 2\n";
    let o = "class A:\n    def f(self):\n        return 10\n\n    def g(self):\n        return 2\n\n    def h(self):\n        pass\n";
    let t = "class A:\n    def f(self):\n        return 11\n\n    def g(self):\n        return 20\n\n    def i(self):\n        pass\n";
    let r = m("x.py", b, o, t);
    assert_eq!(r.how, How::Partial, "{:?}\n{}", r.note, s(&r));
    assert_eq!(r.conflicts.len(), 1, "{:?}", r.conflicts);
    let text = s(&r);
    assert!(text.contains("return 20") && text.contains("def h") && text.contains("def i"), "{text}");
    assert_eq!(text.matches("<<<<<<<").count(), 1);
}

#[test]
fn the_same_name_added_differently_on_both_sides_is_a_conflict() {
    let o = format!("{BASE}\n\ndef c():\n    return 'ours'\n");
    let t = format!("{BASE}\n\ndef c():\n    return 'theirs'\n");
    let r = m("x.py", BASE, &o, &t);
    assert_eq!(r.how, How::Partial);
    assert_eq!(r.conflicts, ["def c"]);
}

#[test]
fn the_same_statement_outside_declarations_changed_on_both_sides_is_a_conflict_there_only() {
    let b = "x = 1\nprint(x)\n\n\ndef a():\n    pass\n";
    let o = "x = 1\nprint(x, 1)\n\n\ndef a():\n    pass\n\n\ndef c():\n    pass\n";
    let t = "x = 1\nprint(x, 2)\n\n\ndef a():\n    pass\n\n\ndef d():\n    pass\n";
    let r = m("x.py", b, o, t);
    assert_eq!(r.how, How::Partial, "{:?}", r.note);
    assert_eq!(r.conflicts, ["the statements after var x"]);
    let text = s(&r);
    let (start, end) = (text.find("<<<<<<<").unwrap(), text.find(">>>>>>>").unwrap());
    assert!(text[start..end].contains("print(x, 1)") && text[start..end].contains("print(x, 2)"));
    assert!(!text[start..end].contains("x = 1"), "only the changed statement is marked: {text}");
    assert!(text.contains("def c") && text.contains("def d"));
}

#[test]
fn different_statements_outside_declarations_changed_on_both_sides_merge() {
    let b = "x = 1\nprint(x)\n\n\ndef a():\n    pass\n\n\nmain()\n";
    let o = "x = 2\nprint(x)\n\n\ndef a():\n    pass\n\n\ndef c():\n    pass\n\n\nmain()\n";
    let t = "x = 1\nprint(x)\n\n\ndef a():\n    pass\n\n\nmain(debug=True)\n";
    let r = m("x.py", b, o, t);
    assert!(r.clean(), "{:?} {:?}", r.how, r.note);
    assert_eq!(s(&r), "x = 2\nprint(x)\n\n\ndef a():\n    pass\n\n\ndef c():\n    pass\n\n\nmain(debug=True)\n");
}

#[test]
fn unknown_languages_and_off_keep_the_line_merge() {
    let o = format!("{BASE}x\n");
    let t = format!("{BASE}y\n");
    assert_eq!(m("notes.txt", BASE, &o, &t).note.as_deref(), Some("no grammar for this file"));
    let r = merge("x.py", BASE.as_bytes(), o.as_bytes(), t.as_bytes(), Mode::Off);
    assert_eq!((r.how, r.note), (How::Conflict, None));
}

#[test]
fn syntax_errors_are_counted() {
    let mut p = Parser::new();
    p.set_language(&Lang::Python.grammar().unwrap()).unwrap();
    assert_eq!(errors(&p.parse("def a():\n    return 1\n", None).unwrap()), 0);
    assert!(errors(&p.parse("def a(:\n    return (1\n", None).unwrap()) > 0);
}

#[test]
fn languages_by_path() {
    assert_eq!(Lang::of("a/b.tsx"), Some(Lang::Tsx));
    assert_eq!(Lang::of("Rakefile"), Some(Lang::Ruby));
    assert_eq!(Lang::of("x.lua"), Some(Lang::Lua));
    assert_eq!(Lang::of("README.md"), Some(Lang::Markdown));
    assert_eq!(Lang::of("notes.txt"), None);
    // the lock file of Terraform is no configuration
    assert_eq!(Lang::of("infra/.terraform.lock.hcl"), None);
}

#[test]
fn one_import_changed_on_both_sides_is_not_kept_twice() {
    let b = "import { a } from \"x\";\n\nexport function f() {\n  return a;\n}\n";
    let o = "import { a, b } from \"x\";\n\nexport function f() {\n  return a;\n}\n\nexport function g() {\n  return b;\n}\n";
    let t = "import { a, c } from \"x\";\n\nexport function f() {\n  return a;\n}\n\nexport function h() {\n  return c;\n}\n";
    let r = m("x.ts", b, o, t);
    assert_eq!(r.how, How::Partial, "{}", s(&r));
    assert!(r.note.as_deref().unwrap().contains("from \"x\""));
    assert!(s(&r).contains("function g") && s(&r).contains("function h"), "the functions are merged");
    assert_eq!(s(&r).matches("<<<<<<<").count(), 1, "only the import line conflicts");
}

#[test]
fn a_declaration_replaced_on_both_sides_is_not_kept_twice() {
    // ours splits the `var` list into one per line, theirs adds a name to it: git's line merge conflicts here
    let b = "var http = require('http')\n  , fresh = require('fresh');\n\nfunction a() {\n  return 1;\n}\n\nmain();\n";
    let o = "var accepts = require('accepts');\nvar http = require('http');\nvar fresh = require('fresh');\n\nfunction a() {\n  return 1;\n}\n\nmain(1);\n";
    let t = "var http = require('http')\n  , fresh = require('fresh')\n  , proxy = require('proxy');\n\nfunction a() {\n  return 1;\n}\n\nmain(2);\n";
    let r = m("x.js", b, o, t);
    assert!(!r.clean(), "{}", s(&r));
    assert_eq!(r.conflicts, ["var http", "the statements after function a"]);
    // taking our side of every conflict gives our file back: nothing of theirs was kept beside it
    assert_eq!(side(&s(&r), true), o);
}

#[test]
fn a_declaration_rewritten_under_a_new_name_and_deleted_on_the_other_side_is_a_conflict() {
    let b = "def old():\n    return compute(1)\n\n\ndef keep():\n    pass\n";
    let o = "def keep():\n    pass\n";
    let t = "def new():\n    return compute(1)\n\n\ndef keep():\n    pass\n";
    let r = m("x.py", b, o, t);
    assert_eq!(r.how, How::Conflict, "{}", s(&r));
    assert!(r.note.unwrap().contains("return compute(1)"));
    // one side renaming it while the other leaves it alone is fine
    let o = "def mine():\n    return compute(1)\n\n\ndef keep():\n    pass\n";
    let t = "def old():\n    return compute(1)\n\n\ndef keep():\n    return 1\n";
    let r = m("x.py", b, o, t);
    assert!(r.clean() && s(&r).contains("def mine") && !s(&r).contains("def old"), "{}", s(&r));
}

#[test]
fn counting_lines_catches_what_keys_miss() {
    let b = "a\nb\n";
    // ours deleted `b`, theirs kept it: a merge keeping it lost ours' deletion
    assert_eq!(miscounted(&[','], b, "a\n", b, &["a\nb\n".into()]), Some("b".into()));
    assert_eq!(miscounted(&[','], b, "a\n", b, &["a\n".into()]), None);
    // both sides changed how often `a` occurs: nothing to expect; lines of punctuation are not counted
    assert_eq!(miscounted(&[','], b, "a\na\nb\n}\n", "b\n", &["b\n}\n}\n".into()]), None);
    // with a conflict, one way of settling it must give the count
    assert_eq!(miscounted(&[','], b, "a\nb\nc\n", b, &["a\nb\nc\n".into(), "a\nb\n".into()]), None);
}

#[test]
fn a_file_added_on_both_sides_is_a_conflict() {
    let o = "import { a } from './a.js';\n\ndescribe('a', () => {\n  it('works', () => {});\n});\n";
    let t = "import { a } from './a';\n\ndescribe('a', () => {\n  it('runs', () => {});\n});\n";
    assert_eq!(m("x.test.js", "", o, t).how, How::Conflict);
}

const CMD: &str = "enum Cmd {\n    Status,\n    Log,\n}\n\nfn run(c: Cmd) -> i32 {\n    let x = 1;\n    match c {\n        Cmd::Status => 1,\n        Cmd::Log => 2,\n    }\n}\n";

#[test]
fn variants_and_match_arms_inserted_at_one_spot_on_both_sides_are_both_kept() {
    let o = CMD
        .replace("    Log,\n}", "    Log,\n    Usage,\n}")
        .replace("2,\n    }", "2,\n        Cmd::Usage => 3,\n    }");
    let t = CMD
        .replace("    Log,\n}", "    Log,\n    Search,\n}")
        .replace("2,\n    }", "2,\n        Cmd::Search => 4,\n    }");
    let r = m("x.rs", CMD, &o, &t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert_eq!(
        s(&r),
        "enum Cmd {\n    Status,\n    Log,\n    Usage,\n    Search,\n}\n\nfn run(c: Cmd) -> i32 {\n    let x = 1;\n    match c {\n        Cmd::Status => 1,\n        Cmd::Log => 2,\n        Cmd::Usage => 3,\n        Cmd::Search => 4,\n    }\n}\n"
    );
}

#[test]
fn the_same_key_inserted_on_both_sides_or_statements_stay_a_conflict() {
    // the same match arm, two ways
    let o = CMD.replace("2,\n    }", "2,\n        _ => 3,\n    }");
    let t = CMD.replace("2,\n    }", "2,\n        _ => 4,\n    }");
    let r = m("x.rs", CMD, &o, &t);
    assert_eq!(r.how, How::Partial, "{}", s(&r));
    assert_eq!(r.conflicts, ["fn run"]);
    assert!(s(&r).contains("<<<<<<< ours (fn run)"), "the marker names the declaration: {}", s(&r));
    // statements: their order means something
    let o = CMD.replace("let x = 1;\n", "let x = 1;\n    let y = 2;\n");
    let t = CMD.replace("let x = 1;\n", "let x = 1;\n    let z = 3;\n");
    assert!(!m("x.rs", CMD, &o, &t).clean());
}

#[test]
fn object_keys_inserted_at_one_spot_on_both_sides_are_both_kept() {
    let b = "const routes = {\n  home: '/',\n  about: '/about',\n};\n";
    let o = "const routes = {\n  home: '/',\n  about: '/about',\n  usage: '/usage',\n};\n";
    let t = "const routes = {\n  home: '/',\n  about: '/about',\n  search: '/search',\n};\n";
    let r = m("x.js", b, o, t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert!(s(&r).contains("  usage: '/usage',\n  search: '/search',\n};"));
    // a Python dict whose last entry had no comma: one is put in
    let b = "D = {\n    'a': 1,\n}\n";
    let o = "D = {\n    'a': 1,\n    'b': 2\n}\n";
    let t = "D = {\n    'a': 1,\n    'c': 3\n}\n";
    let r = m("x.py", b, o, t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert_eq!(s(&r), "D = {\n    'a': 1,\n    'b': 2,\n    'c': 3\n}\n");
}

#[test]
fn an_arm_changed_on_one_side_and_arms_added_after_it_on_the_other_merge() {
    // as it happened in spruce: one task changed the Resync arm, another added two arms right after it
    let o = CMD.replace("Cmd::Log => 2,", "Cmd::Log => 20,");
    let t = CMD.replace("Cmd::Log => 2,\n", "Cmd::Log => 2,\n        Cmd::Prune => 5,\n        Cmd::Stats => 6,\n");
    let r = m("x.rs", CMD, &o, &t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert!(s(&r).contains("Cmd::Log => 20,\n        Cmd::Prune => 5,\n        Cmd::Stats => 6,\n    }"), "{}", s(&r));
    // changed differently on both sides: still a conflict
    let t = t.replace("Cmd::Log => 2,", "Cmd::Log => 21,");
    assert!(!m("x.rs", CMD, &o, &t).clean());
}

#[test]
fn additions_on_both_sides_with_the_same_adjustment_stay_a_conflict() {
    // as in luarocks: both add a platform and renumber the ones after it the same way
    let b = "local order = {\n   unix = 1,\n   cygwin = 2,\n   win32 = 3,\n}\n";
    let o = "local order = {\n   unix = 1,\n   cygwin = 2,\n   msys = 3,\n   win32 = 4,\n}\n";
    let t = "local order = {\n   unix = 1,\n   cygwin = 2,\n   haiku = 3,\n   win32 = 4,\n}\n";
    assert!(!m("x.lua", b, o, t).clean());
    // renumbered alike outside the conflict git's line merge leaves (here: after it)
    let b = "local order = {\n   unix = 1,\n   cygwin = 2,\n   -- windows\n   win32 = 3,\n   mingw = 4,\n}\n";
    let o =
        "local order = {\n   unix = 1,\n   cygwin = 2,\n   msys = 3,\n   -- windows\n   win32 = 4,\n   mingw = 5,\n}\n";
    let t = "local order = {\n   unix = 1,\n   cygwin = 2,\n   haiku = 3,\n   -- windows\n   win32 = 4,\n   mingw = 5,\n}\n";
    assert!(!m("x.lua", b, o, t).clean());
}

#[test]
fn conflict_markers_are_read_with_and_without_base() {
    let t = "a\n<<<<<<< ours (fn x)\no\n||||||| base\nb\n=======\nt\n>>>>>>> theirs\nz\n<<<<<<< ours\no2\n=======\nt2\n>>>>>>> theirs\n";
    let h = hunks(t);
    assert_eq!(h.len(), 2);
    assert_eq!((h[0].label.as_str(), &t[h[0].ours.clone()], &t[h[0].theirs.clone()]), ("fn x", "o\n", "t\n"));
    assert_eq!(&t[h[0].base.clone().unwrap()], "b\n");
    assert_eq!(&t[h[0].whole.clone()], "<<<<<<< ours (fn x)\no\n||||||| base\nb\n=======\nt\n>>>>>>> theirs\n");
    assert_eq!((h[1].label.as_str(), &t[h[1].ours.clone()], h[1].base.is_none()), ("", "o2\n", true));
    // the base section is not counted: five lines each
    assert_eq!(marked_lines(t.as_bytes()), 5 + 5);
}

const BODY: &str = "fn merge(name: &str) -> i32 {\n    let a = load(name);\n    let b = check(a);\n    let c = squash(b);\n    report(c)\n}\n\nfn other() -> i32 {\n    1\n}\n";

#[test]
fn a_change_follows_a_declaration_renamed_on_the_other_side() {
    // the changed line is next to the renamed one: git's line merge conflicts
    let o = BODY.replace("fn merge(", "fn merge_task(");
    let t = BODY.replace("let a = load(name);", "let a = load(name, 1);");
    let r = m("x.rs", BODY, &o, &t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert_eq!(s(&r), o.replace("load(name)", "load(name, 1)"));
}

#[test]
fn a_change_follows_a_body_extracted_into_a_new_function_on_the_other_side() {
    // as in spruce: one task turned merge() into a wrapper around a new merge_in(), the other changed merge()'s body
    let o = BODY.replace(
        "fn merge(name: &str) -> i32 {\n    let a",
        "fn merge(name: &str) -> i32 {\n    merge_in(name, false)\n}\n\nfn merge_in(name: &str, dry: bool) -> i32 {\n    let a",
    );
    let t = BODY.replace("let a = load(name);", "let a = load(name, 3);");
    let r = m("x.rs", BODY, &o, &t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert_eq!(s(&r), o.replace("load(name)", "load(name, 3)"));
    // changed alike in both: the moved copy gets a conflict, not two versions
    let t = BODY.replace("let a = load(name);", "let a = load(name, 1);");
    let o2 = o.replace("let a = load(name);", "let a = load(name, 2);");
    let r = m("x.rs", BODY, &o2, &t);
    assert!(!r.clean());
    assert_eq!(side(&s(&r), true).matches("let a = load").count(), 1, "{}", s(&r));
}

#[test]
fn short_declarations_are_not_matched_as_moves() {
    let b = "fn a() -> i32 {\n    1\n}\n";
    let o = "fn b() -> i32 {\n    1\n}\n";
    let t = "fn a() -> i32 {\n    2\n}\n";
    assert!(!m("x.rs", b, o, t).clean());
}

const PKG: &str = "{\n  \"name\": \"app\",\n  \"version\": \"1.0.0\",\n  \"dependencies\": {\n    \"a\": \"^1.0.0\",\n    \"b\": \"^2.0.0\"\n  }\n}\n";

#[test]
fn json_keys_added_on_both_sides_are_both_kept_with_commas_put_right() {
    let o = PKG.replace("\"b\": \"^2.0.0\"\n", "\"b\": \"^2.0.0\",\n    \"c\": \"^3.0.0\"\n");
    let t = PKG.replace("\"b\": \"^2.0.0\"\n", "\"b\": \"^2.0.0\",\n    \"d\": \"^4.0.0\"\n");
    let r = m("package.json", PKG, &o, &t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert_eq!(
        s(&r),
        "{\n  \"name\": \"app\",\n  \"version\": \"1.0.0\",\n  \"dependencies\": {\n    \"a\": \"^1.0.0\",\n    \"b\": \"^2.0.0\",\n    \"c\": \"^3.0.0\",\n    \"d\": \"^4.0.0\"\n  }\n}\n"
    );
    // a key added after the last on one side, the version bumped on the other
    let t = PKG.replace("1.0.0", "1.1.0").replace("  }\n}", "  },\n  \"private\": true\n}");
    let r = m("package.json", PKG, &o, &t);
    assert!(r.clean(), "{:?}\n{}", r.note, s(&r));
    assert!(
        s(&r).contains("\"version\": \"1.1.0\"") && s(&r).contains("\"c\": \"^3.0.0\"\n  },\n  \"private\": true\n}")
    );
}

#[test]
fn json_values_changed_differently_conflict_only_there() {
    let o = PKG
        .replace("\"1.0.0\"", "\"1.1.0\"")
        .replace("\"b\": \"^2.0.0\"\n", "\"b\": \"^2.0.0\",\n    \"c\": \"^3.0.0\"\n");
    let t = PKG
        .replace("\"1.0.0\"", "\"2.0.0\"")
        .replace("\"b\": \"^2.0.0\"\n", "\"b\": \"^2.0.0\",\n    \"d\": \"^4.0.0\"\n");
    let r = m("package.json", PKG, &o, &t);
    assert_eq!(r.how, How::Partial, "{:?}\n{}", r.note, s(&r));
    assert_eq!(r.conflicts, ["\"version\""], "{}", s(&r));
    assert!(s(&r).contains("\"c\": \"^3.0.0\",\n    \"d\": \"^4.0.0\""), "{}", s(&r));
}

#[test]
fn toml_tables_merge_key_by_key() {
    let b = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n\n[dev-dependencies]\ntempfile = \"3\"\n";
    let o = b.replace("serde = \"1\"\n", "serde = \"1\"\nregex = \"1\"\n");
    let t = b.replace("serde = \"1\"\n", "serde = \"1\"\nanyhow = \"1\"\n").replace("0.1.0", "0.2.0");
    let r = m("Cargo.toml", b, &o, &t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert_eq!(
        s(&r),
        "[package]\nname = \"app\"\nversion = \"0.2.0\"\n\n[dependencies]\nserde = \"1\"\nregex = \"1\"\nanyhow = \"1\"\n\n[dev-dependencies]\ntempfile = \"3\"\n"
    );
    // a table added on each side at the end
    let o = format!("{b}\n[features]\nfast = []\n");
    let t = format!("{b}\n[profile.release]\nlto = true\n");
    let r = m("Cargo.toml", b, &o, &t);
    assert_eq!(r.how, How::Structural, "{:?}\n{}", r.note, s(&r));
    assert!(s(&r).ends_with("[features]\nfast = []\n\n[profile.release]\nlto = true\n"), "{}", s(&r));
}

#[test]
fn a_json_key_deleted_on_one_side_and_changed_on_the_other_is_a_conflict_there() {
    // ours drops the last dependency (b's comma goes), theirs bumps it: settling either way needs a comma fixed
    let o = PKG.replace("    \"a\": \"^1.0.0\",\n    \"b\": \"^2.0.0\"\n", "    \"a\": \"^1.0.0\"\n");
    let t = PKG.replace("\"^2.0.0\"", "\"^2.1.0\"");
    let r = m("package.json", PKG, &o, &t);
    assert_eq!(r.how, How::Partial, "{:?}\n{}", r.note, s(&r));
    assert_eq!(r.conflicts, ["\"b\" (deleted by ours)"], "{}", s(&r));
    assert_eq!(json_commas_text("{\n  \"a\": 1,\n}\n"), "{\n  \"a\": 1\n}\n");
    assert_eq!(json_commas_text("{\n  \"a\": 1\n  \"b\": {\n  }\n}\n"), "{\n  \"a\": 1,\n  \"b\": {\n  }\n}\n");
}

/// `reparse` (an incremental parse from the tree of another version) gives the tree a fresh parse gives, on every
/// fixture of every language: each version from each other one, and the merged result from each side.
#[test]
fn an_incremental_parse_is_a_fresh_parse_on_the_corpus() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut checked = 0;
    for d in std::fs::read_dir(&root).unwrap() {
        let dir = d.unwrap().path();
        if dir.ends_with("langs1") || dir.ends_with("langs2") {
            continue; // recorded merges: `tests/langs1_replay.rs`, `tests/langs2_replay.rs`
        }
        let mut texts = vec![];
        let mut ext = String::new();
        for f in std::fs::read_dir(&dir).unwrap() {
            let p = f.unwrap().path();
            ext = p.extension().unwrap().to_string_lossy().into_owned();
            texts.push(std::fs::read_to_string(&p).unwrap());
        }
        let lang = Lang::of(&format!("x.{ext}")).unwrap();
        let mut parser = Parser::new();
        parser.set_language(&lang.grammar().unwrap()).unwrap();
        for a in &texts {
            let ta = parser.parse(a, None).unwrap();
            for b in &texts {
                let fresh = parser.parse(b, None).unwrap();
                let inc = reparse(&mut parser, a, &ta, b).unwrap();
                assert_eq!(inc.root_node().to_sexp(), fresh.root_node().to_sexp(), "{}", dir.display());
                assert_eq!(errors(&inc), errors(&fresh), "{}", dir.display());
                checked += 1;
            }
        }
    }
    assert!(checked >= 9 * 16, "{checked}");
}

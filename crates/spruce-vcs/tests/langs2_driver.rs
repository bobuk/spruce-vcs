//! The structural merge driver end to end for the languages of `docs/langs2-report.md`, as `langs1_driver.rs` has it
//! for those before them; and YAML and SQL, which stay with git's line merge. That the driver knows each file pattern
//! is `the_driver_recognizes_the_languages_of_its_features` there, for all languages.

mod common;
#[path = "support/languages.rs"]
#[allow(dead_code)] // each language's test is there with its feature only
mod languages;
use common::*;
#[allow(unused_imports)]
use languages::{Case, whole_way};

#[cfg(feature = "scala")]
#[test]
fn scala() {
    whole_way(Case {
        file: "Cart.scala",
        patterns: &["*.scala", "*.sbt"],
        base: "object Cart {\n  def f(a: Int): Int = {\n    a\n  }\n\n  def f(a: String): Int = {\n    0\n  }\n\n  def keep(): Int = 9\n}\n",
        line: "    a\n",
        ours: "    a + 1\n",
        theirs: "    a + 2\n",
        label: "def f(Int)",
        one: "  def one(): Int = 1\n",
        two: "  def two(): Int = 2\n",
        merged: None,
    });
}

/// Dart has no overloads.
#[cfg(feature = "dart")]
#[test]
fn dart() {
    whole_way(Case {
        file: "cart.dart",
        patterns: &["*.dart"],
        base: "class Cart {\n  int f(int a) {\n    return a;\n  }\n\n  int keep() {\n    return 9;\n  }\n}\n",
        line: "return a;",
        ours: "return a + 1;",
        theirs: "return a + 2;",
        label: "method f",
        one: "  int one() {\n    return 1;\n  }\n",
        two: "  int two() {\n    return 2;\n  }\n",
        merged: None,
    });
}

/// Functions of one name and another number of parameters are different ones.
#[cfg(feature = "elixir")]
#[test]
fn elixir() {
    whole_way(Case {
        file: "cart.ex",
        patterns: &["*.ex", "*.exs"],
        base: "defmodule Cart do\n  def f(a) do\n    a\n  end\n\n  def f(a, b) do\n    a - b\n  end\n\n  def keep do\n    9\n  end\nend\n",
        line: "    a\n",
        ours: "    a + 1\n",
        theirs: "    a + 2\n",
        label: "def f/1",
        one: "  def one do\n    1\n  end\n",
        two: "  def two do\n    2\n  end\n",
        merged: None,
    });
}

#[cfg(feature = "zig")]
#[test]
fn zig() {
    whole_way(Case {
        file: "cart.zig",
        patterns: &["*.zig"],
        base: "const Cart = struct {\n    fn f(a: u8) u8 {\n        return a;\n    }\n\n    fn keep() u8 {\n        return 9;\n    }\n};\n",
        line: "return a;",
        ours: "return a + 1;",
        theirs: "return a + 2;",
        label: "fn f",
        one: "    fn one() u8 {\n        return 1;\n    }\n",
        two: "    fn two() u8 {\n        return 2;\n    }\n",
        merged: None,
    });
}

#[cfg(feature = "bash")]
#[test]
fn bash() {
    whole_way(Case {
        file: "cart.sh",
        patterns: &["*.sh", "*.bash"],
        base: "#!/usr/bin/env bash\n\nf() {\n  echo a\n}\n\nkeep() {\n  echo keep it\n}\n\nf\n",
        line: "echo a\n",
        ours: "echo a1\n",
        theirs: "echo a2\n",
        label: "function f",
        one: "one() {\n  echo 1\n}\n",
        two: "two() {\n  echo 2\n}\n",
        merged: None,
    });
}

/// Two new sections at one place have no order: here one is new and one is changed.
#[cfg(feature = "markdown")]
#[test]
fn markdown() {
    whole_way(Case {
        file: "cart.md",
        patterns: &["*.md", "*.markdown"],
        base: "# Cart\n\n## f\n\nText a.\n\n## keep\n\nLast.\n",
        line: "Text a.",
        ours: "Text a, ours.",
        theirs: "Text a, theirs.",
        label: "the start of ## f",
        one: "## one\n\n1.\n",
        two: "## two\n\n2.\n",
        merged: Some([
            "# Cart\n\n## f\n\nText a.\n\n## one\n\n1.\n\n## keep\n\nLast one.\n",
            "# Cart\n\n## f\n\nText a.\n\n## keep\n\nLast.\n\n## two\n\n2.\n",
            "# Cart\n\n## f\n\nText a.\n\n## one\n\n1.\n\n## keep\n\nLast one.\n\n## two\n\n2.\n",
        ]),
    });
}

#[cfg(feature = "hcl")]
#[test]
fn hcl() {
    whole_way(Case {
        file: "cart.tf",
        patterns: &["*.tf", "*.tfvars", "*.hcl"],
        base: "resource \"a\" \"f\" {\n  size = 1\n}\n\nresource \"a\" \"keep\" {\n  size = 9\n}\n",
        line: "size = 1\n",
        ours: "size = 2\n",
        theirs: "size = 3\n",
        label: "attribute size",
        one: "resource \"a\" \"one\" {\n  size = 4\n}\n",
        two: "resource \"a\" \"two\" {\n  size = 5\n}\n",
        merged: None,
    });
}

#[cfg(feature = "haskell")]
#[test]
fn haskell() {
    whole_way(Case {
        file: "Cart.hs",
        patterns: &["*.hs"],
        base: "module Cart where\n\nf :: Int -> Int\nf a = a\n\nkeep :: Int\nkeep = 9\n",
        line: "f a = a\n",
        ours: "f a = a + 1\n",
        theirs: "f a = a + 2\n",
        label: "function f",
        one: "one :: Int\none = 1\n",
        two: "two :: Int\ntwo = 2\n",
        merged: None,
    });
}

#[cfg(feature = "r")]
#[test]
fn r() {
    whole_way(Case {
        file: "cart.R",
        patterns: &["*.R", "*.r"],
        base: "f <- function(a) {\n  a\n}\n\nkeep <- function() {\n  9\n}\n",
        line: "  a\n",
        ours: "  a + 1\n",
        theirs: "  a + 2\n",
        label: "function f",
        one: "one <- function() {\n  1\n}\n",
        two: "two <- function() {\n  2\n}\n",
        merged: None,
    });
}

/// A migration or a YAML list both sides add to: git merges these files itself, and the driver called for one all the
/// same leaves what git's line merge leaves.
#[test]
fn yaml_and_sql_stay_with_the_line_merge() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let dir = env.root.join("app");
    let p = |n: &str| env.root.join(n).to_string_lossy().into_owned();
    for (file, base, one, two) in [
        ("ci.yml", "steps:\n  - run: a\n", "steps:\n  - run: a\n  - run: one\n", "steps:\n  - run: a\n  - run: two\n"),
        ("app.yaml", "a: 1\n", "a: 1\none: 1\n", "a: 1\ntwo: 2\n"),
        (
            "db/migrations/0001_cart.sql",
            "CREATE TABLE cart (id int);\n",
            "CREATE TABLE cart (id int);\nALTER TABLE cart ADD one int;\n",
            "CREATE TABLE cart (id int);\nALTER TABLE cart ADD two int;\n",
        ),
    ] {
        assert_eq!(env.git(&dir, &["check-attr", "merge", file]), format!("{file}: merge: unspecified"));
        for (f, text) in [("O", base), ("A", one), ("B", two)] {
            std::fs::write(p(f), text).unwrap();
        }
        let args =
            ["merge-file", "--diff3", "-p", "-L", "ours", "-L", "base", "-L", "theirs", &p("A"), &p("O"), &p("B")];
        let line = env.cmd("git", &env.root, &args).output().unwrap();
        assert_eq!(line.status.code(), Some(1), "{file}: the line merge conflicts");
        let args = ["merge-driver", "code", &p("O"), &p("A"), &p("B"), file];
        let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &env.root, &args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{file}");
        assert_eq!(std::fs::read(p("A")).unwrap(), line.stdout, "{file}");
    }
}

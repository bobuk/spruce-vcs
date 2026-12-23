//! The structural merge driver end to end for Java, Kotlin, Swift, C, C++, C# and PHP: `spruce init` installs it,
//! parallel tasks merge by declarations, a conflict carries the name of its declaration through the markers to
//! `spruce conflict explain`, and the hook warns of it while the agent is still editing.

// each language's test is there with its feature only
#![cfg_attr(
    not(any(
        feature = "java",
        feature = "kotlin",
        feature = "swift",
        feature = "c",
        feature = "cpp",
        feature = "csharp",
        feature = "php"
    )),
    allow(dead_code)
)]

mod common;
#[path = "support/languages.rs"]
mod languages;
#[path = "../../spruce-vcs-merge/tests/support/samples.rs"]
mod samples;
use common::*;
use languages::{Case, whole_way};
use std::path::PathBuf;

#[cfg(feature = "java")]
#[test]
fn java() {
    whole_way(Case {
        file: "Cart.java",
        patterns: &["*.java"],
        base: "class Cart {\n    int f(int a) {\n        return a;\n    }\n\n    int f(String a) {\n        return 0;\n    }\n\n    int keep() {\n        return 9;\n    }\n}\n",
        line: "return a;",
        ours: "return a + 1;",
        theirs: "return a + 2;",
        label: "method f(int)",
        one: "    int one() {\n        return 1;\n    }\n",
        two: "    int two() {\n        return 2;\n    }\n",
        merged: None,
    });
}

#[cfg(feature = "kotlin")]
#[test]
fn kotlin() {
    whole_way(Case {
        file: "cart.kt",
        patterns: &["*.kt", "*.kts"],
        base: "fun f(a: Int): Int {\n    return a\n}\n\nfun f(a: String): Int {\n    return 0\n}\n\nfun keep(): Int {\n    return 9\n}\n",
        line: "return a\n",
        ours: "return a + 1\n",
        theirs: "return a + 2\n",
        label: "fun f(Int)",
        one: "fun one(): Int {\n    return 1\n}\n",
        two: "fun two(): Int {\n    return 2\n}\n",
        merged: None,
    });
}

#[cfg(feature = "swift")]
#[test]
fn swift() {
    whole_way(Case {
        file: "Cart.swift",
        patterns: &["*.swift"],
        base: "func f(_ a: Int) -> Int {\n    return a\n}\n\nfunc f(at a: Int) -> Int {\n    return 0\n}\n\nfunc keep() -> Int {\n    return 9\n}\n",
        line: "return a\n",
        ours: "return a + 1\n",
        theirs: "return a + 2\n",
        label: "func f(_:Int)->Int",
        one: "func one() -> Int {\n    return 1\n}\n",
        two: "func two() -> Int {\n    return 2\n}\n",
        merged: None,
    });
}

/// C has no overloads.
#[cfg(feature = "c")]
#[test]
fn c() {
    whole_way(Case {
        file: "cart.c",
        patterns: &["*.c", "*.h"],
        base: "int f(int a)\n{\n    return a;\n}\n\nint g(int a)\n{\n    return 0;\n}\n\nint keep(void)\n{\n    return 9;\n}\n",
        line: "return a;",
        ours: "return a + 1;",
        theirs: "return a + 2;",
        label: "function f",
        one: "int one(void)\n{\n    return 1;\n}\n",
        two: "int two(void)\n{\n    return 2;\n}\n",
        merged: None,
    });
}

#[cfg(feature = "cpp")]
#[test]
fn cpp() {
    whole_way(Case {
        file: "cart.cpp",
        patterns: &["*.cc", "*.cpp", "*.cxx", "*.hpp", "*.hh", "*.hxx", "*.h"],
        base: "int f(int a) {\n    return a;\n}\n\nint f(double a) {\n    return 0;\n}\n\nint keep() {\n    return 9;\n}\n",
        line: "return a;",
        ours: "return a + 1;",
        theirs: "return a + 2;",
        label: "function f(int)",
        one: "int one() {\n    return 1;\n}\n",
        two: "int two() {\n    return 2;\n}\n",
        merged: None,
    });
}

#[cfg(feature = "csharp")]
#[test]
fn csharp() {
    whole_way(Case {
        file: "Cart.cs",
        patterns: &["*.cs"],
        base: "class Cart\n{\n    int F(int a)\n    {\n        return a;\n    }\n\n    int F(string a)\n    {\n        return 0;\n    }\n\n    int keep()\n    {\n        return 9;\n    }\n}\n",
        line: "return a;",
        ours: "return a + 1;",
        theirs: "return a + 2;",
        label: "method F(int)",
        one: "    int one()\n    {\n        return 1;\n    }\n",
        two: "    int two()\n    {\n        return 2;\n    }\n",
        merged: None,
    });
}

/// PHP has no overloads.
#[cfg(feature = "php")]
#[test]
fn php() {
    whole_way(Case {
        file: "cart.php",
        patterns: &["*.php"],
        base: "<?php\n\nclass Cart\n{\n    function f($a)\n    {\n        return $a;\n    }\n\n    function keep()\n    {\n        return 9;\n    }\n}\n",
        line: "return $a;",
        ours: "return $a + 1;",
        theirs: "return $a + 2;",
        label: "method f",
        one: "    function one()\n    {\n        return 1;\n    }\n",
        two: "    function two()\n    {\n        return 2;\n    }\n",
        merged: None,
    });
}

/// The patterns of the new languages take no lock file away: git still gives each to the lock driver, or to the code
/// driver that hands it over (`package-lock.json`, by `*.json`).
#[test]
fn lock_files_stay_with_the_lock_driver() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let dir = env.root.join("app");
    let of = |file: &str| env.git(&dir, &["check-attr", "merge", file]).rsplit(' ').next().unwrap().to_string();
    for lock in spruce_vcs_core::lockmerge::LOCK_FILES {
        let want = match lock.ends_with(".json") {
            true => "spruce-code",
            false => "spruce-lock",
        };
        assert_eq!(of(lock), want, "{lock}");
        assert!(spruce_vcs_core::lockmerge::is_lock_file(lock), "{lock}");
    }

    // the driver called for package-lock.json is the lock driver, whatever is in it: no merge by declarations. No
    // package.json here, so it can only leave the file to a person
    let input = env.root.join("in");
    std::fs::create_dir_all(&input).unwrap();
    let p = |n: &str| input.join(n).to_string_lossy().into_owned();
    let write = || {
        std::fs::write(p("O"), "{\n  \"a\": 1\n}\n").unwrap();
        std::fs::write(p("A"), "{\n  \"a\": 1,\n  \"b\": 2\n}\n").unwrap();
        std::fs::write(p("B"), "{\n  \"a\": 1,\n  \"c\": 3\n}\n").unwrap();
    };
    let run = |driver: &str, path: &str| {
        write();
        let args = ["merge-driver", driver, &p("O"), &p("A"), &p("B"), path];
        let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &args).env("PATH", no_tools(&env)).output().unwrap();
        (out.status.code(), std::fs::read(p("A")).unwrap(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (code, lock) = (run("code", "package-lock.json"), run("lock", "package-lock.json"));
    assert_eq!(code, lock);
    assert!(!code.2.contains("declarations"), "{}", code.2);
    if cfg!(feature = "json") {
        let other = run("code", "data.json");
        assert_eq!(other.0, Some(0), "{}", other.2);
        assert!(other.2.contains("merged by declarations"), "{}", other.2);
    }
}

/// A `PATH` with git and no package manager.
fn no_tools(env: &Env) -> PathBuf {
    let bin = env.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|g| g.is_file())
        .expect("git is installed");
    let link = bin.join("git");
    if !link.exists() {
        std::os::unix::fs::symlink(git, link).unwrap();
    }
    bin
}

/// `spruce merge-driver code` merges by declarations what the features of this build cover, and leaves the rest as
/// git's line merge does; `scripts/langs1_features.sh` runs this test in builds with other features.
#[test]
fn the_driver_recognizes_the_languages_of_its_features() {
    let features = features_of_this_build!();
    let env = Env::new();
    let p = |n: &str| env.root.join(n).to_string_lossy().into_owned();
    for s in samples::SAMPLES {
        let write = || {
            for (file, text) in [("O", s.base()), ("A", s.side("one")), ("B", s.side("two"))] {
                std::fs::write(p(file), text).unwrap();
            }
        };
        write();
        let args =
            ["merge-file", "--diff3", "-p", "-L", "ours", "-L", "base", "-L", "theirs", &p("A"), &p("O"), &p("B")];
        let line = env.cmd("git", &env.root, &args).output().unwrap();
        assert_eq!(line.status.code(), Some(1), "{}: the line merge conflicts", s.path);
        let args = ["merge-driver", "code", &p("O"), &p("A"), &p("B"), s.path];
        let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &env.root, &args).output().unwrap();
        let (text, said) = (std::fs::read(p("A")).unwrap(), String::from_utf8_lossy(&out.stderr).into_owned());
        if samples::known(s, &features) {
            assert_eq!(String::from_utf8_lossy(&text), s.merged(), "{}: {said}", s.path);
            assert_eq!(out.status.code(), Some(0), "{}: {said}", s.path);
            assert!(said.contains("merged by declarations (structural)"), "{}: {said}", s.path);
        } else {
            assert_eq!(text, line.stdout, "{}: {said}", s.path);
            assert_eq!(out.status.code(), Some(1), "{}: {said}", s.path);
        }
    }
}

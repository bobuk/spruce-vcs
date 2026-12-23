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
#[path = "../../spruce-vcs-merge/tests/support/samples.rs"]
mod samples;
use common::*;
use std::path::{Path, PathBuf};

/// One language: a file with a declaration `f` both sides change, another of the same name where the language has
/// overloads, and `keep` below them.
struct Case {
    file: &'static str,
    patterns: &'static [&'static str],
    base: &'static str,
    /// The line of `f` that both sides change, and what each makes of it.
    line: &'static str,
    ours: &'static str,
    theirs: &'static str,
    /// The declaration as the merge names it.
    label: &'static str,
    /// New declarations, one per task, put in front of `keep`.
    one: &'static str,
    two: &'static str,
}

/// `text` with a new declaration and a blank line in front of `keep`.
fn before_keep(text: &str, add: &str) -> String {
    let at = text.find("keep").unwrap();
    let at = text[..at].rfind('\n').unwrap() + 1;
    format!("{}{add}\n{}", &text[..at], &text[at..])
}

fn write(dir: &Path, c: &Case, text: &str) {
    std::fs::write(dir.join(c.file), text).unwrap();
}

/// A repository with the base text of the case on `main`.
fn project(env: &Env, c: &Case) -> PathBuf {
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "base", "base"]);
    write(&dir, c, c.base);
    env.ok(&dir, &["finish", "--desc", "Base"]);
    env.ok(&dir, &["merge", "base"]);
    dir
}

/// A task that writes `text`, finished and pushed.
fn task(env: &Env, dir: &Path, c: &Case, name: &str, desc: &str, text: &str) {
    env.ok(dir, &["switch", "--detach"]);
    env.ok(dir, &["start", "--name", name, name]);
    write(dir, c, text);
    env.ok(dir, &["finish", "--desc", desc]);
    env.ok(dir, &["switch", "--detach"]);
}

/// The hook of an agent that just edited the file.
fn edited(env: &Env, dir: &Path, c: &Case) -> Value {
    let payload = json!({ "hook_event_name": "PostToolUse", "session_id": "s1", "cwd": dir, "tool_name": "Edit",
        "tool_input": { "file_path": dir.join(c.file) }, "tool_response": {} });
    let (code, out) = env.spruce_in(dir, &["agent", "hook", "claude"], Some(&payload.to_string()));
    assert_eq!(code, 0, "{out:#}");
    out
}

/// The driver is in the git config, and `.gitattributes` gives it every file of the language.
fn installed(env: &Env, dir: &Path, c: &Case) {
    let attrs = std::fs::read_to_string(dir.join(".gitattributes")).unwrap();
    for p in c.patterns {
        assert_eq!(attrs.lines().filter(|l| *l == format!("{p} merge=spruce-code")).count(), 1, "{p}: {attrs}");
        let file = p.replace('*', "src/some");
        assert_eq!(
            env.git(dir, &["check-attr", "merge", &file]),
            format!("{file}: merge: spruce-code"),
            "git gives {file} to the driver"
        );
    }
    let driver = env.git(dir, &["config", "merge.spruce-code.driver"]);
    assert!(driver.ends_with("merge-driver code %O %A %B %P"), "{driver}");
}

/// Two tasks that each add a declaration at one place land without a conflict.
fn additions_merge(env: &Env, dir: &Path, c: &Case) {
    task(env, dir, c, "one", "One", &before_keep(c.base, c.one));
    task(env, dir, c, "two", "Two", &before_keep(c.base, c.two));
    let plain = ["-c", "merge.spruce-code.driver=false", "merge-tree", "--write-tree", "origin/one", "origin/two"];
    let plain = env.cmd("git", dir, &plain).output().unwrap();
    assert_eq!(plain.status.code(), Some(1), "a line merge conflicts");

    env.ok(dir, &["merge", "one"]);
    let v = env.ok(dir, &["merge", "two"]);
    assert_eq!(v["structural"], json!([c.file]), "{v:#}");
    let want = before_keep(&before_keep(c.base, c.one), c.two);
    assert_eq!(env.git(dir, &["show", &format!("origin/main:{}", c.file)]), want.trim_end());
    assert_eq!(env.ok(dir, &["verify"])["violations"], 0);
}

/// Both sides change one line of `f`: the warning, the markers and the explanation name that declaration.
fn a_conflict_names_its_declaration(env: &Env, dir: &Path, c: &Case) {
    // `Env::git` cuts the last newline
    let main = env.git(dir, &["show", &format!("origin/main:{}", c.file)]) + "\n";
    assert_eq!(main.matches(c.line).count(), 1, "{main}");
    task(env, dir, c, "theirs", "Change f\n\nThe other way.", &main.replace(c.line, c.theirs));

    env.ok(dir, &["start", "--name", "ours", "ours"]);
    // another place of the file: nothing to warn of
    write(dir, c, &before_keep(&main, &c.one.replace("one", "three")));
    assert_eq!(edited(env, dir, c), Value::Null);
    write(dir, c, &main.replace(c.line, c.ours));
    let out = edited(env, dir, c);
    let note = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default();
    assert!(note.contains("task `theirs`") && note.contains(c.file) && note.contains(c.label), "{out:#}");
    env.ok(dir, &["finish", "--desc", "Change f here"]);
    env.ok(dir, &["switch", "--detach"]);

    env.ok(dir, &["merge", "theirs"]);
    env.ok(dir, &["switch", "ours"]);
    let v = env.ok(dir, &["pull"]);
    let paths: Vec<&str> = v["conflicts"].as_array().unwrap().iter().filter_map(|c| c["path"].as_str()).collect();
    assert_eq!(paths, [c.file], "{v:#}");

    let text = std::fs::read_to_string(dir.join(c.file)).unwrap();
    let starts: Vec<&str> = text.lines().filter(|l| l.starts_with("<<<<<<<")).collect();
    assert_eq!(starts.len(), 1, "{text}");
    assert!(starts[0].ends_with(&format!("({})", c.label)), "{text}");
    // everything around the markers is the merged file
    let (from, to) = (text.find("<<<<<<<").unwrap(), text.find(">>>>>>>").unwrap());
    let to = to + text[to..].find('\n').unwrap() + 1;
    let line = main.lines().find(|l| l.contains(c.line.trim_end())).unwrap();
    assert_eq!(format!("{}{line}\n{}", &text[..from], &text[to..]), main, "{text}");

    let x = env.ok(dir, &["conflict", "explain"]);
    assert_eq!(x["files"].as_array().unwrap().len(), 1, "{x:#}");
    assert_eq!(x["files"][0]["path"], c.file, "{x:#}");
    let hunks = x["files"][0]["hunks"].as_array().unwrap();
    assert_eq!(hunks.len(), 1, "{x:#}");
    let h = &hunks[0];
    assert_eq!(h["in"], c.label, "{x:#}");
    for (side, line, task) in [("ours", c.ours, "ours"), ("theirs", c.theirs, "theirs")] {
        assert!(h[side]["text"].as_str().unwrap().contains(line.trim_end()), "{x:#}");
        assert_eq!(h[side]["task"], task, "{x:#}");
        assert!(h[side]["line"].is_u64(), "{x:#}");
    }
    assert_eq!(h["theirs"]["about"], "Change f", "{x:#}");
    let said = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &["conflict", "explain"]).output().unwrap();
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    assert!(said.contains(c.label), "{said}");
}

fn whole_way(c: Case) {
    let env = Env::new();
    let dir = project(&env, &c);
    installed(&env, &dir, &c);
    additions_merge(&env, &dir, &c);
    a_conflict_names_its_declaration(&env, &dir, &c);
}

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

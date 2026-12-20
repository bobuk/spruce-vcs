//! The snapshot taken in process (`snapshot.rs`) is the tree git gives (`git add -A --sparse` + `write-tree` on
//! the private index, `journal::force_git_reads(true)`), for each state of a worktree. Two repositories get the
//! same files and the same steps, one in process and one through git; after every step their snapshot trees must
//! be equal, and the step in process must have started no git process (else it went to git and proves nothing).

use serde_json::json;
use spruce_vcs_core::journal::force_git_reads;
use spruce_vcs_core::{Identity, Main, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;

// no fsmonitor daemon for test repositories
const ENV: [(&str, &str); 5] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(ENV)
        .env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Two repositories with the same files: `fast` steps in process, `slow` through git.
struct Pair {
    fast: PathBuf,
    slow: PathBuf,
    /// `XDG_CONFIG_HOME` of the steps (its `git/ignore` is the default `core.excludesFile`).
    xdg: PathBuf,
    trace: PathBuf,
    steps: usize,
}

fn write(dir: &Path, path: &str, text: &str) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

impl Pair {
    /// Both repositories with `files` committed on `main`.
    fn new(tmp: &Path, files: &[(&str, &str)]) -> Pair {
        let xdg = tmp.join("xdg");
        std::fs::create_dir_all(xdg.join("git")).unwrap();
        let mut dirs = vec![];
        for name in ["fast", "slow"] {
            let dir = tmp.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            git(&dir, &["init", "-q", "-b", "main"]);
            for (p, t) in files {
                write(&dir, p, t);
            }
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-q", "--allow-empty", "-m", "start"]);
            dirs.push(dir);
        }
        let slow = dirs.pop().unwrap();
        let fast = dirs.pop().unwrap();
        Pair { fast, slow, xdg, trace: tmp.join("trace.json"), steps: 0 }
    }

    fn opts(&self) -> Options {
        let mut git_env: Vec<(String, String)> = ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        git_env.push(("XDG_CONFIG_HOME".into(), self.xdg.to_string_lossy().into()));
        git_env.push(("GIT_TRACE2_EVENT".into(), self.trace.to_string_lossy().into()));
        Options {
            identity: Some(Identity { name: "Runner".into(), email: "runner@example.com".into(), signing_key: None }),
            main: Some(Main::Local("main".into())),
            git_env,
            ..Options::default()
        }
    }

    /// The same change in both worktrees.
    fn apply(&self, f: impl Fn(&Path)) {
        f(&self.fast);
        f(&self.slow);
    }

    /// A step with a snapshot (minus `exclude`) in each; the two trees must be equal, and the one in process
    /// must have started no git process. Returns the tree.
    fn step(&mut self, exclude: &[&str]) -> String {
        self.step_as(exclude, false)
    }

    /// [`Pair::step`]; `via_git`: the step in process must have gone to git instead.
    fn step_as(&mut self, exclude: &[&str], via_git: bool) -> String {
        self.steps += 1;
        let step = |dir: &Path| Step {
            session: "s".into(),
            kind: "tool".into(),
            summary: format!("step {}", self.steps),
            data: json!({}),
            worktree: Some(dir.to_path_buf()),
            exclude: exclude.iter().map(|e| e.to_string()).collect(),
            ..Step::default()
        };
        let repo = Repo::open(&self.fast, self.opts()).unwrap();
        let before = std::fs::read_to_string(&self.trace).unwrap_or_default().len();
        let fast = repo.journal_record(step(&self.fast)).unwrap();
        let text = std::fs::read_to_string(&self.trace).unwrap_or_default();
        let started: Vec<&str> = text[before..].lines().filter(|l| l.contains(r#""event":"start""#)).collect();
        if via_git {
            assert!(!started.is_empty(), "step {} did not go to git", self.steps);
        } else {
            assert!(started.is_empty(), "step {} went to git: {started:?}", self.steps);
        }
        force_git_reads(true);
        let repo = Repo::open(&self.slow, self.opts()).unwrap();
        let slow = repo.journal_record(step(&self.slow));
        force_git_reads(false);
        let slow = slow.unwrap();
        let (f, s) = (fast.tree.unwrap(), slow.tree.unwrap());
        assert_eq!(
            f,
            s,
            "step {}: in process\n{}\nthrough git\n{}",
            self.steps,
            git(&self.fast, &["ls-tree", "-r", &f]),
            git(&self.slow, &["ls-tree", "-r", &s])
        );
        f
    }

    /// The files of a tree, with modes.
    fn files(&self, tree: &str) -> String {
        git(&self.fast, &["ls-tree", "-r", "--format=%(objectmode) %(path)", tree])
    }
}

#[test]
fn nested_ignores_with_negation_globstar_and_classes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Pair::new(tmp.path(), &[("README", "r\n")]);
    p.apply(|d| {
        write(d, ".gitignore", "*.log\n!keep.log\nbuild/\n/top.txt\n**/gen/**\ntmp[0-9]\n# c\n\\#hash\n");
        write(d, "a/.gitignore", "!*.log\n*.o\nsub/**/x.txt\n[[:digit:]]*.md\n");
        write(d, "a/b/.gitignore", "*.o\n!important.o\n");
        for f in [
            "x.log",
            "keep.log",
            "top.txt",
            "c/top.txt",
            "build/out",
            "c/build/out",
            "gen/a",
            "c/gen/b/c",
            "tmp1",
            "tmpx",
            "#hash",
            "a/y.log",
            "a/z.o",
            "a/sub/q/r/x.txt",
            "a/sub/x.txt",
            "a/1.md",
            "a/readme.md",
            "a/b/important.o",
            "a/b/other.o",
        ] {
            write(d, f, f);
        }
    });
    let t = p.step(&[]);
    let files = p.files(&t);
    for f in ["keep.log", "c/top.txt", "tmpx", "a/y.log", "a/readme.md", "a/b/important.o"] {
        assert!(files.lines().any(|l| l.ends_with(&format!(" {f}"))), "{f} missing:\n{files}");
    }
    for f in ["x.log", "top.txt", "build/out", "gen/a", "tmp1", "#hash", "a/z.o", "a/sub/q/r/x.txt", "a/1.md"] {
        assert!(!files.lines().any(|l| l.ends_with(&format!(" {f}"))), "{f} snapshotted:\n{files}");
    }
    // a pattern changed in a nested file, a negation removed
    p.apply(|d| write(d, "a/b/.gitignore", "*.o\n"));
    p.step(&[]);
}

/// Each of `yes` is in the snapshot `files` (`ls-tree` lines), none of `no` is.
fn assert_in_out(files: &str, yes: &[&str], no: &[&str]) {
    let has = |f: &str| files.lines().any(|l| l.split_once(' ').is_some_and(|(_, p)| p == f));
    for f in yes {
        assert!(has(f), "{f:?} missing:\n{files}");
    }
    for f in no {
        assert!(!has(f), "{f:?} snapshotted:\n{files}");
    }
}

#[test]
fn gitignore_patterns_parsed_by_gix_ignore_match_git() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Pair::new(tmp.path(), &[("README", "r\n")]);
    p.apply(|d| {
        write(
            d,
            ".gitignore",
            concat!(
                // `!` and a folder: a file below an ignored folder does not come back
                "dir/\n!dir/keep\n*.bak\n!keep.bak\n",
                // `**` at the start, in the middle and at the end
                "**/logs\nmid/**/z.txt\ncache/**\n",
                // a slash in the middle, no stars: anchored to this folder
                "doc/x.txt\n",
                // a folder pattern against a file of the same name
                "name/\n",
                // escapes; unescaped trailing spaces go, an escaped one stays
                "\\#hash\n\\!bang\nsp\\ \ntrail   \n",
                // overridden below
                "*.dat\n",
                "$houdini\n",
                // the cases of the removed unit test `ignore_lines_are_parsed_as_git_does`
                "# c\n*.log  \nbuild/\n!keep.log\n/root.txt\r\n\n",
            ),
        );
        write(d, "nested/.gitignore", "!*.dat\n");
        write(d, "sub/.gitignore", "doc/x.txt\n");
        write(d, "src/.gitignore", "/x\nd/*.c\n");
        write(d, "crlf/.gitignore", "\u{feff}*.tmp\r\nbare\r\n# c\r\n");
        for f in [
            "dir/keep",
            "dir/other",
            "a.bak",
            "keep.bak",
            "logs/a",
            "x/y/logs/b",
            "mid/z.txt",
            "mid/a/b/z.txt",
            "mid/z.txt.no",
            "cache/a/b",
            "cache",
            "doc/x.txt",
            "a/doc/x.txt",
            "sub/doc/x.txt",
            "sub/a/doc/x.txt",
            "name",
            "n/name/f",
            "#hash",
            "!bang",
            "sp ",
            "sp",
            "trail",
            "trail ",
            "a.dat",
            "nested/b.dat",
            "nested/deeper/c.dat",
            "$houdini",
            "houdini",
            "a/x.log",
            "keep.log",
            "build",
            "a/build/f",
            "root.txt",
            "a/root.txt",
            "src/x",
            "src/d/a.c",
            "src/e/d/a.c",
            "crlf/a.tmp",
            "crlf/bare",
            "crlf/c",
            "a.tmp",
            // last in the listing, which the `git` helper trims: `trail ` keeps its space
            "zz",
        ] {
            if f != "cache" {
                write(d, f, f);
            }
        }
    });
    let t = p.step(&[]);
    assert_in_out(
        &p.files(&t),
        &[
            "keep.bak",
            "mid/z.txt.no",
            "a/doc/x.txt",
            "sub/a/doc/x.txt",
            "name",
            "sp",
            "trail ",
            "nested/b.dat",
            "nested/deeper/c.dat",
            "houdini",
            "keep.log",
            "build",
            "a/root.txt",
            "src/e/d/a.c",
            "crlf/c",
            "a.tmp",
            "zz",
        ],
        &[
            "dir/keep",
            "dir/other",
            "a.bak",
            "logs/a",
            "x/y/logs/b",
            "mid/z.txt",
            "mid/a/b/z.txt",
            "cache/a/b",
            "doc/x.txt",
            "sub/doc/x.txt",
            "n/name/f",
            "#hash",
            "!bang",
            "sp ",
            "trail",
            "a.dat",
            "$houdini",
            "a/x.log",
            "a/build/f",
            "root.txt",
            "src/x",
            "src/d/a.c",
            "crlf/a.tmp",
            "crlf/bare",
        ],
    );
}

#[test]
fn tracked_files_stay_when_ignored_later_and_info_exclude_and_excludes_file_count() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Pair::new(tmp.path(), &[("src/a.rs", "a\n"), ("notes.txt", "n\n")]);
    p.apply(|d| write(d, "notes.cfg", "one\n"));
    let first = p.step(&[]);
    assert!(p.files(&first).contains(" notes.cfg"));
    // now ignored, and changed: tracked in the snapshot's index, so its new content goes in
    p.apply(|d| {
        write(d, ".gitignore", "*.cfg\n");
        write(d, "notes.cfg", "two!\n");
        write(d, "other.cfg", "x\n");
    });
    let t = p.step(&[]);
    let files = p.files(&t);
    assert!(files.contains(" notes.cfg") && !files.contains(" other.cfg"), "{files}");
    // info/exclude and the default core.excludesFile (XDG_CONFIG_HOME/git/ignore)
    std::fs::write(p.xdg.join("git/ignore"), "*.cache\n").unwrap();
    p.apply(|d| {
        std::fs::write(d.join(".git/info/exclude"), "local/\n").unwrap();
        write(d, "local/x", "x");
        write(d, "a.cache", "c");
        write(d, "b.txt", "b");
    });
    let t = p.step(&[]);
    let files = p.files(&t);
    assert!(!files.contains("local/x") && !files.contains("a.cache") && files.contains(" b.txt"), "{files}");
    // a configured core.excludesFile instead of the default
    std::fs::write(tmp.path().join("ignore-file"), "b.txt\n").unwrap();
    let ex = tmp.path().join("ignore-file").to_string_lossy().into_owned();
    p.apply(|d| {
        git(d, &["config", "core.excludesFile", &ex]);
        write(d, "c.cache", "c");
    });
    // the config changed: give its file a moment to settle (`Repo::open` rereads it, once)
    std::thread::sleep(std::time::Duration::from_millis(50));
    Repo::open(&p.fast, p.opts()).unwrap();
    let t = p.step(&[]);
    let files = p.files(&t);
    // b.txt is tracked in the snapshot's index already: it stays; c.cache is no longer ignored
    assert!(files.contains(" b.txt") && files.contains(" c.cache"), "{files}");
}

#[cfg(unix)]
#[test]
fn modes_links_empty_folders_and_deletions() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Pair::new(tmp.path(), &[("run.sh", "#!/bin/sh\n"), ("lib/x.c", "x\n"), ("lib/y.c", "y\n")]);
    p.step(&[]);
    p.apply(|d| {
        std::fs::set_permissions(d.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("lib/x.c", d.join("link")).unwrap();
        std::os::unix::fs::symlink("lib", d.join("dirlink")).unwrap();
        std::os::unix::fs::symlink("nowhere", d.join("dangling")).unwrap();
        std::fs::create_dir_all(d.join("empty/deeper")).unwrap();
        write(d, "only-ignored/.gitignore", "*\n");
        write(d, "only-ignored/a", "a");
        write(d, "only-untracked/u.txt", "u");
        std::fs::remove_file(d.join("lib/y.c")).unwrap();
    });
    let t = p.step(&[]);
    let files = p.files(&t);
    assert!(files.contains("100755 run.sh") && files.contains("120000 link") && files.contains("120000 dirlink"));
    assert!(!files.contains("lib/y.c") && !files.contains("empty") && files.contains("only-untracked/u.txt"));
    assert!(!files.contains("only-ignored/a") && !files.contains("only-ignored/.gitignore"), "{files}");
    // back to a plain file; a link turned into a folder; a folder into a file
    p.apply(|d| {
        std::fs::set_permissions(d.join("run.sh"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::remove_file(d.join("dirlink")).unwrap();
        write(d, "dirlink/inside", "i");
        std::fs::remove_dir_all(d.join("lib")).unwrap();
        write(d, "lib", "now a file");
    });
    p.step(&[]);
    // everything deleted
    p.apply(|d| {
        for e in std::fs::read_dir(d).unwrap() {
            let e = e.unwrap();
            if e.file_name() != ".git" {
                let path = e.path();
                if path.is_dir() && !path.is_symlink() {
                    std::fs::remove_dir_all(path).unwrap();
                } else {
                    std::fs::remove_file(path).unwrap();
                }
            }
        }
    });
    let t = p.step(&[]);
    assert_eq!(t, "4b825dc642cb6eb9a060e54bf8d69288fbee4904", "the empty tree");
}

#[test]
fn a_change_in_the_same_second_with_the_same_size_is_seen() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Pair::new(tmp.path(), &[("f.txt", "aaaa\n")]);
    for (i, text) in ["bbbb\n", "cccc\n", "dddd\n", "eeee\n"].iter().enumerate() {
        p.apply(|d| write(d, "f.txt", text));
        let t = p.step(&[]);
        let blob = git(&p.fast, &["rev-parse", &format!("{t}:f.txt")]);
        assert_eq!(git(&p.fast, &["cat-file", "-p", &blob]), text.trim(), "step {i}");
    }
    // the same file rewritten within the second, the same size, and the mtime put back as it was
    let mtime = std::fs::metadata(p.fast.join("f.txt")).unwrap().modified().unwrap();
    p.apply(|d| {
        std::fs::write(d.join("f.txt"), "ffff\n").unwrap();
        std::fs::File::options().write(true).open(d.join("f.txt")).unwrap().set_modified(mtime).unwrap();
    });
    let t = p.step(&[]);
    let blob = git(&p.fast, &["rev-parse", &format!("{t}:f.txt")]);
    assert_eq!(git(&p.fast, &["cat-file", "-p", &blob]), "ffff");
}

#[test]
fn step_excludes_and_snapshot_ignore() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Pair::new(tmp.path(), &[("src/a.rs", "a\n"), ("vendor/lib/v.c", "v\n")]);
    p.apply(|d| {
        write(d, "target/debug/out", "o");
        write(d, "crates/x/target/release/out", "o");
        write(d, "node_modules/m/index.js", "m");
        write(d, "vendor/lib/w.c", "w");
        write(d, "big/blob.bin", "b");
        write(d, "big-file", "not excluded");
        write(d, "keep/me", "k");
    });
    let t = p.step(&["target", "big/", "./keep/me"]);
    let files = p.files(&t);
    for f in ["target/", "node_modules/", "big/blob.bin", "keep/me"] {
        assert!(!files.contains(f), "{f} snapshotted:\n{files}");
    }
    // `vendor` has a tracked file: not one of the untracked caches, its new file goes in
    assert!(files.contains("big-file") && files.contains("vendor/lib/w.c"), "{files}");
    // each exclusion set has its own index: the excluded paths never get into it, step after step
    p.apply(|d| {
        write(d, "keep/me", "changed");
        write(d, "target/debug/more", "m");
        write(d, "src/b.rs", "b\n");
    });
    let next = p.step(&["target", "big/", "./keep/me"]);
    let files = p.files(&next);
    assert!(!files.contains("keep/me") && !files.contains("target/") && files.contains("src/b.rs"), "{files}");
    // without excludes `keep/me` and `big/` go in; `target` and `node_modules` stay out (`snapshot_ignore`)
    let all = p.step(&[]);
    let files = p.files(&all);
    assert!(files.contains("keep/me") && files.contains("big/blob.bin") && !files.contains("target/"), "{files}");
    // a `target` file committed: no longer an untracked cache, its folders go in
    p.apply(|d| {
        git(d, &["add", "-f", "target/debug/out"]);
        git(d, &["commit", "-qm", "target"]);
    });
    let committed = p.step(&[]);
    assert!(p.files(&committed).contains("target/debug/more"));
}

#[test]
fn many_steps_in_a_row() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(String, String)> =
        (0..60).map(|i| (format!("d{}/e{}/f{i}.txt", i % 5, i % 3), format!("file {i}\n"))).collect();
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let mut p = Pair::new(tmp.path(), &refs);
    let mut trees = vec![p.step(&[])];
    for n in 0..12 {
        p.apply(|d| {
            write(d, &format!("d{}/e{}/f{n}.txt", n % 5, n % 3), &format!("changed {n}\n"));
            if n % 3 == 0 {
                write(d, &format!("new/n{n}.txt"), "new\n");
            }
            if n % 4 == 1 {
                let _ = std::fs::remove_file(d.join(format!("d{}/e{}/f{}.txt", (n + 10) % 5, (n + 10) % 3, n + 10)));
            }
        });
        trees.push(p.step(&[]));
        // nothing changed: the same tree again
        trees.push(p.step(&[]));
        assert_eq!(trees[trees.len() - 1], trees[trees.len() - 2]);
    }
}

/// `core.ignorecase` (what `git init` sets on macOS), set on any file system: patterns match in either case, in
/// process; a name in two cases (a rename that changes only the case) is left to git.
#[test]
fn ignorecase_patterns_in_process_and_case_renames_through_git() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = Pair::new(tmp.path(), &[("Doc.txt", "d\n"), ("src/Main.rs", "m\n")]);
    p.apply(|d| {
        git(d, &["config", "core.ignorecase", "true"]);
        write(d, ".gitignore", "*.LOG\nBuild/\n[a-c]x.txt\n[[:upper:]]*.md\n/Top.txt\n[Dd]ebug/\n");
        write(d, "src/.gitignore", "!KEEP.log\n");
        let files =
            ["a.log", "src/keep.log", "build/out", "Bx.txt", "dx.txt", "notes.md", "top.txt", "c/top.txt", "DEBUG/o"];
        for f in files {
            write(d, f, f);
        }
    });
    let t = p.step(&[]);
    let files = p.files(&t);
    let has = |f: &str| files.lines().any(|l| l.split_once(' ').map(|x| x.1) == Some(f));
    for f in ["src/keep.log", "dx.txt", "c/top.txt", "Doc.txt", "src/Main.rs"] {
        assert!(has(f), "{f} missing:\n{files}");
    }
    for f in ["a.log", "build/out", "Bx.txt", "notes.md", "top.txt", "DEBUG/o"] {
        assert!(!has(f), "{f} snapshotted:\n{files}");
    }
    // an edit: still in process
    p.apply(|d| write(d, "src/Main.rs", "m2\n"));
    p.step(&[]);
    // patterns git folds otherwise than gix-glob (a letter alone in a class or after `\`, a range with an upper-case
    // end): the ignore file goes to git, and the tree is git's
    p.apply(|d| {
        write(d, "quirk/.gitignore", "[Q]1\n\\Q2\n[A-C]3\n");
        // each in its own folder: `q1` and `Q1` are one file on a case-insensitive file system
        for (i, f) in ["q1", "Q1", "q2", "Q2", "b3"].iter().enumerate() {
            write(d, &format!("quirk/d{i}/{f}"), f);
        }
    });
    let t = p.step_as(&[], true);
    let files = p.files(&t);
    for f in ["d0/q1", "d1/Q1", "d2/q2", "d3/Q2"] {
        assert!(files.contains(&format!("quirk/{f}")), "{f} missing (git folds no letter alone in a class):\n{files}");
    }
    assert!(!files.contains("quirk/d4/b3"), "{files}");
    p.apply(|d| std::fs::remove_dir_all(d.join("quirk")).unwrap());
    p.step(&[]);
    // a file renamed only in case (in two moves, as on a case-insensitive file system): git decides
    p.apply(|d| {
        std::fs::rename(d.join("Doc.txt"), d.join("tmp-name")).unwrap();
        std::fs::rename(d.join("tmp-name"), d.join("doc.txt")).unwrap();
    });
    p.step_as(&[], true);
}

#[test]
fn gitignore_lines_gix_ignore_reads_otherwise_go_to_git() {
    // (the `.gitignore`, the files): gix-ignore 0.24 reads these lines otherwise than git, so the snapshot goes to
    // git, and the tree is still git's
    let cases: &[(&[u8], &[&str])] = &[
        // git drops a `\r` before the end of the file, gix-ignore keeps it
        (b"lonecr\r", &["lonecr", "lonecr\r"]),
        // git ends a line at a NUL
        (b"nul\0tail\n", &["nul", "nul-tail"]),
        // gix-ignore drops a line of whitespace, git keeps a tab or a `\r` as a pattern
        (b"\t\n", &["\t", "x"]),
        (b"*\n!\t\n", &["\t", "x"]),
        (b"\r\r\n", &["\r", "x"]),
        // git skips the UTF-8 byte order mark only, gix-ignore those of other encodings too
        (b"\xff\xfeab\nx\n", &["ab", "x"]),
        (b"+/v8ab\nx\n", &["ab", "+/v8ab", "x"]),
    ];
    for (ignore, files) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = Pair::new(tmp.path(), &[("README", "r\n")]);
        p.apply(|d| {
            std::fs::write(d.join(".gitignore"), ignore).unwrap();
            for f in *files {
                write(d, f, "x");
            }
        });
        p.step_as(&[], true);
        // the same file in a folder below, and as `info/exclude`
        p.apply(|d| {
            std::fs::remove_file(d.join(".gitignore")).unwrap();
            write(d, "sub/.gitignore", "");
            std::fs::write(d.join("sub/.gitignore"), ignore).unwrap();
            for f in *files {
                write(d, &format!("sub/{f}"), "x");
            }
        });
        p.step_as(&[], true);
        p.apply(|d| {
            std::fs::remove_file(d.join("sub/.gitignore")).unwrap();
            std::fs::write(d.join(".git/info/exclude"), ignore).unwrap();
        });
        p.step_as(&[], true);
    }
}

/// The path rules (decision d-0015): what is `local` (secrets) or `hidden` stays out of snapshots even when
/// `.gitignore` does not name it, in process and through git alike; a tracked secret and a `source` rule keep a path
/// in.
#[test]
fn path_rules_leave_out_local_and_hidden_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let config = "[paths]\nrules = [\"source dev.env\", \"hidden scratch/\", \"local *.secret\"]\n";
    let mut p = Pair::new(
        tmp.path(),
        &[(".spruce/config.toml", config), ("src/a.rs", "a\n"), ("certs/test.pem", "fixture\n")],
    );
    let out = [
        ".env",
        "app/.env.local",
        ".DS_Store",
        ".venv/bin/python",
        "py/.env/lib/site.py",
        "scratch/notes",
        "scratch/deep/more",
        "x.secret",
        "certs/other.pem",
        ".aws/credentials",
        "home/.ssh/id_ed25519",
    ];
    let kept = ["dev.env", ".env.example", "src/new.rs", "certs/test.pem", "scratchpad.txt"];
    p.apply(|d| {
        for f in out.iter().chain(&kept) {
            write(d, f, f);
        }
    });
    let t = p.step(&[]);
    let files = p.files(&t);
    let has = |f: &str| files.lines().any(|l| l.ends_with(&format!(" {f}")));
    for f in out {
        assert!(!has(f), "{f} snapshotted:\n{files}");
    }
    for f in kept {
        assert!(has(f), "{f} missing:\n{files}");
    }
    // a secret that changes changes nothing; a new source file does
    p.apply(|d| write(d, ".env", "TOKEN=changed"));
    assert_eq!(p.step(&[]), t);
    p.apply(|d| write(d, "src/b.rs", "b\n"));
    let next = p.step(&[]);
    assert!(p.files(&next).contains(" src/b.rs"));
}

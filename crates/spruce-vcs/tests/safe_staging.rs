//! What safe mode stages, through the `spruce` binary: files with a filter that nobody changed, edits as new as the
//! index, sizes looked at before anything is copied, what a killed process leaves, a `.git` that cannot be written,
//! merges that only delete, line ends as git keeps them.
#![cfg(unix)]

mod common;
use common::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct World {
    env: Env,
    a: PathBuf,
}

/// Exit code, and what `--json` said.
type Ran = (i32, Value);

impl World {
    /// A repository with a remote, its first files made by `fill`, on task `t1`.
    fn new(fill: impl FnOnce(&World)) -> World {
        let env = Env::new();
        let a = env.root.join("a");
        std::fs::create_dir_all(&a).unwrap();
        let w = World { env, a };
        w.git(&["init", "-q"]);
        w.write("a.txt", "a\n");
        fill(&w);
        let remote = w.env.root.join("remote.git");
        w.env.ok(&w.a, &["init", "--create-remote", remote.to_str().unwrap()]);
        w.env.ok(&w.a, &["start", "--name", "t1", "Do things"]);
        w
    }

    /// With a filter `up`: lower case in the worktree, upper case in git. What its `clean` is given is counted.
    fn filtered(fill: impl FnOnce(&World)) -> World {
        World::new(|w| {
            let log = w.env.root.join("cleaned");
            w.git(&["config", "filter.up.clean", &format!("echo x >> '{}'; tr a-z A-Z", log.display())]);
            w.git(&["config", "filter.up.smudge", "tr A-Z a-z"]);
            w.git(&["config", "filter.up.required", "true"]);
            w.write(".gitattributes", "*.up filter=up\n");
            fill(w);
        })
    }

    fn path(&self, path: &str) -> PathBuf {
        self.a.join(path)
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let p = self.path(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.path(path)).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        self.env.git(&self.a, args)
    }

    fn safe(&self, args: &[&str]) -> Ran {
        self.env.spruce(&self.a, &[&["--safe"], args].concat())
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, v) = self.safe(args);
        assert_eq!(code, 0, "{args:?}: {v:#}");
        v
    }

    /// [`World::ok`], after files with a filter were written by git itself. Where a file system gives all writes of
    /// some milliseconds the same time, one as new as the index may be refused: `git status` settles it, as it says.
    fn ok_or_settled(&self, args: &[&str]) {
        let (code, v) = self.safe(args);
        if code != 0 {
            assert!(!self.fine_times(), "{args:?}: {v:#}");
            assert!(said(&v).1.contains("`git status` settles it"), "{v:#}");
            self.git(&["status"]);
            self.ok(args);
        }
    }

    /// Writes right after each other get different times once someone asked for them.
    fn fine_times(&self) -> bool {
        let mut f = std::fs::File::create(self.env.root.join("times")).unwrap();
        let (start, mut seen) = (Instant::now(), std::collections::BTreeSet::new());
        for _ in 0..8 {
            std::io::Write::write_all(&mut f, b"x").unwrap();
            seen.insert(f.metadata().unwrap().ctime_nsec());
        }
        seen.len() == 8 && start.elapsed() < Duration::from_millis(4)
    }

    /// The bytes at `path` of HEAD.
    fn head(&self, path: &str) -> String {
        let o = self.env.cmd("git", &self.a, &["cat-file", "blob", &format!("HEAD:{path}")]).output().unwrap();
        assert!(o.status.success(), "HEAD:{path}");
        String::from_utf8(o.stdout).unwrap()
    }

    /// `files` land on main of the remote, from a clone of its own (`None`: the file is deleted there).
    fn move_main(&self, files: &[(&str, Option<&str>)]) {
        let b = self.env.root.join("b");
        if !b.exists() {
            let config = |k: &str| self.git(&["config", "--default", "", k]);
            self.env.git(&self.env.root, &["clone", "-q", "remote.git", "b"]);
            for k in ["filter.up.clean", "filter.up.smudge"] {
                self.env.git(&b, &["config", k, &config(k)]);
            }
        }
        self.env.git(&b, &["switch", "-q", "main"]);
        self.env.git(&b, &["pull", "-q", "--ff-only"]);
        for (path, text) in files {
            match text {
                Some(t) => std::fs::write(b.join(path), t).unwrap(),
                None => std::fs::remove_file(b.join(path)).unwrap(),
            }
        }
        self.env.git(&b, &["add", "-A"]);
        self.env.git(&b, &["commit", "-qm", "on main"]);
        self.env.git(&b, &["push", "-q", "origin", "main"]);
    }

    /// Names in spruce's folders of the git directory that an operation has for itself.
    fn scratch(&self) -> Vec<String> {
        let list = std::fs::read_dir(self.path(".git/spruce")).unwrap().flatten();
        let mut names: Vec<String> = list.map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.retain(|n| n.starts_with("quarantine") || n.starts_with("safe-index"));
        names.sort();
        names
    }

    /// A folder with a `git` in it that runs `script` (`$real`: git itself), for `GIT_EXEC_PATH`.
    fn git_that(&self, script: &str) -> PathBuf {
        let dir = self.env.root.join("git-that");
        std::fs::create_dir_all(&dir).unwrap();
        let real = self.git(&["--exec-path"]);
        let text =
            format!("#!/bin/sh\nreal='{real}/git'\nexport GIT_EXEC_PATH='{real}'\n{script}\nexec \"$real\" \"$@\"\n");
        std::fs::write(dir.join("git"), text).unwrap();
        std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    /// `spruce args` with [`World::git_that`], not waited for.
    fn start(&self, git: &Path, args: &[&str]) -> std::process::Child {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.a, args);
        c.env("GIT_EXEC_PATH", git).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c.spawn().unwrap()
    }
}

/// The first failure or finding: (its path, why).
fn said(v: &Value) -> (String, String) {
    let f = v["safe"]["failures"].get(0).or(v["safe"]["findings"].get(0)).unwrap_or_else(|| panic!("{v:#}"));
    let why = f["reason"].as_str().or(f["rule"].as_str()).unwrap();
    (f["what"].as_str().or(f["path"].as_str()).unwrap().into(), why.into())
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Sleep until shortly after the next second begins: what follows fits into one.
fn next_second() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    std::thread::sleep(Duration::from_nanos(1_000_000_000 - now.subsec_nanos() as u64) + Duration::from_millis(5));
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p).unwrap().mtime()
}

// ---- 1: files with a filter that nobody changed ------------------------------------------------------------------

#[test]
fn a_pull_brings_a_filtered_file_that_changed_on_main() {
    let w = World::filtered(|w| w.write("x.up", "one\n"));
    w.write("mine.txt", "mine\n");
    w.ok(&["commit"]);
    for n in 0..3 {
        w.move_main(&[("x.up", Some(&format!("two {n}\n"))), (&format!("new{n}.up"), Some("new\n"))]);
        w.ok(&["pull"]);
        assert_eq!((w.head("x.up"), w.read("x.up")), (format!("TWO {n}\n"), format!("two {n}\n")));
        assert_eq!(w.head(&format!("new{n}.up")), "NEW\n");
        assert_eq!(w.git(&["rev-list", "--count", "--merges", "HEAD"]), (n + 1).to_string());
        // and the work goes on at once
        w.write("mine.txt", format!("mine {n}\n"));
        assert_eq!(w.ok(&["safe", "check"])["safe"]["status"], "clean");
        w.ok(&["commit"]);
        assert_eq!(w.head("x.up"), format!("TWO {n}\n"));
    }
    assert_eq!(w.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_commit_in_the_second_of_a_checkout_keeps_the_filtered_files() {
    let w = World::filtered(|w| {
        for n in 0..5 {
            w.write(&format!("x{n}.up"), "one\n");
        }
    });
    let mut same = 0;
    for n in 0..4 {
        next_second();
        for i in 0..5 {
            std::fs::remove_file(w.path(&format!("x{i}.up"))).unwrap();
        }
        w.git(&["checkout", "-q", "--", "."]);
        w.write("a.txt", format!("a {n}\n"));
        // the second time only a part, which leaves the filtered files out
        w.ok_or_settled(if n == 1 { &["commit", "a.txt"] } else { &["commit"] });
        same += (mtime(&w.path("x0.up")) == mtime(&w.path(".git/index"))) as u32;
        assert_eq!((w.head("x0.up").as_str(), w.head("a.txt")), ("ONE\n", format!("a {n}\n")));
        w.write("a.txt", format!("a {n} more\n"));
        w.ok_or_settled(&["commit"]);
        assert_eq!(w.head("x4.up"), "ONE\n");
    }
    assert!(same > 0, "no commit was in the second of its checkout");
    assert_eq!(w.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_revert_brings_a_filtered_file_back() {
    let w = World::filtered(|w| w.write("x.up", "one\n"));
    w.move_main(&[("x.up", Some("two\n"))]);
    w.git(&["fetch", "-q"]);
    w.ok(&["revert", "origin/main"]);
    assert_eq!((w.head("x.up").as_str(), w.read("x.up").as_str()), ("ONE\n", "one\n"));
}

#[test]
fn a_filtered_file_that_was_changed_is_refused() {
    let w = World::filtered(|w| w.write("x.up", "one\n"));
    let refused = |args: &[&str], path: &str| {
        let head = w.git(&["rev-parse", "HEAD"]);
        let (code, v) = w.safe(args);
        assert_eq!((code, v["error"]["kind"].as_str()), (8, Some("safe_not_inspected")), "{v:#}");
        let (what, why) = said(&v);
        assert!(what == path && why.contains("a filter of .gitattributes"), "{what}: {why}");
        assert_eq!(w.git(&["rev-parse", "HEAD"]), head);
        assert!(!w.git(&["ls-files", "-v"]).lines().any(|l| l.starts_with('h')), "a mark is left in the index");
    };
    // of the same size, in the second of the checkout: only its times tell
    next_second();
    std::fs::remove_file(w.path("x.up")).unwrap();
    w.git(&["checkout", "-q", "--", "x.up"]);
    std::thread::sleep(Duration::from_millis(20));
    w.write("x.up", "two\n");
    let cleaned = || std::fs::read_to_string(w.env.root.join("cleaned")).unwrap_or_default().len();
    let before = cleaned();
    refused(&["commit"], "x.up");
    refused(&["commit", "x.up"], "x.up");
    refused(&["safe", "check"], "x.up");
    assert_eq!(cleaned(), before, "the program was run");
    // the other files go on, and it stays refused
    w.write("a.txt", "b\n");
    w.ok(&["commit", "a.txt"]);
    refused(&["commit"], "x.up");
    // staged by git in the second it was written: still a change
    w.git(&["checkout", "-q", "--", "x.up"]);
    next_second();
    w.write("x.up", "three\n");
    w.git(&["add", "x.up"]);
    refused(&["commit"], "x.up");
    w.git(&["reset", "-q", "--hard"]);
    w.write("new.up", "new\n");
    refused(&["commit"], "new.up");
}

/// With git-lfs itself, when the machine has it (`TEST_LFS_BINARY`: a binary, else the one in PATH).
#[test]
fn git_lfs_files_come_with_a_pull() {
    let program = std::env::var("TEST_LFS_BINARY").unwrap_or("git-lfs".into());
    if !Command::new(&program).arg("version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("no git-lfs: not checked");
        return;
    }
    let set = |w: &World, dir: &Path| {
        for (k, v) in [("clean", "clean -- %f"), ("smudge", "smudge -- %f"), ("process", "filter-process")] {
            w.env.git(dir, &["config", &format!("filter.lfs.{k}"), &format!("'{program}' {v}")]);
        }
        w.env.git(dir, &["config", "filter.lfs.required", "true"]);
        // (it puts hooks of its own into a repository, which look for it in PATH)
        w.env.git(dir, &["config", "core.hooksPath", "/dev/null"]);
        // both clones have one store of contents: no server is needed
        w.env.git(dir, &["config", "lfs.storage", w.env.root.join("lfs").to_str().unwrap()]);
    };
    let w = World::new(|w| {
        set(w, &w.a);
        w.write(".gitattributes", "*.bin filter=lfs diff=lfs merge=lfs -text\n");
        w.write("x.bin", "one\n");
    });
    let b = w.env.root.join("b");
    let copy = w.env.cmd("git", &w.env.root, &["clone", "-q", "--no-checkout", "remote.git", "b"]).status().unwrap();
    assert!(copy.success());
    set(&w, &b);
    w.env.git(&b, &["checkout", "-q", "-f", "main"]);
    w.write("mine.txt", "mine\n");
    w.ok(&["commit"]);
    for n in 0..3 {
        w.move_main(&[("x.bin", Some(&format!("two {n}\n")))]);
        w.ok(&["pull"]);
        assert_eq!(w.read("x.bin"), format!("two {n}\n"));
        assert!(w.head("x.bin").starts_with("version https://git-lfs"));
        w.write("mine.txt", format!("mine {n}\n"));
        w.ok(&["commit"]);
        // its contents are what the pointer says, whatever the times are
        std::fs::File::options().write(true).open(w.path("x.bin")).unwrap().set_modified(UNIX_EPOCH).unwrap();
        w.write("mine.txt", format!("more {n}\n"));
        w.ok(&["commit"]);
    }
    w.write("x.bin", "mine\n");
    assert_eq!(said(&w.safe(&["commit"]).1).0, "x.bin");
}

// ---- 2: edits as new as the index --------------------------------------------------------------------------------

#[test]
fn an_edit_of_the_same_size_in_the_second_of_a_commit_is_committed() {
    let w = World::new(|_| {});
    let mut fit = 0;
    for n in 0..4 {
        next_second();
        w.write("same.txt", "aaa\n");
        w.write("other.txt", format!("{n}\n"));
        w.ok(&["commit"]);
        w.write("same.txt", "bbb\n");
        w.write("other.txt", format!("{n} more\n"));
        fit += (mtime(&w.path("same.txt")) == mtime(&w.path(".git/index"))) as u32;
        if n % 2 == 1 {
            // also from a later second
            next_second();
        }
        w.ok(&["commit"]);
        assert_eq!((w.head("same.txt").as_str(), w.head("other.txt")), ("bbb\n", format!("{n} more\n")));
        assert_eq!(w.git(&["status", "--porcelain"]), "");
    }
    assert!(fit > 0, "no edit was in the second of its commit");
}

// ---- 3: sizes before contents ------------------------------------------------------------------------------------

#[test]
fn a_file_over_the_limit_is_refused_before_it_is_copied() {
    let w = World::new(|w| w.write("grown.dat", "small\n"));
    // what is in spruce's folder right after git staged
    let seen = w.env.root.join("seen");
    let git = w.git_that(&format!(
        "case \" $* \" in *\" add -A \"*) \"$real\" \"$@\"; code=$?; du -sk '{}' >> '{}'; exit $code;; esac",
        w.path(".git/spruce").display(),
        seen.display()
    ));
    let run = |args: &[&str]| -> Ran {
        let mut c = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.a, &[&["--json", "--safe"], args].concat());
        let o = c.env("GIT_EXEC_PATH", &git).stdin(Stdio::null()).output().unwrap();
        (o.status.code().unwrap(), serde_json::from_slice(&o.stdout).unwrap())
    };
    let big = "0123456789abcde\n".repeat(20 * 65536);
    let refused = |args: &[&str], paths: &[&str]| {
        let (code, v) = run(args);
        assert_eq!(code, 1, "{v:#}");
        let found = v["safe"]["findings"].as_array().unwrap();
        let found: Vec<_> = found.iter().map(|f| (f["path"].as_str().unwrap(), f["rule"].as_str().unwrap())).collect();
        assert_eq!(found, paths.iter().map(|p| (*p, "limit/file-size")).collect::<Vec<_>>());
        for l in std::fs::read_to_string(&seen).unwrap_or_default().lines() {
            let kb: u64 = l.split_whitespace().next().unwrap().parse().unwrap();
            assert!(kb < 5000, "{args:?}: {kb} KiB in .git/spruce");
        }
    };
    w.write("grown.dat", &big);
    w.write("sub/new [1].dat", &big);
    w.write("fine.txt", "fine\n");
    for args in [&["commit"][..], &["safe", "check"]] {
        refused(args, &["grown.dat", "sub/new [1].dat"]);
    }
    refused(&["commit", "sub"], &["sub/new [1].dat"]);
    refused(&["commit", "sub/new [1].dat"], &["sub/new [1].dat"]);
    // a snapshot, taken by git since the attributes may convert
    w.write(".gitattributes", "*.txt text\n");
    let hook = |name: &str| {
        let v = json!({ "session_id": "s1", "cwd": w.a, "hook_event_name": name, "tool_name": "Write",
                        "tool_input": { "file_path": "fine.txt" } });
        let mut c = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.a, &["--safe", "agent", "hook", "claude"]);
        c.env("GIT_EXEC_PATH", &git).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(v.to_string().as_bytes()).unwrap();
        let o = child.wait_with_output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let _ = std::fs::remove_file(&seen);
    let (ok, err) = hook("PostToolUse");
    assert!(!ok && err.contains("limit/file-size"), "{err}");
    refused(&["commit"], &["grown.dat", "sub/new [1].dat"]);
    // what git stores counts, not what is in the worktree
    std::fs::remove_file(w.path("sub/new [1].dat")).unwrap();
    let lines = "x\r\n".repeat(10 * 1024 * 1024 / 3 + 1000);
    assert!(lines.len() > 10 * 1024 * 1024);
    std::fs::remove_file(w.path("grown.dat")).unwrap();
    w.write("lines.txt", &lines);
    w.ok(&["commit"]);
    assert_eq!(w.head("lines.txt").len(), lines.len() / 3 * 2);
}

/// Small when its size is asked for, too big when git reads it.
#[test]
fn a_file_that_grows_before_git_reads_it_is_refused() {
    let w = World::new(|_| {});
    w.write("log.txt", "small\n");
    let git = w.git_that(&format!(
        "case \" $* \" in *\" add -A \"*) yes | head -c 11000000 > '{}';; esac",
        w.path("log.txt").display()
    ));
    let mut c = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.a, &["--json", "--safe", "commit"]);
    let o = c.env("GIT_EXEC_PATH", &git).stdin(Stdio::null()).output().unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(said(&v), ("log.txt".to_string(), "limit/file-size".to_string()));
}

// ---- 4: what a killed process leaves -----------------------------------------------------------------------------

#[test]
fn what_a_killed_process_left_is_cleared_by_the_next() {
    let w = World::new(|_| {});
    w.write("private.txt", "private\n");
    let staged = w.env.root.join("staged");
    let git = w.git_that(&format!(
        "case \" $* \" in *\" add -A \"*) \"$real\" \"$@\"; touch '{}'; exec sleep 60;; esac",
        staged.display()
    ));
    let lock = w.path(".git/index.lock");
    let stopped = |args: &[&str]| {
        let _ = std::fs::remove_file(&staged);
        let child = w.start(&git, args);
        wait_until("git add was not reached", || staged.exists());
        assert!(!w.scratch().is_empty());
        child
    };
    let kill = |mut c: std::process::Child| {
        c.kill().unwrap();
        c.wait().unwrap();
    };
    // while it lives nobody takes anything away from it
    let one = stopped(&["--safe", "commit"]);
    let its = w.scratch();
    assert!(lock.exists());
    assert_ne!(w.safe(&["commit"]).0, 0, "two commits at once");
    w.safe(&["safe", "check"]);
    assert!(lock.exists());
    assert_eq!(w.scratch(), its);
    kill(one);
    assert!(lock.exists() && w.scratch() == its, "nothing was left to clear");
    // the next one takes it all away, and does its work
    w.ok(&["commit"]);
    assert_eq!(w.head("private.txt"), "private\n");
    assert_eq!((lock.exists(), w.scratch()), (false, vec![]));
    // of several, killed at once: a living one keeps what it has
    w.write("private.txt", "again\n");
    let dead = stopped(&["--safe", "commit"]);
    kill(dead);
    let of_dead = w.scratch();
    std::fs::remove_file(&lock).unwrap();
    let alive = stopped(&["--safe", "commit"]);
    let of_alive = w.scratch();
    assert!(of_dead.iter().all(|n| !of_alive.contains(n)), "{of_dead:?} {of_alive:?}");
    w.safe(&["safe", "check"]);
    assert_eq!(w.scratch(), of_alive);
    kill(alive);
    // the lock of someone else is not ours to take
    std::fs::write(&lock, "").unwrap();
    assert_ne!(w.safe(&["commit"]).0, 0);
    assert!(lock.exists());
    std::fs::remove_file(&lock).unwrap();
    w.ok(&["commit"]);
    assert_eq!(w.scratch(), Vec::<String>::new());
}

/// A merge needs git's lock too, before anything of ours asks for it.
#[test]
fn a_pull_goes_on_after_a_killed_commit() {
    let w = World::new(|_| {});
    w.write("mine.txt", "mine\n");
    w.ok(&["commit"]);
    let staged = w.env.root.join("staged");
    let script = format!("case \" $* \" in *\" add -A \"*) touch '{}'; exec sleep 60;; esac", staged.display());
    let mut c = w.start(&w.git_that(&script), &["--safe", "commit"]);
    wait_until("git add was not reached", || staged.exists());
    c.kill().unwrap();
    c.wait().unwrap();
    assert!(w.path(".git/index.lock").exists());
    w.move_main(&[("main.txt", Some("main\n"))]);
    w.ok(&["pull"]);
    assert_eq!(w.head("main.txt"), "main\n");
    assert_eq!((w.path(".git/index.lock").exists(), w.scratch()), (false, vec![]));
}

// ---- 5: a check only reads ---------------------------------------------------------------------------------------

/// `chmod` of every folder and file below, back when dropped (the folder could not be removed).
struct ReadOnly(PathBuf);

impl ReadOnly {
    fn new(dir: PathBuf) -> ReadOnly {
        assert!(Command::new("chmod").args(["-R", "a-w"]).arg(&dir).status().unwrap().success());
        ReadOnly(dir)
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        let _ = Command::new("chmod").args(["-R", "u+w"]).arg(&self.0).status();
    }
}

#[test]
fn a_check_works_when_git_cannot_be_written() {
    let w = World::new(|_| {});
    let temp = w.env.root.join("tmp");
    std::fs::create_dir(&temp).unwrap();
    let locked = ReadOnly::new(w.path(".git"));
    if std::fs::write(w.path(".git/x"), "").is_ok() {
        eprintln!("this user may write anything: not checked");
        return;
    }
    let check = |args: &[&str]| -> Ran {
        let mut c = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.a, &[&["--json", "safe", "check"], args].concat());
        let o = c.env("TMPDIR", &temp).stdin(Stdio::null()).output().unwrap();
        (o.status.code().unwrap(), serde_json::from_slice(&o.stdout).unwrap())
    };
    for args in [&[][..], &["--history"]] {
        let (code, v) = check(args);
        assert_eq!((code, v["safe"]["status"].as_str()), (0, Some("clean")), "{v:#}");
    }
    // it looks at the files, too
    w.write("new.txt", format!("gh{}\n", "p_Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4"));
    w.write("a.txt", "changed\n");
    let (code, v) = check(&[]);
    assert_eq!((code, said(&v)), (1, ("new.txt".to_string(), "secret/github-token".to_string())));
    assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 0, "something is left in the temporary folder");
    drop(locked);
}

// ---- 6: trees ----------------------------------------------------------------------------------------------------

#[test]
fn a_merge_that_only_deletes_a_file_is_committed() {
    // no folders at all, so nothing of spruce's either
    let env = Env::new();
    let a = env.root.join("a");
    std::fs::create_dir_all(&a).unwrap();
    let w = World { env, a };
    for p in ["a.txt", "gone.txt", "more.txt"] {
        w.write(p, p);
    }
    w.env.git(&w.env.root, &["init", "-q", "--bare", "remote.git"]);
    w.git(&["init", "-q"]);
    w.git(&["add", "-A"]);
    w.git(&["commit", "-qm", "first"]);
    w.git(&["remote", "add", "origin", w.env.root.join("remote.git").to_str().unwrap()]);
    w.git(&["push", "-q", "-u", "origin", "main"]);
    w.env.ok(&w.a, &["start", "--name", "t1", "Do things"]);
    w.write("mine.txt", "mine\n");
    w.ok(&["commit"]);
    for p in ["gone.txt", "more.txt"] {
        w.move_main(&[(p, None)]);
        // no file is as new as the index: git add has nothing to write
        next_second();
        w.ok(&["pull"]);
        assert!(!w.git(&["ls-tree", "--name-only", "HEAD"]).lines().any(|l| l == p));
        // everything the commit names is in the store
        w.git(&["fsck", "--strict", "--connectivity-only"]);
    }
}

// ---- 7: line ends ------------------------------------------------------------------------------------------------

/// The same work in two copies, with safe mode and without: what is stored must be the same.
fn as_git_does(fill: impl Fn(&World), work: impl Fn(&World), paths: &[&str]) {
    let [on, off] = [&["--safe", "commit"][..], &["commit"]].map(|commit| {
        let w = World::new(&fill);
        next_second();
        work(&w);
        w.env.ok(&w.a, commit);
        let of = |p: &&str| w.git(&["ls-files", "-s", "--", p]);
        assert_eq!(w.git(&["diff", "--cached", "--name-only"]), "");
        (paths.iter().map(of).collect::<Vec<_>>(), w.git(&["diff", "--numstat", "HEAD~1", "HEAD"]), w)
    });
    assert_eq!((on.0, on.1), (off.0, off.1), "{paths:?}");
}

#[test]
fn line_ends_committed_as_crlf_stay() {
    let crlf = |w: &World| w.write("dos.txt", "one\r\ntwo\r\nthree\r\n");
    let edit = |w: &World| {
        w.write("dos.txt", "one\r\n2\r\nthree\r\n");
        w.write("new.txt", "new\r\n");
    };
    as_git_does(
        crlf,
        |w| {
            w.git(&["config", "core.autocrlf", "input"]);
            edit(w);
        },
        &["dos.txt", "new.txt"],
    );
    as_git_does(
        crlf,
        |w| {
            w.write(".gitattributes", "* text=auto\n");
            edit(w);
        },
        &["dos.txt", "new.txt"],
    );
    // not changed, but as new as the index: git reads it again
    as_git_does(
        crlf,
        |w| {
            w.git(&["config", "core.autocrlf", "input"]);
            std::fs::remove_file(w.path("dos.txt")).unwrap();
            w.git(&["-c", "core.autocrlf=false", "checkout", "-q", "--", "dos.txt"]);
            w.write("new.txt", "new\r\n");
        },
        &["dos.txt", "new.txt"],
    );
}

#[test]
fn attributes_and_ignore_rules_that_only_the_index_has_count() {
    as_git_does(
        |w| {
            w.write("sub/.gitattributes", "*.txt text\n");
            w.write("sub/a.txt", "a\n");
        },
        |w| {
            std::fs::remove_file(w.path("sub/.gitattributes")).unwrap();
            w.git(&["update-index", "--skip-worktree", "sub/.gitattributes"]);
            w.write("sub/a.txt", "a\r\nb\r\n");
            w.write("sub/b.txt", "b\r\n");
        },
        &["sub/a.txt", "sub/b.txt"],
    );
}

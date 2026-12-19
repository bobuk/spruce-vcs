//! Journal steps right after a checkout: the files the checkout wrote are in the same second as the private index
//! the next step writes. With nanoseconds on both sides the racy rule compares them, so the steps after the first
//! read only the file that changed, not every file the checkout wrote. One test in its own binary: the read counter
//! (`journal::snapshot_reads`) is per process.

use serde_json::json;
use spruce_vcs_core::journal::snapshot_reads;
use spruce_vcs_core::{Identity, Main, Options, Repo, Step};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// no fsmonitor daemon for test repositories
const ENV: [(&str, &str); 5] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
];

fn git_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(ENV)
        .envs(env.iter().copied())
        .env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    git_env(dir, args, &[])
}

fn write(dir: &Path, path: &str, text: &str) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn opts() -> Options {
    Options {
        identity: Some(Identity { name: "Runner".into(), email: "runner@example.com".into(), signing_key: None }),
        main: Some(Main::Local("main".into())),
        git_env: ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ..Options::default()
    }
}

/// A step with a snapshot of `dir`: its tree, and the files and bytes the snapshot read.
fn step(dir: &Path, n: usize) -> (String, (u64, u64)) {
    let repo = Repo::open(dir, opts()).unwrap();
    let before = snapshot_reads();
    let ev = repo
        .journal_record(Step {
            session: "s".into(),
            kind: "tool".into(),
            summary: format!("step {n}"),
            data: json!({}),
            worktree: Some(dir.to_path_buf()),
            ..Step::default()
        })
        .unwrap();
    let after = snapshot_reads();
    (ev.tree.unwrap(), (after.0 - before.0, after.1 - before.1))
}

/// The tree git writes for the worktree as it is, from an index of its own.
fn git_tree(dir: &Path, scratch: &Path) -> String {
    let idx = scratch.join("git.index");
    let _ = std::fs::remove_file(&idx);
    let env = [("GIT_INDEX_FILE", idx.to_str().unwrap())];
    git_env(dir, &["add", "-A"], &env);
    git_env(dir, &["write-tree"], &env)
}

/// The private snapshot index of the worktree's only exclusion set.
fn private_index(dir: &Path) -> PathBuf {
    let sd = dir.join(".git/spruce");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&sd)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "index"))
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found.pop().unwrap()
}

/// Sleep until 10 ms into the next second.
fn next_second() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let left = Duration::from_secs(1) - Duration::from_nanos(now.subsec_nanos() as u64);
    std::thread::sleep(left + Duration::from_millis(10));
}

const PAUSE: Duration = Duration::from_millis(25);

/// One attempt in a new repository; `true` when the checkout and the index before step 4 fell in one second.
fn attempt(tmp: &Path) -> bool {
    let dir = tmp.join("repo");
    let scratch = tmp.join("scratch");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    let files: Vec<String> = (0..50).map(|i| format!("d{}/s{}/f{i}.txt", i % 5, i % 3)).collect();
    for (i, f) in files.iter().enumerate() {
        write(&dir, f, &format!("main {i}\n"));
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "start"]);
    git(&dir, &["checkout", "-q", "-b", "b"]);
    // 20 files differ between `main` and `b`, by content and size
    for (i, f) in files.iter().enumerate().take(20) {
        write(&dir, f, &format!("branch b, file {i}, longer\n"));
    }
    git(&dir, &["commit", "-q", "-am", "b"]);
    git(&dir, &["checkout", "-q", "main"]);
    // the private index, from an earlier second
    let (t, _) = step(&dir, 0);
    assert_eq!(t, git_tree(&dir, &scratch), "step 0");

    next_second();
    git(&dir, &["checkout", "-q", "b"]);
    let checked = std::fs::metadata(dir.join(&files[0])).unwrap();
    let (second, nsec) = (checked.mtime(), checked.mtime_nsec());
    std::thread::sleep(PAUSE);
    let (t, (n1, _)) = step(&dir, 1);
    assert_eq!(t, git_tree(&dir, &scratch), "step 1");
    assert!(n1 >= 20, "step 1 read {n1} files, the checkout changed 20");

    let mut fit = true;
    for (k, f) in files.iter().skip(30).take(3).enumerate() {
        let text = format!("changed before step {}{}\n", k + 2, "!".repeat(k + 1));
        write(&dir, f, &text);
        std::thread::sleep(PAUSE);
        if k == 2 {
            fit = std::fs::metadata(private_index(&dir)).unwrap().mtime() == second;
        }
        let (t, (n, bytes)) = step(&dir, k + 2);
        assert_eq!(t, git_tree(&dir, &scratch), "step {}", k + 2);
        if nsec == 0 {
            eprintln!("step {}: the file system gives no nanoseconds; read count not checked ({n} files)", k + 2);
            continue;
        }
        assert_eq!((n, bytes), (1, text.len() as u64), "step {} read {n} files, {bytes} bytes", k + 2);
    }
    fit
}

#[test]
fn steps_after_a_checkout_in_the_same_second_read_only_what_changed() {
    for round in 1..=5 {
        let tmp = tempfile::tempdir().unwrap();
        if attempt(tmp.path()) {
            return;
        }
        eprintln!("attempt {round}: the steps did not fit in the checkout's second; again");
    }
    eprintln!("no attempt fit in one second: the reads were checked, the same-second case was not");
}

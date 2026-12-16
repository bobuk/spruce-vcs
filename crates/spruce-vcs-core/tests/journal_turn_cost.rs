//! What one journal turn costs in git processes: `Repo::open`, a step with a snapshot after a file was edited, a
//! step without one. The tip and HEAD are read from the files and `ls-files` is cached, so a step starts only
//! `add`, `write-tree` and `update-ref` (a sparse worktree also its `config core.sparseCheckout`). Where the files
//! cannot tell (a repository after `git gc`), git is asked as before, with the same result.
//!
//! Processes are counted with `GIT_TRACE2_EVENT` (one `"event":"start"` line per git process).

use serde_json::{Value, json};
use spruce_vcs_core::journal::{Event, force_git_reads};
use spruce_vcs_core::{Identity, Main, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;

const ENV: [(&str, &str); 2] = [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1")];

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

fn opts(trace: &Path) -> Options {
    let mut git_env: Vec<(String, String)> = ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    git_env.push(("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into()));
    Options {
        identity: Some(Identity { name: "Runner".into(), email: "runner@example.com".into(), signing_key: None }),
        main: Some(Main::Local("main".into())),
        git_env,
        ..Options::default()
    }
}

/// A repository on `main` with files in `src/` and `docs/` (and a tracked `vendor/`, one of `snapshot_ignore`).
fn make_repo(tmp: &Path) -> PathBuf {
    let dir = tmp.join("work");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::create_dir_all(dir.join("vendor/lib")).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("docs/guide.md"), "# Guide\n").unwrap();
    std::fs::write(dir.join("vendor/lib/a.c"), "int a;\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "start"]);
    dir
}

/// The git processes started since `from` bytes into the trace: (next offset, argv of each).
fn started(trace: &Path, from: usize) -> (usize, Vec<String>) {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    let argv = text[from..]
        .lines()
        .filter(|l| l.contains(r#""event":"start""#))
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            v["argv"].as_array().unwrap().iter().skip(1).map(|a| a.as_str().unwrap()).collect::<Vec<_>>().join(" ")
        })
        .collect();
    (text.len(), argv)
}

fn step(session: &str, n: usize, snapshot: Option<&Path>) -> Step {
    Step {
        session: session.into(),
        kind: if snapshot.is_some() { "tool" } else { "message" }.into(),
        summary: format!("turn {n}"),
        data: json!({ "turn": n }),
        worktree: snapshot.map(Path::to_path_buf),
        ..Step::default()
    }
}

/// One turn: open, edit a file, a step with a snapshot, a step without one. Returns the events and the git
/// processes of each step.
fn turn(dir: &Path, trace: &Path, session: &str, n: usize) -> (Vec<Event>, Vec<Vec<String>>) {
    let repo = Repo::open(dir, opts(trace)).unwrap();
    let (at, _) = started(trace, 0);
    std::fs::write(dir.join("src/main.rs"), format!("fn main() {{ println!(\"{n}\"); }}\n")).unwrap();
    let a = repo.journal_record(step(session, n, Some(dir))).unwrap();
    let (at, with) = started(trace, at);
    let b = repo.journal_record(step(session, n, None)).unwrap();
    let (_, without) = started(trace, at);
    (vec![a, b], vec![with, without])
}

/// An event as the comparison sees it: no time, no session, and the snapshot commit (whose id has its time) as
/// its tree and parents.
fn norm(dir: &Path, e: &Event) -> Value {
    let mut v = serde_json::to_value(e).unwrap();
    let o = v.as_object_mut().unwrap();
    o.remove("time");
    o.remove("session");
    if let Some(s) = e.snapshot.as_deref() {
        o.insert(
            "snapshot".into(),
            json!({ "tree": git(dir, &["rev-parse", &format!("{s}^{{tree}}")]),
            "parents": git(dir, &["rev-parse", &format!("{s}^@")]) }),
        );
    }
    v
}

fn assert_limits(steps: &[Vec<String>], snap_max: usize) {
    assert!(steps[0].len() <= snap_max, "step with a snapshot started {:?}", steps[0]);
    assert!(steps[1].len() <= 1, "step without a snapshot started {:?}", steps[1]);
}

#[test]
fn a_turn_starts_at_most_three_git_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    // the first step in a worktree lists the tracked `snapshot_ignore` folders once; later ones read that
    turn(&dir, &trace, "warm", 0);
    for (session, n) in [("s", 1), ("s", 2), ("other", 3)] {
        let (_, steps) = turn(&dir, &trace, session, n);
        assert_limits(&steps, 3);
        assert!(steps[0].iter().all(|a| !a.starts_with("cat-file") && !a.starts_with("ls-files")), "{steps:?}");
    }
    // the index changed (a commit): `ls-files` runs again, once
    git(&dir, &["commit", "-qam", "edit"]);
    let (_, steps) = turn(&dir, &trace, "s", 4);
    assert!(steps[0].iter().any(|a| a.starts_with("ls-files")), "{steps:?}");
    let (_, steps) = turn(&dir, &trace, "s", 5);
    assert_limits(&steps, 3);
    // and the steps are those git reads give
    let steps = same_both_ways(&dir, &trace, 6);
    assert_limits(&steps, 3);
}

#[test]
fn a_linked_worktree_reads_its_own_head() {
    let tmp = tempfile::tempdir().unwrap();
    let main = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    let dir = tmp.path().join("linked");
    git(&main, &["worktree", "add", "-q", "-b", "side", dir.to_str().unwrap()]);
    std::fs::write(dir.join("docs/side.md"), "side\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "side"]);
    same_both_ways(&dir, &trace, 1);
    let steps = same_both_ways(&dir, &trace, 2);
    assert_limits(&steps, 3);
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let e = repo.journal("a").unwrap().into_iter().find(|e| e.snapshot.is_some()).unwrap();
    assert_eq!(e.branch.as_deref(), Some("side"));
    assert_eq!(git(&dir, &["rev-parse", &format!("{}^", e.snapshot.unwrap())]), git(&dir, &["rev-parse", "side"]));
    // the linked worktree snapshotted from the main one: its HEAD, the repository's journal
    let repo = Repo::open(&main, opts(&trace)).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() { side(); }\n").unwrap();
    let (at, _) = started(&trace, 0);
    let fast = repo.journal_record(step("m", 1, Some(&dir))).unwrap();
    let (_, with) = started(&trace, at);
    assert!(with.len() <= 3, "{with:?}");
    force_git_reads(true);
    let old = repo.journal_record(step("n", 1, Some(&dir))).unwrap();
    force_git_reads(false);
    assert_eq!(norm(&dir, &fast), norm(&dir, &old));
    assert_eq!(fast.branch.as_deref(), Some("side"));
}

/// Steps in session `a` the fast way and in `b` forced onto git, on the same worktree: the same events and trees.
fn same_both_ways(dir: &Path, trace: &Path, n: usize) -> Vec<Vec<String>> {
    let (fast, steps) = turn(dir, trace, "a", n);
    force_git_reads(true);
    let repo = Repo::open(dir, opts(trace)).unwrap();
    let slow: Vec<Event> =
        [step("b", n, Some(dir)), step("b", n, None)].into_iter().map(|s| repo.journal_record(s).unwrap()).collect();
    force_git_reads(false);
    for (f, s) in fast.iter().zip(&slow) {
        assert_eq!(norm(dir, f), norm(dir, s));
    }
    steps
}

#[test]
fn a_sparse_worktree_gives_the_same_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    git(&dir, &["sparse-checkout", "set", "--cone", "src"]);
    assert!(!dir.join("docs/guide.md").exists());
    same_both_ways(&dir, &trace, 1);
    for n in 2..4 {
        let steps = same_both_ways(&dir, &trace, n);
        assert_limits(&steps, 4);
    }
    // the files outside the cone are in the snapshot, as in the index
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let last = repo.journal("a").unwrap().into_iter().filter_map(|e| e.tree).next_back().unwrap();
    let files = git(&dir, &["ls-tree", "-r", "--name-only", &last]);
    assert!(files.lines().any(|f| f == "docs/guide.md"), "{files}");
}

#[test]
fn after_gc_git_reads_give_the_same_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    same_both_ways(&dir, &trace, 1);
    git(&dir, &["gc", "-q", "--prune=now"]);
    let git_dir = dir.join(".git");
    assert!(!git_dir.join("refs/spruce/journal/a").exists(), "gc packs the journal refs");
    assert!(std::fs::read_to_string(git_dir.join("packed-refs")).unwrap().contains("refs/spruce/journal/a"));
    let steps = same_both_ways(&dir, &trace, 2);
    // the tip is a packed object: git reads it
    assert!(steps[0].iter().any(|a| a.starts_with("cat-file")), "{steps:?}");
    // the new tip is loose again
    let steps = same_both_ways(&dir, &trace, 3);
    assert_limits(&steps, 3);
    // a journal that starts after gc: HEAD's commit is packed, git reads its tree
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let first = repo.journal_record(step("c", 1, Some(&dir))).unwrap();
    force_git_reads(true);
    let old = repo.journal_record(step("d", 1, Some(&dir))).unwrap();
    force_git_reads(false);
    assert_eq!(norm(&dir, &first), norm(&dir, &old));
    assert_eq!(first.changed, first.tree != Some(git(&dir, &["rev-parse", "HEAD^{tree}"])));
}

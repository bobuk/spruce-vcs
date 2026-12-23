//! What one journal turn costs in git processes: `Repo::open`, a step with a snapshot after a file was edited, a
//! step without one. In a usual repository none starts git: `Repo::open` keeps what `rev-parse` and `config -l`
//! said, the tip and HEAD are read from the files, the snapshot is taken in process (`snapshot.rs`) and the
//! journal ref moved by its files. Where spruce cannot be sure of the same result (a sparse worktree, attributes
//! that convert files, `core.autocrlf`, a nested repository, a packed tip after `git gc`), git does it as before,
//! with the same steps.
//!
//! Processes are counted with `GIT_TRACE2_EVENT` (one `"event":"start"` line per git process).

use serde_json::{Value, json};
use spruce_vcs_core::journal::{Event, force_git_reads};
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
    settle();
    dir
}

/// `Repo::open` trusts a kept config only when its files were written a little before it read them (a write in
/// the same clock tick could hide): wait that long after a config change.
fn settle() {
    std::thread::sleep(std::time::Duration::from_millis(40));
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
/// processes of each step (and of the open, last).
fn turn(dir: &Path, trace: &Path, session: &str, n: usize) -> (Vec<Event>, Vec<Vec<String>>) {
    let (at, _) = started(trace, 0);
    let repo = Repo::open(dir, opts(trace)).unwrap();
    let (at, open) = started(trace, at);
    std::fs::write(dir.join("src/main.rs"), format!("fn main() {{ println!(\"{n}\"); }}\n")).unwrap();
    let a = repo.journal_record(step(session, n, Some(dir))).unwrap();
    let (at, with) = started(trace, at);
    let b = repo.journal_record(step(session, n, None)).unwrap();
    let (_, without) = started(trace, at);
    (vec![a, b], vec![with, without, open])
}

/// An event as the comparison sees it: no time, no session, no id (each step has its own), and the snapshot commit (whose id has its time) as
/// its tree and parents.
fn norm(dir: &Path, e: &Event) -> Value {
    let mut v = serde_json::to_value(e).unwrap();
    let o = v.as_object_mut().unwrap();
    o.remove("time");
    o.remove("session");
    assert!(o.remove("id").is_some_and(|id| id.as_str().is_some_and(|id| id.len() == 32)));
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
    assert!(steps[1].is_empty(), "step without a snapshot started {:?}", steps[1]);
}

/// No git process at all: the open, the step with a snapshot, the step without.
fn assert_none(steps: &[Vec<String>]) {
    assert!(steps.iter().all(Vec::is_empty), "git processes (with a snapshot, without, open): {steps:?}");
}

#[test]
fn a_turn_starts_no_git_process() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    // the first open reads the repository's files (`gitfiles`), the first step HEAD's tree: no git either
    let (_, first) = turn(&dir, &trace, "warm", 0);
    assert_none(&first);
    for (session, n) in [("s", 1), ("s", 2), ("other", 3)] {
        let (_, steps) = turn(&dir, &trace, session, n);
        assert_none(&steps);
    }
    // the index changed (a commit): the tracked `snapshot_ignore` folders are read from it, still no git
    git(&dir, &["commit", "-qam", "edit"]);
    let (_, steps) = turn(&dir, &trace, "s", 4);
    assert_none(&steps);
    // a config change: the next open sees it, from the files, with no git
    git(&dir, &["config", "spruce.remote", "upstream"]);
    settle();
    let (at, _) = started(&trace, 0);
    let repo = Repo::open(&dir, Options { main: None, ..opts(&trace) }).unwrap();
    assert_eq!(repo.main_ref(), "refs/remotes/upstream/main");
    assert_eq!(started(&trace, at).1, Vec::<String>::new(), "an open after a config change");
    let (_, steps) = turn(&dir, &trace, "s", 5);
    assert_none(&steps);
    let (_, steps) = turn(&dir, &trace, "s", 6);
    assert_none(&steps);
    // and the steps are those git gives (the same private index, taken in turns by both)
    let steps = same_both_ways(&dir, &trace, 7);
    assert_none(&steps);
    let steps = same_both_ways(&dir, &trace, 8);
    assert_none(&steps);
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
    assert_none(&steps);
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
    assert!(with.is_empty(), "{with:?}");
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
        // git takes the snapshot (`config core.sparseCheckout`, `ls-files --others` for the path rules, `add`,
        // `write-tree`); the ref moves in process
        assert!(steps[0].iter().any(|a| a.starts_with("add")), "{steps:?}");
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
    assert_none(&steps);
    // a journal that starts after gc: HEAD's commit is packed, git reads its tree
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let first = repo.journal_record(step("c", 1, Some(&dir))).unwrap();
    force_git_reads(true);
    let old = repo.journal_record(step("d", 1, Some(&dir))).unwrap();
    force_git_reads(false);
    assert_eq!(norm(&dir, &first), norm(&dir, &old));
    assert_eq!(first.changed, first.tree != Some(git(&dir, &["rev-parse", "HEAD^{tree}"])));
}

/// A case the snapshot leaves to git: the first steps and the later ones are those git gives, and git takes the
/// snapshot (`add`).
fn through_git(dir: &Path, trace: &Path) {
    same_both_ways(dir, trace, 1);
    for n in 2..4 {
        let steps = same_both_ways(dir, trace, n);
        assert!(steps[0].iter().any(|a| a.starts_with("add")), "{steps:?}");
        assert!(steps[1].is_empty(), "{steps:?}");
    }
}

#[test]
fn attributes_that_convert_files_go_to_git() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    git(&dir, &["config", "filter.up.clean", "tr a-z A-Z"]);
    std::fs::write(dir.join(".gitattributes"), "*.up filter=up\n*.txt text\n").unwrap();
    std::fs::write(dir.join("docs/a.up"), "shout\n").unwrap();
    std::fs::write(dir.join("docs/b.txt"), "one\r\ntwo\r\n").unwrap();
    settle();
    through_git(&dir, &trace);
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let tree = repo.journal("a").unwrap().into_iter().filter_map(|e| e.tree).next_back().unwrap();
    assert_eq!(git(&dir, &["cat-file", "-p", &format!("{tree}:docs/a.up")]), "SHOUT");
    assert_eq!(git(&dir, &["cat-file", "-p", &format!("{tree}:docs/b.txt")]), "one\ntwo");
}

#[test]
fn autocrlf_goes_to_git() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    git(&dir, &["config", "core.autocrlf", "input"]);
    std::fs::write(dir.join("docs/crlf.md"), "a\r\nb\r\n").unwrap();
    settle();
    through_git(&dir, &trace);
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let tree = repo.journal("a").unwrap().into_iter().filter_map(|e| e.tree).next_back().unwrap();
    assert_eq!(git(&dir, &["cat-file", "-p", &format!("{tree}:docs/crlf.md")]), "a\nb");
}

#[test]
fn a_nested_repository_goes_to_git() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    let nested = dir.join("tools/nested");
    std::fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "-q", "-b", "main"]);
    git(&nested, &["commit", "-q", "--allow-empty", "-m", "nested"]);
    through_git(&dir, &trace);
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let tree = repo.journal("a").unwrap().into_iter().filter_map(|e| e.tree).next_back().unwrap();
    let entry = git(&dir, &["ls-tree", &tree, "tools/nested"]);
    assert!(entry.starts_with("160000 commit"), "{entry}");
}

/// The journal ref moved in process writes a reflog only when git would (`core.logAllRefUpdates = always`, or a
/// log there already), with git's line: old, new, committer, time, message.
#[test]
fn the_reflog_is_written_when_git_would() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    let logs = dir.join(".git/logs/refs/spruce/journal");
    turn(&dir, &trace, "plain", 1);
    assert!(!logs.join("plain").exists(), "no reflog for refs/spruce by default");
    git(&dir, &["config", "core.logAllRefUpdates", "always"]);
    settle();
    let (fast, steps) = turn(&dir, &trace, "fast", 1);
    // the open reads the changed config again; the steps start no git
    assert_limits(&steps, 0);
    force_git_reads(true);
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    for s in [step("slow", 1, Some(&dir)), step("slow", 1, None)] {
        repo.journal_record(s).unwrap();
    }
    force_git_reads(false);
    let shape = |session: &str| -> Vec<String> {
        let text = std::fs::read_to_string(logs.join(session)).unwrap();
        // `<old> <new> <name> <email> <seconds> <zone>\t<message>`: the ids and the second vary
        text.lines()
            .map(|l| {
                let (head, msg) = l.split_once('\t').unwrap();
                let f: Vec<&str> = head.split(' ').collect();
                let old = if f[0].bytes().all(|b| b == b'0') { "zero" } else { "id" };
                format!("{old} {} {} {} {msg}", f[2], f[3], f[f.len() - 1])
            })
            .collect()
    };
    assert_eq!(shape("fast"), shape("slow"));
    assert_eq!(shape("fast").len(), 2);
    let tip = git(&dir, &["rev-parse", "refs/spruce/journal/fast"]);
    assert_eq!(fast.len(), 2);
    let last = std::fs::read_to_string(logs.join("fast")).unwrap();
    assert!(last.lines().last().unwrap().split(' ').nth(1) == Some(tip.as_str()), "{last}");
    // a log that exists is appended to, as git does, with the config back to its default
    git(&dir, &["config", "--unset", "core.logAllRefUpdates"]);
    settle();
    turn(&dir, &trace, "fast", 2);
    assert_eq!(shape("fast").len(), 4);
}

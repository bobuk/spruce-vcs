//! `slot::reuse` against the path CM ran before (CM 1633c35: cm-git `release_branch`, `reuse_slot`, and
//! `spruce_life::run_started` writing the record with `Spruce::write_adopt`). Each case builds two identical
//! repositories with slots (worktrees), takes one through the old git commands and its twin through `slot::reuse`, and
//! compares HEAD, the branch, the index, the files, the record, `git status --porcelain --ignored` and the other
//! slots. Git processes are counted from `GIT_TRACE2_EVENT`: one `start` event per process.

use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::slot::{self, Reuse, Reused};
use spruce_vcs_core::{Identity, JournalPush, Main, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Git config of the machine is not read: only what the test sets.
fn isolated() -> Vec<(String, String)> {
    vec![("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()), ("GIT_CONFIG_NOSYSTEM".into(), "1".into())]
}

/// Setup commands commit with fixed names and dates: the twins get the same commit ids.
fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Seeder")
        .env("GIT_AUTHOR_EMAIL", "seeder@example.com")
        .env("GIT_COMMITTER_NAME", "Seeder")
        .env("GIT_COMMITTER_EMAIL", "seeder@example.com")
        .env("GIT_AUTHOR_DATE", "1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .env("GIT_EDITOR", "true")
        .output()
        .unwrap()
}

fn git_ok(dir: &Path, args: &[&str]) -> Option<String> {
    let out = run(dir, args);
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A clone with slots: `repo` (the person's clone, on main), `slots/0` on `cm/old` (the last Ticket, one commit
/// ahead), `slots/1` detached at main. Branches: `main` (two commits), `cm/t` (main~1 plus a commit), `side` (a commit
/// on main that conflicts with `cm/old` and `cm/t`). `None` when git cannot make the ref format.
struct World {
    repo: PathBuf,
    slots: PathBuf,
}

impl World {
    fn slot(&self, k: usize) -> PathBuf {
        self.slots.join(k.to_string())
    }
}

fn world(root: &Path, ref_format: Option<&str>) -> Option<World> {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let mut init = vec!["init", "-q", "-b", "main"];
    let fmt = ref_format.map(|f| format!("--ref-format={f}"));
    if let Some(f) = &fmt {
        init.push(f);
    }
    git_ok(&repo, &init)?;
    write(&repo.join("Cargo.toml"), "[package]\nname = \"x\"\n");
    write(&repo.join("src/a.rs"), "fn a() {}\n");
    write(&repo.join("shared.txt"), "one\n");
    write(&repo.join(".gitignore"), "target/\n*.log\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "seed"]);
    git(&repo, &["branch", "cm/t"]);
    write(&repo.join("src/a.rs"), "fn a() { 1; }\n");
    write(&repo.join("src/b.rs"), "fn b() {}\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "main moves"]);
    let wt = |branch: &str, file: &str, text: &str| {
        git(&repo, &["switch", "-q", branch]);
        write(&repo.join(file), text);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", &format!("{branch} work")]);
    };
    git(&repo, &["branch", "cm/old"]);
    git(&repo, &["branch", "side"]);
    wt("cm/old", "shared.txt", "old\n");
    git(&repo, &["switch", "-q", "cm/old"]);
    write(&repo.join("old.txt"), "old ticket\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "cm/old more"]);
    wt("cm/t", "shared.txt", "t\n");
    wt("side", "shared.txt", "side\n");
    git(&repo, &["switch", "-q", "main"]);
    let slots = root.join("slots");
    std::fs::create_dir_all(&slots).unwrap();
    git(&repo, &["worktree", "add", "-q", slots.join("0").to_str().unwrap(), "cm/old"]);
    git(&repo, &["worktree", "add", "-q", "--detach", slots.join("1").to_str().unwrap(), "main"]);
    Some(World { repo, slots })
}

/// What a Run leaves in a slot: a changed tracked file, a new file, ignored build output.
fn dirty(slot: &Path) {
    write(&slot.join("src/a.rs"), "fn a() { changed by the last run(); }\n");
    write(&slot.join("notes.md"), "scratch\n");
    write(&slot.join("target/debug/out.bin"), "bin\n");
    write(&slot.join("run.log"), "log\n");
    write(&slot.join("keep-me/cache.db"), "warm\n");
}

fn identity() -> Identity {
    Identity { name: "CM".into(), email: "cm@example.com".into(), signing_key: None }
}

/// The options cm-git opens a clone with, tracing git into `trace`.
fn cm_options(trace: &Path) -> Options {
    let mut env = isolated();
    env.push(("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into_owned()));
    Options {
        identity: Some(identity()),
        git_env: env,
        journal_push: Some(JournalPush::Metadata),
        main: Some(Main::Local("main".into())),
        cwd: None,
        agent: None,
        local_records: false,
    }
}

/// A git command as cm-git's `Git` runs it (the test's isolation, traced).
fn cm_git(dir: &Path, trace: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_TRACE2_EVENT", trace)
        .output()
        .unwrap();
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).to_string())
    }
}

/// cm-git `settle.rs` `state_files` + `settle_slot`.
fn cm_settle(slot: &Path, trace: &Path) {
    let names = ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD"];
    let mut args = vec!["rev-parse"];
    for n in names {
        args.extend(["--git-path", n]);
    }
    let out = cm_git(slot, trace, &args).unwrap();
    let p: Vec<PathBuf> = out.lines().map(|l| slot.join(l)).collect();
    let rebase = p[1].is_dir() || (p[2].is_dir() && !p[2].join("applying").exists());
    let reset = if rebase {
        let refused = cm_git(slot, trace, &["rebase", "--abort"]).is_err();
        if refused {
            let _ = cm_git(slot, trace, &["rebase", "--quit"]);
        }
        refused
    } else if p[0].is_file() {
        cm_git(slot, trace, &["merge", "--abort"]).is_err()
    } else if p[3].is_file() {
        let _ = cm_git(slot, trace, &["cherry-pick", "--quit"]);
        true
    } else if p[4].is_file() {
        let _ = cm_git(slot, trace, &["revert", "--quit"]);
        true
    } else {
        return;
    };
    if reset {
        cm_git(slot, trace, &["reset", "-q", "--hard", "HEAD"]).unwrap();
    }
}

/// cm-git `rebasing_branch`.
fn cm_rebasing(slot: &Path, trace: &Path) -> Option<String> {
    let out = cm_git(slot, trace, &["rev-parse", "--git-path", "rebase-merge", "--git-path", "rebase-apply"]).ok()?;
    out.lines()
        .filter_map(|d| std::fs::read_to_string(slot.join(d).join("head-name")).ok())
        .map(|s| s.trim().to_string())
        .find(|s| s.starts_with("refs/heads/"))
}

/// The old path: cm-git `release_branch`, `reuse_slot`, then `spruce_life::run_started` (`Spruce::adopt`).
fn old_path(w: &World, slot: &Path, branch: &str, start: &str, keep: &[&str], trace: &Path) {
    // release_branch
    cm_git(&w.repo, trace, &["worktree", "prune"]).unwrap();
    let real = w.slots.canonicalize().unwrap();
    let full = format!("refs/heads/{branch}");
    let wanted = format!("branch {full}");
    let list = cm_git(&w.repo, trace, &["worktree", "list", "--porcelain"]).unwrap();
    for entry in list.split("\n\n") {
        let mut lines = entry.lines();
        let Some(path) = lines.next().and_then(|l| l.strip_prefix("worktree ")) else { continue };
        let path = Path::new(path);
        if !(path.starts_with(&w.slots) || path.starts_with(&real)) {
            continue;
        }
        if lines.any(|l| l == wanted) || cm_rebasing(path, trace).as_deref() == Some(full.as_str()) {
            cm_settle(path, trace);
            cm_git(path, trace, &["switch", "-q", "--detach"]).unwrap();
        }
    }
    // reuse_slot
    cm_settle(slot, trace);
    cm_git(slot, trace, &["switch", "-q", "--force", "-C", branch, start]).unwrap();
    let mut args = vec!["clean", "-q", "-d", "-x", "--force", "--force"];
    for k in keep {
        args.extend(["-e", k]);
    }
    cm_git(slot, trace, &args).unwrap();
    // run_started: base = the start resolved in the clone, then `adopt` (`write_adopt` when there is no record)
    let base = git(&w.repo, &["rev-parse", start]);
    let r = Repo::open(&w.repo, cm_options(trace)).unwrap();
    if r.branch(branch).is_ok() {
        return;
    }
    let head = r.local_head(branch).unwrap();
    let base = r.git.rev(&format!("{base}^{{commit}}")).unwrap();
    let m = BranchMeta {
        format: meta::FORMAT,
        name: branch.to_string(),
        author: r.user(),
        created: spruce_vcs_core::util::now(),
        base,
        status: Status::Open,
        head: head.clone(),
        external_id: Some(format!("{branch}#01")),
        description: "Title\n\nText".trim().to_string(),
        ..Default::default()
    };
    let c = meta::write(&r.git, &m, std::slice::from_ref(&head), "adopt").unwrap();
    r.update_local(&[RefUpdate { src: Some(c), dst: meta::meta_ref(branch), expect: None }]).unwrap();
}

fn request(w: &World, slot: &Path, branch: &str, start: &str, keep: &[&str], trace: &Path) -> Reuse {
    let mut env = isolated();
    env.extend(EXTRA_ENV.with(|e| e.borrow().clone()));
    env.push(("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into_owned()));
    Reuse {
        slot: slot.to_path_buf(),
        slots: Some(w.slots.clone()),
        branch: branch.into(),
        start: start.into(),
        keep: keep.iter().map(|s| s.to_string()).collect(),
        external_id: Some(format!("{branch}#01")),
        description: "Title\n\nText\n".into(),
        identity: Some(identity()),
        git_env: env,
    }
}

thread_local! {
    /// More variables for `slot::reuse` in this test thread.
    static EXTRA_ENV: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(vec![]) };
}

fn new_path(w: &World, slot: &Path, branch: &str, start: &str, keep: &[&str], trace: &Path) -> Reused {
    slot::reuse(&request(w, slot, branch, start, keep, trace)).unwrap()
}

/// The argv of every git process in a trace2 event file.
fn starts(trace: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    text.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["event"] == "start")
        .map(|v| v["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap_or_default().to_string()).collect())
        .collect()
}

/// The git subcommand of an argv (`-c key=value` pairs skipped).
fn sub(argv: &[String]) -> &str {
    let mut i = 1;
    while argv.get(i).is_some_and(|a| a == "-c") {
        i += 2;
    }
    argv.get(i).map(String::as_str).unwrap_or_default()
}

fn subcommands(trace: &Path) -> Vec<String> {
    starts(trace).iter().map(|a| sub(a).to_string()).collect()
}

/// Every file of a worktree but `.git`, with its content.
fn tree_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            if rel == ".git" {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                walk(base, &p, out);
            } else {
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The record of `branch` without its time (as TOML), and its commit's parents, people and message.
fn record(dir: &Path, branch: &str) -> Option<(String, String)> {
    let r = Repo::open(dir, cm_options(&dir.join("../read.json"))).unwrap();
    let (mut m, c) = meta::read(&r.git, branch).unwrap()?;
    m.created = String::new();
    let raw = git(dir, &["cat-file", "commit", &c]);
    let head: Vec<&str> = raw.lines().take_while(|l| !l.is_empty()).collect();
    let parents: Vec<&str> = head.iter().filter(|l| l.starts_with("parent ")).copied().collect();
    let who: Vec<String> = head
        .iter()
        .filter(|l| l.starts_with("author ") || l.starts_with("committer "))
        .map(|l| l.rsplitn(3, ' ').nth(2).unwrap().to_string())
        .collect();
    Some((toml::to_string(&m).unwrap(), format!("{parents:?} {who:?} {}", raw.split_once("\n\n").unwrap().1)))
}

/// What the old path and `slot::reuse` must agree on, for slot `k` and branch `branch`.
#[derive(Debug, PartialEq)]
struct State {
    head: String,
    symref: Option<String>,
    branch: Option<String>,
    index: String,
    files: Vec<(String, Vec<u8>)>,
    status: String,
    record: Option<(String, String)>,
    /// Each slot: its HEAD (symbolic or detached), its operation files.
    slots: Vec<(String, Vec<String>)>,
    branches: String,
}

fn state(w: &World, k: usize, branch: &str) -> State {
    let slot = w.slot(k);
    let mut slots = vec![];
    for i in 0..2 {
        let s = w.slot(i);
        let head = git_ok(&s, &["symbolic-ref", "-q", "HEAD"]).unwrap_or_else(|| git(&s, &["rev-parse", "HEAD"]));
        let gd = PathBuf::from(git(&s, &["rev-parse", "--absolute-git-dir"]));
        let ops = ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD"]
            .iter()
            .filter(|n| gd.join(n).exists())
            .map(|n| n.to_string())
            .collect();
        slots.push((head, ops));
    }
    State {
        head: git(&slot, &["rev-parse", "HEAD"]),
        symref: git_ok(&slot, &["symbolic-ref", "-q", "HEAD"]),
        branch: git_ok(&slot, &["rev-parse", "-q", "--verify", &format!("refs/heads/{branch}")]),
        index: git(&slot, &["ls-files", "-s"]),
        files: tree_files(&slot),
        status: git(&slot, &["status", "--porcelain", "--ignored"]),
        record: record(&slot, branch),
        slots,
        branches: git(&slot, &["for-each-ref", "--format=%(refname) %(objectname)", "refs/heads"]),
    }
}

/// Builds the twins, prepares both with `setup`, runs the old path on one and `slot::reuse` on the other, and checks
/// they agree. Returns the git processes of `slot::reuse` and what it said.
fn twins(
    name: &str,
    ref_format: Option<&str>,
    setup: impl Fn(&World),
    k: usize,
    branch: &str,
    start: &str,
    keep: &[&str],
) -> Option<(Vec<Vec<String>>, Reused)> {
    let tmp = tempfile::tempdir().unwrap();
    let a = world(&tmp.path().join("old"), ref_format)?;
    let b = world(&tmp.path().join("new"), ref_format)?;
    setup(&a);
    setup(&b);
    let old_trace = tmp.path().join("old.json");
    old_path(&a, &a.slot(k), branch, start, keep, &old_trace);
    let trace = tmp.path().join("new.json");
    let got = new_path(&b, &b.slot(k), branch, start, keep, &trace);
    let (sa, sb) = (state(&a, k, branch), state(&b, k, branch));
    assert_eq!(sa, sb, "{name}: old path and slot::reuse differ");
    // clean but for the kept paths
    for line in sb.status.lines() {
        assert!(keep.iter().any(|p| line[3..].starts_with(p.trim_matches('/'))), "{name}: {line} left in the slot");
    }
    assert_eq!(sb.symref.as_deref(), Some(format!("refs/heads/{branch}").as_str()), "{name}");
    assert_eq!(got.head, sb.head, "{name}");
    eprintln!("{name}: old path {} git processes, slot::reuse {:?}", starts(&old_trace).len(), subcommands(&trace));
    Some((starts(&trace), got))
}

fn at_most_three(name: &str, procs: &[Vec<String>]) {
    assert!(procs.len() <= 3, "{name}: {} git processes: {procs:?}", procs.len());
}

#[test]
fn plain_repeat() {
    let (procs, got) = twins("plain", None, |w| dirty(&w.slot(0)), 0, "cm/new", "main", &[]).unwrap();
    at_most_three("plain", &procs);
    let subs: Vec<&str> = procs.iter().map(|a| sub(a)).collect();
    assert_eq!(subs, ["update-ref", "switch", "clean"]);
    assert!(got.by_files && got.record.is_some() && got.freed.is_empty() && got.settled.is_empty());
}

#[test]
fn untracked_ignored_and_kept_files() {
    let setup = |w: &World| {
        dirty(&w.slot(0));
        write(&w.slot(0).join(".cache/x"), "c\n");
        write(&w.slot(0).join("deep/er/new.txt"), "n\n");
    };
    let (procs, _) = twins("keep", None, setup, 0, "cm/new", "main", &["keep-me/", ".cache"]).unwrap();
    at_most_three("keep", &procs);
}

#[test]
fn unfinished_merge() {
    let setup = |w: &World| {
        let s = w.slot(0);
        assert!(git_ok(&s, &["merge", "-q", "--no-edit", "side"]).is_none(), "the merge conflicts");
        assert!(s.join("shared.txt").exists());
        write(&s.join("run.log"), "log\n");
    };
    let (_, got) = twins("merge", None, setup, 0, "cm/new", "main", &[]).unwrap();
    assert_eq!(got.settled.len(), 1);
    assert_eq!(got.settled[0].op, slot::SlotOp::Merge);
}

#[test]
fn unfinished_rebase() {
    let setup = |w: &World| {
        let s = w.slot(0);
        assert!(git_ok(&s, &["rebase", "-q", "side"]).is_none(), "the rebase conflicts");
        let gd = PathBuf::from(git(&s, &["rev-parse", "--absolute-git-dir"]));
        assert!(gd.join("rebase-merge").is_dir());
    };
    let (_, got) = twins("rebase", None, setup, 0, "cm/new", "main", &[]).unwrap();
    assert_eq!(got.settled[0].op, slot::SlotOp::Rebase);
}

#[test]
fn branch_checked_out_in_another_slot() {
    // slot 1 has the Ticket's branch (its last Run was there); slot 0 takes it, from the branch itself
    let setup = |w: &World| {
        git(&w.slot(1), &["switch", "-q", "cm/t"]);
        write(&w.slot(1).join("notes.md"), "left\n");
        dirty(&w.slot(0));
    };
    let (procs, got) = twins("held", None, setup, 0, "cm/t", "cm/t", &[]).unwrap();
    at_most_three("held", &procs);
    assert_eq!(got.freed.len(), 1);
}

#[test]
fn branch_held_by_a_rebase_in_another_slot() {
    let setup = |w: &World| {
        git(&w.slot(1), &["switch", "-q", "cm/t"]);
        assert!(git_ok(&w.slot(1), &["rebase", "-q", "side"]).is_none(), "the rebase conflicts");
    };
    let (_, got) = twins("held-rebase", None, setup, 0, "cm/t", "cm/t", &[]).unwrap();
    assert_eq!(got.settled.len(), 1);
    assert_eq!(got.freed.len(), 1);
}

#[test]
fn branch_already_exists() {
    // the branch exists with no record (a branch from before spruce mode): it moves to the start, gets a record
    let (procs, got) = twins("exists", None, |w| dirty(&w.slot(0)), 0, "cm/t", "main", &[]).unwrap();
    at_most_three("exists", &procs);
    assert!(got.record.is_some());
    // the same slot again for the same Ticket: the branch has its record, which stays
    let setup = |w: &World| {
        old_path(w, &w.slot(0), "cm/t", "cm/t", &[], &w.repo.join("../setup.json"));
        dirty(&w.slot(0));
    };
    let (procs, got) = twins("exists-record", None, setup, 0, "cm/t", "cm/t", &[]).unwrap();
    at_most_three("exists-record", &procs);
    assert!(got.record.is_none());
    // the slot is on the branch already and the branch moves: HEAD follows it, the index and the files too
    let setup = |w: &World| {
        git(&w.slot(0), &["switch", "-q", "cm/t"]);
        dirty(&w.slot(0));
    };
    let (procs, _) = twins("exists-here", None, setup, 0, "cm/t", "main", &[]).unwrap();
    at_most_three("exists-here", &procs);
}

#[test]
fn a_stale_worktree_record_gives_the_branch_up() {
    // a slot folder removed by hand: git still counts its HEAD until `worktree prune`
    let setup = |w: &World| {
        let gone = w.slots.join("../gone");
        git(&w.repo, &["worktree", "add", "-q", gone.to_str().unwrap(), "cm/t"]);
        std::fs::remove_dir_all(&gone).unwrap();
        dirty(&w.slot(0));
    };
    let (procs, got) = twins("stale", None, setup, 0, "cm/t", "main", &[]).unwrap();
    at_most_three("stale", &procs);
    assert_eq!(got.freed.len(), 1);
}

#[test]
fn branch_checked_out_outside_the_slots_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), None).unwrap();
    git(&w.repo, &["switch", "-q", "cm/t"]);
    let before = git(&w.repo, &["rev-parse", "cm/t"]);
    let e = slot::reuse(&request(&w, &w.slot(0), "cm/t", "main", &[], &tmp.path().join("t.json"))).unwrap_err();
    assert_eq!(e.slug, "branch_checked_out");
    assert_eq!(git(&w.repo, &["rev-parse", "cm/t"]), before);
}

#[test]
fn reftable_goes_through_git_with_the_same_result() {
    let Some((procs, got)) = twins("reftable", Some("reftable"), |w| dirty(&w.slot(0)), 0, "cm/new", "main", &[])
    else {
        eprintln!("skipped: this git cannot create a reftable repository");
        return;
    };
    assert!(!got.by_files);
    assert!(procs.iter().any(|a| sub(a) == "switch"), "{procs:?}");
}

#[test]
fn signing_keeps_the_record_in_process() {
    // `git commit-tree` does not sign without `-S`: the record is the unsigned one the old path writes, with no
    // git process (no `hash-object`, `mktree` or `commit-tree`), whatever the key
    let setup = |w: &World| {
        git(&w.repo, &["config", "commit.gpgsign", "true"]);
        git(&w.repo, &["config", "user.signingkey", "/nonexistent/key"]);
        dirty(&w.slot(0));
    };
    let (procs, got) = twins("gpgsign", None, setup, 0, "cm/new", "main", &[]).unwrap();
    assert!(got.by_files && got.record.is_some());
    let subs: Vec<&str> = procs.iter().map(|a| sub(a)).collect();
    assert_eq!(subs, ["update-ref", "switch", "clean"]);
    assert!(!procs.iter().any(|a| matches!(sub(a), "hash-object" | "mktree" | "commit-tree")), "{procs:?}");
}

#[test]
fn a_commit_encoding_sends_only_the_records_commit_through_git() {
    let setup = |w: &World| {
        git(&w.repo, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
        dirty(&w.slot(0));
    };
    let (procs, got) = twins("encoding", None, setup, 0, "cm/new", "main", &[]).unwrap();
    assert!(got.by_files && got.record.is_some());
    assert!(procs.iter().any(|a| sub(a) == "commit-tree"), "{procs:?}");
    assert!(!procs.iter().any(|a| matches!(sub(a), "hash-object" | "mktree")), "{procs:?}");
}

#[test]
fn other_git_variables_go_through_git_with_the_same_result() {
    // a variable that changes what git reads (here: replace refs are ignored) is not judged from the files
    EXTRA_ENV.with(|e| e.borrow_mut().push(("GIT_NO_REPLACE_OBJECTS".into(), "1".into())));
    let (procs, got) = twins("env", None, |w| dirty(&w.slot(0)), 0, "cm/new", "main", &[]).unwrap();
    assert!(!got.by_files);
    assert!(procs.iter().any(|a| sub(a) == "switch"), "{procs:?}");
}

#[test]
fn the_main_checkout_is_named_by_its_real_path() {
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), None).unwrap();
    git(&w.repo, &["switch", "-q", "cm/t"]);
    let e = slot::reuse(&request(&w, &w.slot(0), "cm/t", "main", &[], &tmp.path().join("t.json"))).unwrap_err();
    assert_eq!(e.slug, "branch_checked_out");
    let repo = w.repo.canonicalize().unwrap();
    assert!(e.message.contains(&format!("in {}, outside", repo.display())), "{}", e.message);
    assert!(!e.message.contains("worktrees"), "{}", e.message);
}

#[test]
fn a_slot_with_a_relative_gitdir_gives_the_branch_up() {
    // `worktree.useRelativePaths`: `<common>/worktrees/1/gitdir` names the slot from the record's folder
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), None).unwrap();
    git(&w.slot(1), &["switch", "-q", "cm/t"]);
    let record = PathBuf::from(git(&w.slot(1), &["rev-parse", "--absolute-git-dir"]));
    write(&record.join("gitdir"), "../../../../slots/1/.git\n");
    assert_eq!(git(&w.slot(1), &["symbolic-ref", "HEAD"]), "refs/heads/cm/t");
    let got = slot::reuse(&request(&w, &w.slot(0), "cm/t", "main", &[], &tmp.path().join("t.json"))).unwrap();
    assert!(got.by_files);
    assert_eq!(got.freed, [w.slot(1).canonicalize().unwrap()]);
    assert!(git_ok(&w.slot(1), &["symbolic-ref", "-q", "HEAD"]).is_none(), "slot 1 is detached");
    assert_eq!(git(&w.slot(0), &["symbolic-ref", "HEAD"]), "refs/heads/cm/t");
}

#[test]
fn a_signing_key_in_the_identity_keeps_the_record_in_process() {
    // the key of the request reaches git as `GIT_CONFIG_*`, as with `Repo::open`; `git commit-tree` would not sign
    // with it, so the record is written in process, unsigned
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), None).unwrap();
    let trace = tmp.path().join("t.json");
    let mut req = request(&w, &w.slot(0), "cm/new", "main", &[], &trace);
    req.identity = Some(Identity { signing_key: Some("KEY".into()), ..identity() });
    let got = slot::reuse(&req).unwrap();
    assert!(got.by_files && got.record.is_some());
    let procs = starts(&trace);
    assert!(!procs.iter().any(|a| matches!(sub(a), "hash-object" | "mktree" | "commit-tree")), "{procs:?}");
    let (m, c) = {
        let r = Repo::open(&w.slot(0), cm_options(&tmp.path().join("r.json"))).unwrap();
        meta::read(&r.git, "cm/new").unwrap().unwrap()
    };
    assert_eq!(Some(c), got.record);
    assert_eq!(m.base, git(&w.repo, &["rev-parse", "main"]));
}

#[test]
fn a_relative_slot_leaves_worktrees_outside_its_folder() {
    // the slot as `0` from the slots folder, no `slots`: the clone outside it keeps the branch
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), None).unwrap();
    git(&w.repo, &["switch", "-q", "cm/t"]);
    let mut req = request(&w, Path::new("0"), "cm/t", "main", &[], &tmp.path().join("t.json"));
    req.slots = None;
    let back = std::env::current_dir().unwrap();
    std::env::set_current_dir(&w.slots).unwrap();
    let res = slot::reuse(&req);
    std::env::set_current_dir(back).unwrap();
    assert_eq!(res.unwrap_err().slug, "branch_checked_out");
    assert_eq!(git(&w.repo, &["symbolic-ref", "HEAD"]), "refs/heads/cm/t");
}

#[test]
fn through_git_a_branch_outside_the_slots_is_refused() {
    EXTRA_ENV.with(|e| e.borrow_mut().push(("GIT_NO_REPLACE_OBJECTS".into(), "1".into())));
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), None).unwrap();
    git(&w.repo, &["switch", "-q", "cm/t"]);
    let before = git(&w.slot(0), &["rev-parse", "HEAD"]);
    let e = slot::reuse(&request(&w, &w.slot(0), "cm/t", "main", &[], &tmp.path().join("t.json"))).unwrap_err();
    assert_eq!(e.slug, "branch_checked_out");
    assert!(e.message.contains(&w.repo.canonicalize().unwrap().display().to_string()), "{}", e.message);
    assert_eq!(git(&w.repo, &["symbolic-ref", "HEAD"]), "refs/heads/cm/t");
    assert_eq!(git(&w.slot(0), &["symbolic-ref", "HEAD"]), "refs/heads/cm/old");
    assert_eq!(git(&w.slot(0), &["rev-parse", "HEAD"]), before);
}

#[test]
fn through_git_a_head_relative_start_is_the_slot_head_before_the_switch() {
    EXTRA_ENV.with(|e| e.borrow_mut().push(("GIT_NO_REPLACE_OBJECTS".into(), "1".into())));
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), None).unwrap();
    let want = git(&w.slot(0), &["rev-parse", "HEAD~1"]);
    let got = slot::reuse(&request(&w, &w.slot(0), "cm/new", "HEAD~1", &[], &tmp.path().join("t.json"))).unwrap();
    assert!(!got.by_files);
    assert_eq!(got.head, want);
    assert_eq!(git(&w.slot(0), &["rev-parse", "HEAD"]), want);
    let r = Repo::open(&w.slot(0), cm_options(&tmp.path().join("r.json"))).unwrap();
    let (m, _) = meta::read(&r.git, "cm/new").unwrap().unwrap();
    assert_eq!(m.base, want);
    assert_eq!(m.head, want);
}

//! `Repo::journal_record`: the journal written by a program without agent hooks.

use serde_json::json;
use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::ops::{branch, setup, work};
use spruce_vcs_core::{Identity, Options, Repo, Step};
use std::path::{Path, PathBuf};

fn opts() -> Options {
    Options {
        identity: Some(Identity { name: "Runner".into(), email: "runner@example.com".into(), signing_key: None }),
        git_env: vec![
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            // no fsmonitor daemon for test repositories
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
            ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ],
        ..Options::default()
    }
}

/// A repository with a remote, on a task branch; returns (repo, bare remote path).
fn setup_repo(tmp: &Path) -> (Repo, PathBuf) {
    let bare = tmp.join("remote.git");
    let dir = tmp.join("work");
    setup::init(dir.clone(), None, Some(bare.clone()), DEFAULT_CONFIG, opts()).unwrap();
    let repo = Repo::open(&dir, opts()).unwrap();
    branch::start(&repo, vec!["external run".into()], Some("run".into()), false, None).unwrap();
    (repo, bare)
}

fn step(session: &str, n: usize, worktree: Option<&Path>, exclude: &[&str]) -> Step {
    Step {
        session: session.into(),
        kind: "tool".into(),
        summary: format!("step {n}"),
        data: json!({ "run_id": "r-1", "turn": n }),
        worktree: worktree.map(Path::to_path_buf),
        exclude: exclude.iter().map(|s| s.to_string()).collect(),
        ..Step::default()
    }
}

fn files_in(repo: &Repo, commit: &str) -> Vec<String> {
    repo.git.run(&["ls-tree", "-r", "--name-only", commit]).unwrap().lines().map(String::from).collect()
}

#[test]
fn excluded_paths_are_in_no_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let root = repo.root.clone();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::create_dir_all(root.join("build/deep")).unwrap();
    std::fs::write(root.join("keep.txt"), "keep").unwrap();
    // `key.txt`, not `key.pem`: a name the path rules leave out would be out of every snapshot anyway
    std::fs::write(root.join("secret/key.txt"), "k").unwrap();
    std::fs::write(root.join("build/deep/out.bin"), "o").unwrap();
    // a snapshot without exclusions first, so the private index has seen these paths
    let all = repo.journal_record(step("ex", 0, Some(&root), &[])).unwrap();
    assert!(files_in(&repo, all.snapshot.as_ref().unwrap()).contains(&"secret/key.txt".to_string()));
    let mut snaps = vec![];
    for n in 1..=3 {
        std::fs::write(root.join("keep.txt"), format!("keep {n}")).unwrap();
        std::fs::write(root.join("secret/key.txt"), format!("k{n}")).unwrap();
        let e = repo.journal_record(step("ex", n, Some(&root), &["secret", "./build/deep"])).unwrap();
        assert!(e.changed, "keep.txt changed in step {n}");
        snaps.push(e.snapshot.unwrap());
    }
    for s in &snaps {
        let files = files_in(&repo, s);
        assert!(files.contains(&"keep.txt".to_string()), "{files:?}");
        assert!(files.iter().all(|f| !f.starts_with("secret/") && !f.starts_with("build/")), "{files:?}");
    }
    // the same tree again: the snapshot is reused and the step is not "changed"
    let again = repo.journal_record(step("ex", 9, Some(&root), &["secret", "./build/deep"])).unwrap();
    std::fs::write(root.join("secret/key.txt"), "only the excluded file changes").unwrap();
    let same = repo.journal_record(step("ex", 10, Some(&root), &["secret", "./build/deep"])).unwrap();
    assert_eq!(again.snapshot.as_ref(), snaps.last());
    assert_eq!(same.snapshot.as_ref(), snaps.last());
    assert!(!same.changed);
}

#[test]
fn snapshots_leave_the_users_index_and_branch_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let root = repo.root.clone();
    std::fs::write(root.join("staged.txt"), "s").unwrap();
    std::fs::write(root.join("loose.txt"), "l").unwrap();
    repo.git.run(&["add", "staged.txt"]).unwrap();
    let (head, status) = (repo.head(), repo.git.run(&["status", "--porcelain"]).unwrap());
    let e = repo.journal_record(step("idx", 1, Some(&root), &[])).unwrap();
    assert_eq!(repo.head(), head);
    assert_eq!(repo.git.run(&["status", "--porcelain"]).unwrap(), status);
    assert_eq!(e.branch.as_deref(), Some("run"));
    let files = files_in(&repo, e.snapshot.as_ref().unwrap());
    assert!(files.contains(&"staged.txt".to_string()) && files.contains(&"loose.txt".to_string()));
    // the event's metadata and the snapshot's parent
    assert_eq!(e.data["run_id"], "r-1");
    assert_eq!(repo.git.rev(&format!("{}^", e.snapshot.unwrap())), head);
}

#[test]
fn another_worktree_is_snapshotted_from_its_own_files() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let other = tmp.path().join("other");
    repo.git.run(&["worktree", "add", "-q", "-b", "side", &other.to_string_lossy()]).unwrap();
    std::fs::write(other.join("only-there.txt"), "x").unwrap();
    let e = repo.journal_record(step("wt", 1, Some(&other), &[])).unwrap();
    assert_eq!(e.branch.as_deref(), Some("side"));
    assert!(files_in(&repo, e.snapshot.as_ref().unwrap()).contains(&"only-there.txt".to_string()));
    assert!(!repo.root.join("only-there.txt").exists());
}

#[test]
fn two_threads_on_one_session_lose_no_step() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let repo = std::sync::Arc::new(repo);
    let per = 40;
    let handles: Vec<_> = (0..2)
        .map(|t| {
            let repo = repo.clone();
            std::thread::spawn(move || {
                for n in 0..per {
                    let root = repo.root.clone();
                    let snap = (n % 3 == 0).then_some(root.as_path());
                    repo.journal_record(Step { agent: Some(format!("t{t}")), ..step("race", n, snap, &[]) }).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let evs = repo.journal("race").unwrap();
    assert_eq!(evs.len(), 2 * per);
    let seqs: Vec<u64> = evs.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=(2 * per) as u64).collect::<Vec<_>>());
    for t in 0..2 {
        let mine: Vec<u64> =
            evs.iter().filter(|e| e.agent == format!("t{t}")).map(|e| e.data["turn"].as_u64().unwrap()).collect();
        assert_eq!(mine, (0..per as u64).collect::<Vec<_>>(), "thread {t} kept its order");
    }
}

#[test]
fn push_policy_none_keeps_journals_local_and_secrets_are_masked() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, bare) = setup_repo(tmp.path());
    assert_eq!(repo.config.journal.push, "none");
    std::fs::write(repo.root.join("f.txt"), "f").unwrap();
    let e = repo
        .journal_record(Step {
            data: json!({ "input": { "command": "export API_KEY=sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789" } }),
            ..step("np", 1, Some(&repo.root.clone()), &[])
        })
        .unwrap();
    assert!(!e.data.to_string().contains("abcdefghijklmnopqrstuvwxyz0123456789"), "{}", e.data);
    work::commit(&repo, vec![], true, false).unwrap();
    work::push(&repo, false).unwrap();
    assert_eq!(repo.journal_push()["pushed"], false);
    let remote = repo.git.at(&bare).run(&["for-each-ref", "--format=%(refname)", "refs/spruce/"]).unwrap();
    assert!(remote.contains("refs/spruce/branches/task-") && !remote.contains("run"), "{remote}");
    assert!(!remote.contains("refs/spruce/journal"), "{remote}");
    let ls = repo.git.run(&["ls-remote", &bare.to_string_lossy(), "refs/spruce/journal*"]).unwrap();
    assert!(ls.is_empty(), "{ls}");
}

#[test]
fn bad_steps_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    for (s, slug) in [
        (Step { session: String::new(), ..step("x", 0, None, &[]) }, "no_session"),
        (Step { kind: " ".into(), ..step("x", 0, None, &[]) }, "no_kind"),
        (Step { data: json!([1, 2]), ..step("x", 0, None, &[]) }, "bad_data"),
        (step("x", 0, Some(Path::new("/definitely/not/a/worktree")), &[]), "not_a_worktree"),
    ] {
        assert_eq!(repo.journal_record(s).unwrap_err().slug, slug);
    }
}

/// 500 steps with a snapshot each in a repository of ~2000 files. Timing is noise under parallel tests:
/// `cargo test -p spruce-vcs-core --test journal_record -- --ignored --test-threads=1`
#[test]
#[ignore]
fn bench_500_steps_in_2000_files() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let root = repo.root.clone();
    for d in 0..40 {
        let dir = root.join(format!("pkg{d:02}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..50 {
            std::fs::write(dir.join(format!("m{f:02}.rs")), format!("// file {d}/{f}\nfn f() {{}}\n")).unwrap();
        }
    }
    work::commit(&repo, vec![], false, false).unwrap();
    repo.journal_record(step("bench", 0, Some(&root), &[])).unwrap(); // warm the private index
    let mut ms = vec![];
    for n in 1..=500 {
        std::fs::write(root.join(format!("pkg{:02}/m{:02}.rs", n % 40, n % 50)), format!("// edit {n}\n")).unwrap();
        let t = std::time::Instant::now();
        repo.journal_record(step("bench", n, Some(&root), &["target"])).unwrap();
        ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let (median, p90, max) = (ms[ms.len() / 2], ms[ms.len() * 9 / 10], ms[ms.len() - 1]);
    println!("journal_record, 500 steps, 2000 files: median {median:.1} ms, p90 {p90:.1} ms, max {max:.1} ms");
    assert_eq!(repo.journal("bench").unwrap().len(), 501);
    assert!(median < 100.0, "median {median:.1} ms is over 100 ms");
}

#[test]
fn objects_written_directly_are_what_git_would_write() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let odb = repo.odb.clone().expect("sha1 repository");
    let data = b"{\"x\": 1}\n";
    assert_eq!(odb.blob(data).unwrap(), repo.git.hash_blob(data).unwrap());
    let b2 = odb.blob(b"second").unwrap();
    let entries = vec![("z.txt".to_string(), b2.clone()), ("event.json".to_string(), odb.blob(data).unwrap())];
    assert_eq!(odb.tree(&entries).unwrap(), repo.git.mktree(&entries).unwrap());
    for n in 0..3 {
        std::fs::write(repo.root.join("f.txt"), format!("{n}")).unwrap();
        repo.journal_record(step("fsck", n, Some(&repo.root.clone()), &[])).unwrap();
    }
    let c = repo.git.rev("refs/spruce/journal/fsck").unwrap();
    assert_eq!(repo.git.run(&["cat-file", "-t", &c]).unwrap(), "commit");
    assert!(repo.git.run(&["log", "-1", "--format=%an <%ae>", &c]).unwrap() == "Runner <runner@example.com>");
    repo.git.run(&["fsck", "--strict", "--no-dangling"]).unwrap();
}

#[test]
fn readers_see_a_journal_grow_and_be_rewritten() {
    use spruce_vcs_core::journal;
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let seen = |repo: &Repo| -> Vec<(u64, String)> {
        journal::events(repo, "grow").unwrap().iter().map(|(_, e)| (e.seq, e.summary.clone())).collect()
    };
    let expect = |names: &[&str]| -> Vec<(u64, String)> {
        names.iter().enumerate().map(|(i, s)| (i as u64 + 1, s.to_string())).collect()
    };
    for n in 0..3 {
        repo.journal_record(step("grow", n, None, &[])).unwrap();
    }
    assert_eq!(seen(&repo), expect(&["step 0", "step 1", "step 2"]));
    // grown: only the new events are read, the result is the whole journal
    for n in 3..5 {
        repo.journal_record(step("grow", n, None, &[])).unwrap();
    }
    assert_eq!(seen(&repo), expect(&["step 0", "step 1", "step 2", "step 3", "step 4"]));
    assert_eq!(repo.journal("grow").unwrap().len(), 5);
    let all = journal::all_events(&repo).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].1.len(), 5);
    // rewritten to the same length with other events: the tip differs, everything is read again
    let refname = format!("{}grow", journal::PREFIX);
    let second = repo.git.run(&["rev-list", "--first-parent", "--skip=3", "-n", "1", &refname]).unwrap();
    repo.git.run(&["update-ref", &refname, second.trim()]).unwrap();
    for n in 5..8 {
        repo.journal_record(step("grow", n, None, &[])).unwrap();
    }
    assert_eq!(seen(&repo), expect(&["step 0", "step 1", "step 5", "step 6", "step 7"]));
    // shortened
    repo.git.run(&["update-ref", &refname, second.trim()]).unwrap();
    assert_eq!(seen(&repo), expect(&["step 0", "step 1"]));
}

/// Commit every file of the worktree with `files` written first; returns the commit id.
fn commit_files(repo: &Repo, files: &[(&str, &str)], msg: &str) -> String {
    for (p, text) in files {
        std::fs::write(repo.root.join(p), text).unwrap();
    }
    repo.git.run(&["add", "-A"]).unwrap();
    repo.git.run(&["commit", "-q", "-m", msg]).unwrap();
    repo.head().unwrap()
}

fn tree_of(repo: &Repo, name: &str) -> String {
    repo.git.run(&["rev-parse", &format!("{name}^{{tree}}")]).unwrap()
}

fn tree_step(session: &str, n: usize, tree: &str) -> Step {
    Step {
        session: session.into(),
        kind: "checkpoint".into(),
        summary: format!("checkpoint {n}"),
        tree: Some(tree.into()),
        ..Step::default()
    }
}

fn journal_tip(repo: &Repo, session: &str) -> Option<String> {
    repo.git.rev(&format!("refs/spruce/journal/{session}"))
}

#[test]
fn step_tree_from_commits() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let base = repo.head().unwrap();
    let c1 = commit_files(&repo, &[("a.txt", "one\n")], "one");
    let c2 = commit_files(&repo, &[("a.txt", "two\n"), ("b.txt", "bee\n")], "two");
    let c3 = commit_files(&repo, &[("a.txt", "three\n"), ("c.txt", "sea\n")], "three");
    // the worktree moves on: tree steps never look at it
    std::fs::write(repo.root.join("loose.txt"), "not in any step").unwrap();
    let times = ["2026-01-01T10:00:00Z", "2026-01-01T11:00:00Z", "2026-01-01T12:00:00Z"];
    for (n, (c, t)) in [&c1, &c2, &c3].iter().zip(times).enumerate() {
        let e = repo.journal_record(Step { time: Some(t.into()), ..tree_step("hist", n + 1, c) }).unwrap();
        assert!(e.changed, "step {}", n + 1);
        assert_eq!(e.tree.as_deref(), Some(tree_of(&repo, c).as_str()));
    }
    let evs = repo.journal("hist").unwrap();
    assert_eq!(evs.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(evs.iter().map(|e| e.time.as_str()).collect::<Vec<_>>(), times.to_vec());
    for (e, c) in evs.iter().zip([&c1, &c2, &c3]) {
        assert_eq!(tree_of(&repo, e.snapshot.as_ref().unwrap()), tree_of(&repo, c));
        assert!(!files_in(&repo, e.snapshot.as_ref().unwrap()).contains(&"loose.txt".to_string()));
    }
    // the snapshot of a commit has that commit's first parent
    assert_eq!(repo.git.rev(&format!("{}^", evs[0].snapshot.as_ref().unwrap())).as_ref(), Some(&base));
    let d2 = repo.journal_diff("hist", 2).unwrap();
    assert_eq!(d2.diff, repo.git.run(&["diff", &tree_of(&repo, &c1), &tree_of(&repo, &c2)]).unwrap());
    assert!(d2.diff.contains("+two") && d2.diff.contains("b.txt"), "{}", d2.diff);
    let d1 = repo.journal_diff("hist", 1).unwrap();
    assert_eq!(d1.from.as_ref(), Some(&base));
    assert_eq!(d1.diff, repo.git.run(&["diff", &base, &c1]).unwrap());
    // the same tree again reuses the snapshot
    let again = repo.journal_record(tree_step("hist", 4, &c3)).unwrap();
    assert_eq!((again.snapshot.as_ref(), again.changed), (evs[2].snapshot.as_ref(), false));
    // restore --step 2 gives the tree of commit 2
    repo.restore_step("hist", 2).unwrap();
    assert_eq!(std::fs::read_to_string(repo.root.join("a.txt")).unwrap(), "two\n");
    assert_eq!(std::fs::read_to_string(repo.root.join("b.txt")).unwrap(), "bee\n");
    assert!(!repo.root.join("c.txt").exists() && !repo.root.join("loose.txt").exists());
    repo.git.run(&["add", "-A"]).unwrap();
    assert_eq!(repo.git.run(&["write-tree"]).unwrap(), tree_of(&repo, &c2));
}

#[test]
fn step_tree_branch_only_from_step() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let c = commit_files(&repo, &[("a.txt", "a\n")], "a");
    let named = repo.journal_record(Step { branch: Some("elsewhere".into()), ..tree_step("br", 1, &c) }).unwrap();
    assert_eq!(named.branch.as_deref(), Some("elsewhere"));
    // the worktree has `run` checked out, and still the step has no branch
    assert_eq!(repo.git.run(&["symbolic-ref", "--short", "HEAD"]).unwrap(), "run");
    let none = repo.journal_record(tree_step("br", 2, &c)).unwrap();
    assert_eq!(none.branch, None);
}

#[test]
fn step_bare_tree_has_no_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let blob = repo.write_blob(b"bare\n").unwrap();
    let tree = repo.write_tree(&[("bare.txt".into(), blob)]).unwrap();
    let e = repo.journal_record(tree_step("bare", 1, &tree)).unwrap();
    assert!(e.changed);
    assert_eq!(e.tree.as_deref(), Some(tree.as_str()));
    assert_eq!(repo.git.rev(&format!("{}^", e.snapshot.as_ref().unwrap())), None);
    let d = repo.journal_diff("bare", 1).unwrap();
    assert_eq!((d.from, d.to), (None, e.snapshot));
}

#[test]
fn step_tree_errors() {
    use spruce_vcs_core::error::{ErrorKind, USAGE};
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let head = repo.head().unwrap();
    repo.journal_record(tree_step("err", 1, &head)).unwrap();
    let tip = journal_tip(&repo, "err");
    assert!(tip.is_some());
    let blob = repo.write_blob(b"just a blob\n").unwrap();
    let cases = [
        (Step { worktree: Some(repo.root.clone()), ..tree_step("err", 2, &head) }, ErrorKind::Usage, "worktree"),
        (Step { exclude: vec!["secret".into()], ..tree_step("err", 2, &head) }, ErrorKind::Usage, "exclude"),
        (tree_step("err", 2, "0123456789abcdef0123456789abcdef01234567"), ErrorKind::NotFound("tree".into()), "id"),
        (tree_step("err", 2, "refs/cm/history/missing"), ErrorKind::NotFound("tree".into()), "ref"),
        (tree_step("err", 2, &blob), ErrorKind::NotFound("tree".into()), "blob"),
    ];
    for (step, kind, what) in cases {
        let err = repo.journal_record(step).unwrap_err();
        assert_eq!((&err.kind, err.code()), (&kind, USAGE), "{what}: {err:?}");
        if matches!(kind, ErrorKind::NotFound(_)) {
            assert_eq!(err.slug, "unknown_tree", "{what}");
        }
        assert_eq!(journal_tip(&repo, "err"), tip, "{what}: the journal moved");
    }
}

#[test]
fn ignored_excludes_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let root = repo.root.clone();
    std::fs::write(root.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    for d in ["target/debug", "node_modules/pkg", "a/target", "secret", "src"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::write(root.join("target/debug/app"), "bin").unwrap();
    std::fs::write(root.join("node_modules/pkg/index.js"), "js").unwrap();
    std::fs::write(root.join("a/target/x"), "x").unwrap();
    std::fs::write(root.join("a/keep.txt"), "a").unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
    std::fs::write(root.join("secret/key.txt"), "k").unwrap();
    std::fs::write(root.join("secretary.txt"), "not under secret/").unwrap();
    let excludes = ["target/**", "**/target/**", "target", "target/", "./target", "node_modules/**"];
    let mut sets: Vec<Vec<&str>> = excludes.iter().map(|e| vec![*e]).collect();
    sets.push(excludes.to_vec());
    let mut n = 0;
    let mut last = None;
    for set in &sets {
        n += 1;
        std::fs::write(root.join("src/main.rs"), format!("fn main() {{ {n}; }}")).unwrap();
        let e = repo.journal_record(step("ig", n, Some(&root), set)).unwrap_or_else(|e| panic!("{set:?}: {e}"));
        let files = files_in(&repo, e.snapshot.as_ref().unwrap());
        for want in [".gitignore", "a/keep.txt", "src/main.rs", "secret/key.txt", "secretary.txt"] {
            assert!(files.contains(&want.to_string()), "{set:?}: {want} missing from {files:?}");
        }
        for f in &files {
            assert!(!f.starts_with("target/") && !f.starts_with("node_modules/"), "{set:?}: {files:?}");
            assert!(!f.starts_with("a/target/"), "{set:?}: {files:?}");
        }
        last = Some(e);
    }
    // a literal directory that is not ignored: its contents stay out, a file that only shares the prefix stays in
    for (i, ex) in ["secret", "secret/", "./secret"].iter().enumerate() {
        n += 1;
        std::fs::write(root.join("secret/key.txt"), format!("k{n}")).unwrap();
        std::fs::write(root.join("src/main.rs"), format!("fn main() {{ {n}; }}")).unwrap();
        let mut set = excludes.to_vec();
        set.push(ex);
        let e = repo.journal_record(step("ig", n, Some(&root), &set)).unwrap();
        let files = files_in(&repo, e.snapshot.as_ref().unwrap());
        assert!(files.iter().all(|f| !f.starts_with("secret/")), "{ex}: {files:?}");
        assert!(files.contains(&"secretary.txt".to_string()), "{ex}: {files:?}");
        assert!(files.contains(&"src/main.rs".to_string()), "{ex}: {files:?}");
        if i == 0 {
            last = Some(e);
        }
    }
    let last = last.unwrap();
    let r = repo.restore_step("ig", last.seq).unwrap();
    assert_eq!(Some(&r.snapshot), last.snapshot.as_ref());
    assert_eq!(r.step, last.seq);
    // restoring only an ignored path works too
    repo.restore_step_paths("ig", last.seq, &["target".into()]).unwrap();
    assert!(root.join("target/debug/app").exists(), "ignored files are left alone");
}

/// The rewritten excludes keep out exactly the files the plain `:(top,exclude)<path>` form kept out (checked where
/// that form works: nothing is ignored), so no excluded secret gets into a snapshot.
#[test]
fn rewritten_excludes_keep_out_what_plain_ones_did() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, _) = setup_repo(tmp.path());
    let root = repo.root.clone();
    let files = [
        "secret/key.pem",
        "secret/deep/k",
        "secret.txt",
        "secretary/x",
        "a/secret/y",
        ".env",
        ".env.local",
        "config/.env",
        "keys/id_rsa",
        "keys/sub/id_rsa.pub",
        "weird[1]/f",
        "weird1/f",
        "sp ace/f",
        "!bang/f",
        "^hat/f",
        "]br/f",
        "x.pem",
        "back\\slash/f",
        "backslash/f",
        "lit*star/f",
        "litXstar/f",
        "секрет/ключ.pem",
        "секретно.txt",
        "über/k",
        "秘密/k",
        "src/main.rs",
    ];
    for f in files {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, f).unwrap();
    }
    let excludes = [
        "secret",
        "secret/",
        "./secret",
        "secret/deep",
        ".env",
        ".env*",
        "**/.env",
        "keys",
        "keys/",
        "keys/*.pub",
        "keys/**",
        "*.pem",
        "**/*.pem",
        "a/secret",
        "weird[1]",
        "weird?",
        "sp ace",
        "!bang",
        "^hat",
        "]br",
        "secret/key.pem",
        "back\\slash",
        "lit*star",
        "lit*star/",
        "секрет",
        "секрет/",
        "секрет*",
        "über",
        "秘密/**",
    ];
    let plain = |ex: &str| -> Vec<String> {
        let idx = tmp.path().join(format!("plain-{}.index", ex.len()));
        let _ = std::fs::remove_file(&idx);
        let g = repo.git.with_env("GIT_INDEX_FILE", &idx.to_string_lossy());
        let spec = format!(":(top,exclude){}", ex.trim_start_matches("./"));
        g.run(&["add", "-A", "--", ":/", &spec]).unwrap();
        let mut out: Vec<String> = g.run(&["ls-files"]).unwrap().lines().map(String::from).collect();
        out.sort();
        // what the built-in path rules leave out (`.env`, `*.pem`, `id_rsa`) is out of every snapshot
        let rules = spruce_vcs_core::paths::PathRules::built_in();
        out.retain(|f| rules.classify(f.trim_matches('"'), false).class == spruce_vcs_core::paths::Class::Source);
        out
    };
    for (n, ex) in excludes.iter().enumerate() {
        let e = repo.journal_record(step("same", n, Some(&root), &[ex])).unwrap();
        let mut got = files_in(&repo, e.snapshot.as_ref().unwrap());
        got.sort();
        assert_eq!(got, plain(ex), "exclude {ex:?}");
    }
    // entries that are only slashes keep their old form (and do not panic): the step goes as before
    for (n, ex) in ["/", "///", ".//", "./"].iter().enumerate() {
        let r = std::panic::catch_unwind(|| repo.journal_record(step("slash", n, Some(&root), &[ex])));
        assert!(r.is_ok(), "exclude {ex:?} panicked");
    }
}

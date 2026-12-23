//! The calls CM's merge train makes talk to the remote as little as they can: `branch_ready` and `branch_merged`
//! each fetch once, only what they need (no `refs/heads/*`), and push once. Counted from `GIT_TRACE2_EVENT`, given
//! to git through `Options.git_env`.

#[path = "../../spruce-vcs/tests/common/github.rs"]
#[allow(dead_code)]
mod github;

use spruce_vcs_core::{Adopt, Identity, Main, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;

fn isolated() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("PATH".into(), github::path_with_gh()),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ("GIT_AUTHOR_NAME".into(), "Tester".into()),
        ("GIT_AUTHOR_EMAIL".into(), "tester@example.com".into()),
        ("GIT_COMMITTER_NAME".into(), "Tester".into()),
        ("GIT_COMMITTER_EMAIL".into(), "tester@example.com".into()),
    ]
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).envs(isolated()).output().unwrap();
    assert!(out.status.success(), "git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn opts(main: Main, env: &[(String, String)]) -> Options {
    let mut git_env = isolated();
    git_env.extend(env.iter().cloned());
    Options {
        identity: Some(Identity { name: "CM".into(), email: "cm@example.com".into(), signing_key: None }),
        git_env,
        main: Some(main),
        ..Options::default()
    }
}

/// A bare remote with main, a clone with branch `task` (one commit, pushed), adopted by spruce.
fn world(tmp: &Path, main: &Main) -> PathBuf {
    let remote = tmp.join("remote.git");
    let work = tmp.join("work");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("a.txt"), "a\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "start"]);
    git(&work, &["remote", "add", "origin", &remote.to_string_lossy()]);
    github::make_private(&work);
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["switch", "-q", "-c", "task"]);
    std::fs::write(work.join("b.txt"), "b\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "task work"]);
    git(&work, &["switch", "-q", "--detach", "main"]);
    git(&work, &["fetch", "-q", "origin"]);
    let repo = Repo::open(&work, opts(main.clone(), &[])).unwrap();
    let a = Adopt { name: "task".into(), description: "Do the task".into(), push: true, ..Adopt::default() };
    repo.branch_adopt(a).unwrap();
    work
}

/// What the traced git processes the caller started did: (fetches, pushes, the fetches' arguments).
fn traced(dir: &Path) -> (usize, usize, Vec<Vec<String>>) {
    let (mut fetches, mut pushes, mut fetch_args) = (0, 0, vec![]);
    for e in std::fs::read_dir(dir).unwrap() {
        let mut argv: Vec<String> = vec![];
        let mut name = String::new();
        let mut top = false;
        for line in std::fs::read_to_string(e.unwrap().path()).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            match v["event"].as_str() {
                // a process git started itself (fetch's upload-pack, push's pack-objects) has a '/' in its sid
                Some("version") => top = !v["sid"].as_str().unwrap_or_default().contains('/'),
                Some("start") => {
                    argv = v["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
                }
                Some("cmd_name") => name = v["name"].as_str().unwrap_or_default().to_string(),
                _ => {}
            }
        }
        if !top {
            continue;
        }
        match name.as_str() {
            "fetch" => {
                fetches += 1;
                fetch_args.push(argv);
            }
            "push" => pushes += 1,
            _ => {}
        }
    }
    (fetches, pushes, fetch_args)
}

/// Run `f` on a repository whose git commands are traced; what they did.
fn count(work: &Path, main: &Main, f: impl FnOnce(&Repo)) -> (usize, usize, Vec<Vec<String>>) {
    let dir = work.parent().unwrap().join(format!("trace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap(); // a directory: one file per git process
    let env = vec![("GIT_TRACE2_EVENT".to_string(), dir.to_string_lossy().into_owned())];
    let repo = Repo::open(work, opts(main.clone(), &env)).unwrap();
    // opening runs git too: only what `f` starts counts
    for e in std::fs::read_dir(&dir).unwrap() {
        std::fs::remove_file(e.unwrap().path()).unwrap();
    }
    f(&repo);
    let got = traced(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    got
}

fn check_fetches(what: &str, fetches: usize, args: &[Vec<String>]) {
    assert!(fetches <= 1, "{what}: {fetches} fetches: {args:?}");
    for a in args {
        assert!(!a.iter().any(|x| x.contains("refs/heads/*")), "{what} fetched every branch: {a:?}");
        assert!(a.iter().any(|x| x.contains("refs/spruce/branches/task")), "{what} did not fetch its metadata: {a:?}");
    }
}

/// The train's calls: ready at the branch's head, land it on main, merged.
fn train(main: Main) {
    let tmp = tempfile::tempdir().unwrap();
    let work = world(tmp.path(), &main);
    let head = git(&work, &["rev-parse", "task"]);

    let (fetches, pushes, args) = count(&work, &main, |r| {
        let m = r.branch_ready("task", Some(&head), None).unwrap();
        assert_eq!(m.ready_head.as_deref(), Some(head.as_str()));
    });
    check_fetches("branch_ready", fetches, &args);
    assert!(pushes <= 1, "branch_ready: {pushes} pushes");

    // the landing, made the way the train makes it (main moves outside spruce)
    let old = git(&work, &["rev-parse", "main"]);
    let tree = git(&work, &["rev-parse", "task^{tree}"]);
    let landing = git(&work, &["commit-tree", &tree, "-p", &old, "-p", &head, "-m", "Do the task"]);
    match &main {
        Main::Local(_) => {
            git(&work, &["update-ref", "refs/heads/main", &landing, &old]);
        }
        // only on the remote: branch_merged sees it through its own fetch
        Main::Remote(_) => {
            git(&work, &["push", "-q", "origin", &format!("{landing}:refs/heads/main")]);
            git(&work, &["update-ref", "-d", "refs/remotes/origin/main"]);
        }
    }

    let (fetches, pushes, args) = count(&work, &main, |r| {
        let m = r.branch_merged("task", &landing, Some("CM <cm@example.com>".into())).unwrap();
        assert_eq!(m.merged_as.as_deref(), Some(landing.as_str()));
    });
    check_fetches("branch_merged", fetches, &args);
    assert!(pushes <= 1, "branch_merged: {pushes} pushes");

    // the remote has what the calls wrote
    let remote = tmp.path().join("remote.git");
    let meta = git(&remote, &["cat-file", "-p", "refs/spruce/branches/task:branch.toml"]);
    assert!(meta.contains("status = \"merged\""), "{meta}");
    assert!(meta.contains(&format!("ready_head = \"{head}\"")), "{meta}");
}

#[test]
fn local_main_one_fetch_one_push_per_call() {
    train(Main::Local("main".into()));
}

#[test]
fn remote_main_one_fetch_one_push_per_call() {
    train(Main::Remote("origin/main".into()));
}

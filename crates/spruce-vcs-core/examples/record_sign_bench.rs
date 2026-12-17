//! Times a branch record write in a repository with signing settings (`commit.gpgsign=true`, ssh format, a
//! `user.signingkey` that does not exist: `git commit-tree` does not sign without `-S`, so no key is used): the old
//! path (`meta::write` with `Git::with_envs`, no fast handle: `hash-object` x2, `mktree`, `commit-tree`) against the
//! new one (`Repo::open`, then `meta::write` with `repo.git`: written in process).
//!
//! ```sh
//! cargo run --release -p spruce-vcs-core --example record_sign_bench -- [--runs N]
//! ```
//!
//! Everything lives in a temporary folder with its own `HOME` and `GIT_CONFIG_GLOBAL`; the real git config and keys
//! are never read. Prints the median and the p95 of each path and its git processes per record (counted with
//! `GIT_TRACE2_EVENT` in one traced write before the timed ones).

use spruce_vcs_core::git::Git;
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::{Identity, Main, Options, Repo};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn git(dir: &Path, env: &[(String, String)], args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(env.iter().cloned())
        .env("GIT_AUTHOR_NAME", "Bench")
        .env("GIT_AUTHOR_EMAIL", "bench@example.com")
        .env("GIT_COMMITTER_NAME", "Bench")
        .env("GIT_COMMITTER_EMAIL", "bench@example.com")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn record(n: usize, head: &str) -> BranchMeta {
    BranchMeta {
        name: format!("bench-{n}"),
        author: "Bench <bench@example.com>".into(),
        created: "2026-12-17T00:00:00Z".into(),
        base: head.into(),
        status: Status::Open,
        head: head.into(),
        description: format!("Record {n}\n"),
        ..BranchMeta::default()
    }
}

fn starts(trace: &Path) -> usize {
    std::fs::read_to_string(trace).unwrap_or_default().lines().filter(|l| l.contains(r#""event":"start""#)).count()
}

fn stats(mut t: Vec<Duration>) -> (Duration, Duration) {
    t.sort();
    let p95 = t[((t.len() * 95).div_ceil(100)).saturating_sub(1).min(t.len() - 1)];
    (t[t.len() / 2], p95)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let runs: usize = args
        .iter()
        .position(|a| a == "--runs")
        .and_then(|i| args.get(i + 1))
        .map(|n| n.parse().expect("--runs N"))
        .unwrap_or(50)
        .max(1);

    let tmp = tempfile::tempdir().expect("temp dir");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let config = tmp.path().join("gitconfig");
    std::fs::write(
        &config,
        "[user]\n\tname = Bench\n\temail = bench@example.com\n\tsigningkey = /nonexistent/key\n\
         [gpg]\n\tformat = ssh\n[commit]\n\tgpgsign = true\n",
    )
    .unwrap();
    let env: Vec<(String, String)> = vec![
        ("HOME".into(), home.to_string_lossy().into()),
        ("XDG_CONFIG_HOME".into(), home.join(".config").to_string_lossy().into()),
        ("GIT_CONFIG_GLOBAL".into(), config.to_string_lossy().into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
    ];
    let dir = tmp.path().join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &env, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(&dir, &env, &["add", "-A"]);
    git(&dir, &env, &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "start"]);
    let head = git(&dir, &env, &["rev-parse", "main"]);
    std::thread::sleep(Duration::from_millis(40));

    let options = |extra: &[(String, String)]| Options {
        identity: Some(Identity { name: "Bench".into(), email: "bench@example.com".into(), signing_key: None }),
        main: Some(Main::Local("main".into())),
        git_env: env.iter().chain(extra).cloned().collect(),
        ..Options::default()
    };

    // git processes per record, one traced write of each path
    let trace = tmp.path().join("trace.json");
    let traced = Repo::open(&dir, options(&[("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into())])).unwrap();
    let old_git = Git::with_envs(&dir, traced.git.envs().to_vec());
    let before = starts(&trace);
    meta::write(&old_git, &record(0, &head), std::slice::from_ref(&head), "start").unwrap();
    let old_procs = starts(&trace) - before;
    let before = starts(&trace);
    meta::write(&traced.git, &record(0, &head), std::slice::from_ref(&head), "start").unwrap();
    let new_procs = starts(&trace) - before;

    let repo = Repo::open(&dir, options(&[])).unwrap();
    let old_git = Git::with_envs(&dir, repo.git.envs().to_vec());
    let (mut old_t, mut new_t) = (vec![], vec![]);
    for n in 1..=runs {
        let t = Instant::now();
        meta::write(&old_git, &record(n, &head), std::slice::from_ref(&head), "start").unwrap();
        old_t.push(t.elapsed());
        let t = Instant::now();
        meta::write(&repo.git, &record(n + runs, &head), std::slice::from_ref(&head), "start").unwrap();
        new_t.push(t.elapsed());
    }
    let (om, op) = stats(old_t);
    let (nm, np) = stats(new_t);
    println!("record write with commit.gpgsign=true, {runs} runs");
    println!("{:<42} {:>10} {:>10} {:>14}", "path", "median", "p95", "git processes");
    println!("{:<42} {:>10.2?} {:>10.2?} {:>14}", "old (hash-object x2, mktree, commit-tree)", om, op, old_procs);
    println!("{:<42} {:>10.2?} {:>10.2?} {:>14}", "new (Repo::open, in process)", nm, np, new_procs);
}

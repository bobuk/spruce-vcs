//! Times the repeat of a CM slot in spruce mode: the git steps CM 1633c35 runs (cm-git `release_branch`, `reuse_slot`,
//! the slot's hook config, `spruce_life::run_started` with `Spruce::adopt` and `publish`) against `slot::reuse`.
//!
//! ```sh
//! cargo run --release -p spruce-vcs-core --example slot_reuse_bench -- <repo> [--runs N]
//! ```
//!
//! `<repo>` is cloned into a temporary folder (a local clone: objects are hard links), with `cm/*` branches, worktree
//! slots and a local bare remote. Each run puts a slot on the last Ticket's branch with a Run's leftovers (not timed),
//! then repeats it for a new Ticket: the old path in one slot, `slot::reuse` in another. For each step it prints the
//! median, the p95 and the number of git processes (counted in one traced run before the timed ones).

use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::slot::{self, Reuse};
use spruce_vcs_core::{Identity, JournalPush, Main, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn isolated() -> Vec<(String, String)> {
    vec![("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()), ("GIT_CONFIG_NOSYSTEM".into(), "1".into())]
}

/// A git command with the bench's environment (`env`: the trace, when counting).
fn git_env(dir: &Path, env: &[(String, String)], args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .envs(env.iter().cloned())
        .env("GIT_AUTHOR_NAME", "Bench")
        .env("GIT_AUTHOR_EMAIL", "bench@example.com")
        .env("GIT_COMMITTER_NAME", "Bench")
        .env("GIT_COMMITTER_EMAIL", "bench@example.com")
        .output()
        .expect("git runs");
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        Err(format!("git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr)))
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    git_env(dir, &[], args).unwrap_or_else(|e| panic!("{e}"))
}

fn identity() -> Identity {
    Identity { name: "CM".into(), email: "cm@localhost".into(), signing_key: None }
}

/// The steps of the old path, in order; `kept`: CM keeps it with `slot::reuse` (its hooks).
const STEPS: [(&str, bool); 10] = [
    ("worktree prune", false),
    ("worktree list --porcelain", false),
    ("settle (rev-parse --git-path)", false),
    ("switch --force -C", false),
    ("clean -dxff", false),
    ("hook: git config x2", true),
    ("record: open (rev-parse, config -l)", false),
    ("record: write, update-ref", false),
    ("remote get-url", false),
    ("push of the record", false),
];

struct Bench {
    clone: PathBuf,
    slots: PathBuf,
    hooks: PathBuf,
    main: String,
    prev: Vec<String>,
}

impl Bench {
    /// The slot as the last Run left it: on the last Ticket's branch, a changed file, new files, build output.
    fn prepare(&self, k: usize, run: usize) {
        let slot = self.slots.join(k.to_string());
        let prev = &self.prev[run % self.prev.len()];
        git(&slot, &["switch", "-q", "--force", "-C", &format!("cm/last-{k}"), prev]);
        git(&slot, &["clean", "-q", "-d", "-x", "--force", "--force"]);
        let tracked =
            git(&slot, &["ls-files"]).lines().find(|l| l.ends_with(".rs") || l.ends_with(".md")).map(String::from);
        if let Some(f) = tracked {
            let mut text = std::fs::read(slot.join(&f)).unwrap_or_default();
            text.extend_from_slice(b"\n// changed by the last run\n");
            std::fs::write(slot.join(&f), text).unwrap();
        }
        std::fs::write(slot.join("notes.md"), "scratch\n").unwrap();
        let out = slot.join("target/debug");
        std::fs::create_dir_all(&out).unwrap();
        for i in 0..20 {
            std::fs::write(out.join(format!("o{i}.rlib")), vec![0u8; 4096]).unwrap();
        }
    }

    /// CM's hook install of the slot (cm-git `install_push_guard`): the hook file, then two `git config`.
    fn hooks(&self, slot: &Path, k: usize, env: &[(String, String)]) {
        let dir = self.hooks.join(k.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pre-push"), "#!/bin/sh\nexit 0\n").unwrap();
        let on = git_env(slot, env, &["config", "--get", "extensions.worktreeConfig"]).is_ok_and(|v| v == "true");
        if !on {
            git_env(slot, env, &["config", "extensions.worktreeConfig", "true"]).unwrap();
        }
        git_env(slot, env, &["config", "--worktree", "core.hooksPath", dir.to_str().unwrap()]).unwrap();
    }

    /// The old path, step by step: `lap` is called after each step.
    fn old_path(&self, k: usize, branch: &str, env: &[(String, String)], mut lap: impl FnMut()) {
        let slot = self.slots.join(k.to_string());
        let repo = &self.clone;
        git_env(repo, env, &["worktree", "prune"]).unwrap();
        lap();
        let list = git_env(repo, env, &["worktree", "list", "--porcelain"]).unwrap();
        let wanted = format!("branch refs/heads/{branch}");
        assert!(!list.split("\n\n").any(|e| e.lines().any(|l| l == wanted)));
        lap();
        let mut args = vec!["rev-parse"];
        for n in ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
            args.extend(["--git-path", n]);
        }
        let paths = git_env(&slot, env, &args).unwrap();
        assert!(paths.lines().all(|p| !slot.join(p).exists()));
        lap();
        git_env(&slot, env, &["switch", "-q", "--force", "-C", branch, &self.main]).unwrap();
        lap();
        git_env(&slot, env, &["clean", "-q", "-d", "-x", "--force", "--force"]).unwrap();
        lap();
        self.hooks(&slot, k, env);
        lap();
        let mut genv = isolated();
        genv.extend(env.iter().cloned());
        let opts = Options {
            identity: Some(identity()),
            git_env: genv,
            journal_push: Some(JournalPush::Metadata),
            main: Some(Main::Local(self.main.clone())),
            cwd: None,
            agent: None,
            local_records: false,
        };
        let r = Repo::open(repo, opts).unwrap();
        lap();
        assert!(r.branch(branch).is_err());
        let head = r.local_head(branch).unwrap();
        let base = r.git.rev(&format!("{}^{{commit}}", self.main)).unwrap();
        let m = BranchMeta {
            format: meta::FORMAT,
            name: branch.to_string(),
            author: r.user(),
            created: spruce_vcs_core::util::now(),
            base,
            status: Status::Open,
            head: head.clone(),
            external_id: Some(format!("{branch}#01")),
            description: "Title\n\nText".into(),
            ..Default::default()
        };
        let c = meta::write(&r.git, &m, std::slice::from_ref(&head), "adopt").unwrap();
        r.update_local(&[RefUpdate { src: Some(c), dst: meta::meta_ref(branch), expect: None }]).unwrap();
        lap();
        git_env(repo, env, &["remote", "get-url", "origin"]).unwrap();
        lap();
        let rf = meta::meta_ref(branch);
        git_env(repo, env, &["push", "-q", "origin", &format!("+{rf}:{rf}")]).unwrap();
        lap();
    }

    /// The new path: one call.
    fn reuse(&self, k: usize, branch: &str, env: &[(String, String)]) -> Duration {
        let mut git_env = isolated();
        git_env.extend(env.iter().cloned());
        let req = Reuse {
            slot: self.slots.join(k.to_string()),
            slots: Some(self.slots.clone()),
            branch: branch.into(),
            start: self.main.clone(),
            keep: vec![],
            external_id: Some(format!("{branch}#01")),
            description: "Title\n\nText".into(),
            identity: Some(identity()),
            git_env,
        };
        let t = Instant::now();
        let got = slot::reuse(&req).expect("slot::reuse");
        let d = t.elapsed();
        assert!(got.by_files && got.record.is_some(), "{got:?}");
        d
    }
}

fn starts(trace: &Path) -> usize {
    let n = std::fs::read_to_string(trace)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("\"event\":\"start\""))
        .count();
    let _ = std::fs::remove_file(trace);
    n
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// (median, p95) in ms.
fn stats(mut v: Vec<Duration>) -> (f64, f64) {
    v.sort();
    let at = |q: f64| ms(v[((v.len() - 1) as f64 * q).round() as usize]);
    (at(0.5), at(0.95))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut repo = None;
    let mut runs = 30usize;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--runs" => runs = args.next().and_then(|n| n.parse::<usize>().ok()).expect("--runs N").max(1),
            _ => repo = Some(PathBuf::from(a)),
        }
    }
    let repo = repo.expect("usage: slot_reuse_bench <repo> [--runs N]");
    let repo = repo.canonicalize().expect("the repository exists");
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().unwrap();

    // the clone, its bare remote, the cm/* branches of earlier Tickets, the slots
    let clone = root.join("clone");
    git(&root, &["clone", "-q", repo.to_str().unwrap(), clone.to_str().unwrap()]);
    // main: the clone's branch, else `main` (a bare repository whose HEAD names a branch it lacks)
    let mut main = git(&clone, &["symbolic-ref", "--short", "HEAD"]);
    if git_env(&clone, &[], &["rev-parse", "-q", "--verify", "HEAD^{commit}"]).is_err() {
        main = "main".into();
        git(&clone, &["switch", "-q", &main]);
    }
    let remote = root.join("remote.git");
    git(&root, &["clone", "-q", "--bare", clone.to_str().unwrap(), remote.to_str().unwrap()]);
    git(&clone, &["remote", "set-url", "origin", remote.to_str().unwrap()]);
    let mut prev = vec![];
    for i in 1..=5 {
        if let Ok(c) = git_env(&clone, &[], &["rev-parse", "-q", "--verify", &format!("{main}~{i}^{{commit}}")]) {
            let b = format!("cm/prev-{i}");
            git(&clone, &["branch", "-f", &b, &c]);
            prev.push(b);
        }
    }
    if prev.is_empty() {
        git(&clone, &["branch", "-f", "cm/prev-0", &main]);
        prev.push("cm/prev-0".into());
    }
    // as on a Machine where slots ran before: per-worktree config is on
    git(&clone, &["config", "extensions.worktreeConfig", "true"]);
    let slots = root.join("slots");
    std::fs::create_dir_all(&slots).unwrap();
    for k in 0..3 {
        git(&clone, &["worktree", "add", "-q", "--detach", slots.join(k.to_string()).to_str().unwrap(), &main]);
    }
    let b = Bench { clone: clone.clone(), slots, hooks: root.join("hooks"), main: main.clone(), prev };
    let files = git(&clone, &["ls-files"]).lines().count();
    let version = git(&clone, &["version"]);

    // one traced run counts the git processes of each step
    let trace = root.join("trace.json");
    let tenv = vec![("GIT_TRACE2_EVENT".to_string(), trace.to_string_lossy().into_owned())];
    b.prepare(0, 0);
    let _ = starts(&trace);
    let mut old_procs = vec![];
    b.old_path(0, "cm/count-old", &tenv, || old_procs.push(starts(&trace)));
    b.prepare(1, 0);
    let _ = starts(&trace);
    b.reuse(1, "cm/count-new", &tenv);
    let new_procs = starts(&trace);
    b.hooks(&b.slots.join("1"), 1, &tenv);
    let hook_procs = starts(&trace);

    // timed runs: old in slot 0, new in slot 1, the same leftovers
    let mut old_times: Vec<Vec<Duration>> = vec![vec![]; STEPS.len()];
    let mut old_total = vec![];
    let mut new_times = vec![];
    let mut hook_times = vec![];
    for run in 0..runs {
        b.prepare(0, run);
        let mut t = vec![];
        let mut at = Instant::now();
        b.old_path(0, &format!("cm/old-{run}"), &[], || {
            t.push(at.elapsed());
            at = Instant::now();
        });
        old_total.push(t.iter().sum());
        for (i, d) in t.into_iter().enumerate() {
            old_times[i].push(d);
        }
        b.prepare(1, run);
        new_times.push(b.reuse(1, &format!("cm/new-{run}"), &[]));
        let t = Instant::now();
        b.hooks(&b.slots.join("1"), 1, &[]);
        hook_times.push(t.elapsed());
    }

    println!("slot_reuse_bench: {} ({files} files, {runs} runs, {version}, {})", repo.display(), std::env::consts::OS);
    println!();
    println!("old path (CM 1633c35)                      median      p95  git");
    let mut replaced = 0.0;
    let mut kept = 0.0;
    for (i, (name, keeps)) in STEPS.iter().enumerate() {
        let (med, p95) = stats(old_times[i].clone());
        let mark = if *keeps { "  (CM keeps)" } else { "" };
        println!("  {name:<38} {med:>8.2} ms {p95:>6.2} ms {:>3}{mark}", old_procs[i]);
        if *keeps {
            kept += med;
        } else {
            replaced += med;
        }
    }
    let (med, p95) = stats(old_total);
    println!("  {:<38} {med:>8.2} ms {p95:>6.2} ms {:>3}", "total", old_procs.iter().sum::<usize>());
    println!();
    println!("new path");
    let (nmed, np95) = stats(new_times);
    println!("  {:<38} {nmed:>8.2} ms {np95:>6.2} ms {:>3}", "slot::reuse", new_procs);
    let (hmed, hp95) = stats(hook_times);
    println!("  {:<38} {hmed:>8.2} ms {hp95:>6.2} ms {:>3}", "hook: git config x2 (CM keeps)", hook_procs);
    println!();
    println!(
        "old path: the steps slot::reuse replaces {replaced:.2} ms of the medians ({:.0}%), CM's hook config {kept:.2} ms ({:.0}%)",
        100.0 * replaced / (replaced + kept),
        100.0 * kept / (replaced + kept)
    );
}

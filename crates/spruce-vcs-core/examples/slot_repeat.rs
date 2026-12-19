//! Times the path CM runs when it reuses a slot and writes the branch record (cm-git `Spruce::write_adopt`), N times
//! (default 50) in a temporary clone, and prints the median, the p95 and the git processes per repeat.
//!
//! ```sh
//! cargo run --release -p spruce-vcs-core --example slot_repeat -- [N]
//! ```

use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::{Identity, JournalPush, Main, Options, Repo};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn isolated() -> Vec<(String, String)> {
    vec![("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()), ("GIT_CONFIG_NOSYSTEM".into(), "1".into())]
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Seeder")
        .env("GIT_AUTHOR_EMAIL", "seeder@example.com")
        .env("GIT_COMMITTER_NAME", "Seeder")
        .env("GIT_COMMITTER_EMAIL", "seeder@example.com")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn options(trace: &Path) -> Options {
    let mut env = isolated();
    env.push(("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into_owned()));
    Options {
        identity: Some(Identity { name: "CM".into(), email: "cm@example.com".into(), signing_key: None }),
        git_env: env,
        journal_push: Some(JournalPush::Metadata),
        main: Some(Main::Local("main".into())),
        cwd: None,
        agent: None,
        local_records: false,
    }
}

/// cm-git `write_adopt`, as CM runs it on a slot repeat.
fn write_adopt(clone: &Path, trace: &Path, branch: &str, base: &str) {
    let r = Repo::open(clone, options(trace)).expect("open");
    assert!(meta::read(&r.git, branch).expect("read").is_none());
    assert!(r.local_head(branch).is_some());
    let head = r.local_head(branch).unwrap_or_default();
    let base = r.git.rev(&format!("{base}^{{commit}}")).expect("base");
    let m = BranchMeta {
        format: meta::FORMAT,
        name: branch.to_string(),
        author: r.user(),
        created: spruce_vcs_core::util::now(),
        base,
        status: Status::Open,
        head: head.clone(),
        external_id: Some(format!("{branch}#01")),
        description: "Title\n\nText".to_string(),
        ..Default::default()
    };
    let c = meta::write(&r.git, &m, std::slice::from_ref(&head), "adopt").expect("write");
    r.update_local(&[RefUpdate { src: Some(c), dst: meta::meta_ref(branch), expect: None }]).expect("update");
    let _ = spruce_vcs_core::prepare::detect(&r.root);
}

fn starts(trace: &Path) -> usize {
    std::fs::read_to_string(trace).unwrap_or_default().lines().filter(|l| l.contains("\"event\":\"start\"")).count()
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(50).max(1);
    let tmp = tempfile::tempdir().expect("tempdir");
    let seed = tmp.path().join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "seed"]);
    let bare = tmp.path().join("remote.git");
    git(tmp.path(), &["clone", "-q", "--bare", seed.to_str().unwrap(), bare.to_str().unwrap()]);
    let clone = tmp.path().join("slot");
    git(tmp.path(), &["clone", "-q", bare.to_str().unwrap(), clone.to_str().unwrap()]);
    let base = git(&clone, &["rev-parse", "HEAD"]);
    for i in 0..n {
        git(&clone, &["branch", &format!("cm/t-{i:04}"), &base]);
    }

    let mut times: Vec<Duration> = vec![];
    let mut procs: Vec<usize> = vec![];
    for i in 0..n {
        let trace = tmp.path().join(format!("trace-{i}.json"));
        let t = Instant::now();
        write_adopt(&clone, &trace, &format!("cm/t-{i:04}"), &base);
        times.push(t.elapsed());
        procs.push(starts(&trace));
    }
    times.sort();
    procs.sort();
    let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!("slot repeat ({n} repeats, git {})", git(tmp.path(), &["--version"]).trim_start_matches("git version "));
    println!("median  {:.2} ms", ms(at(0.5)));
    println!("p95     {:.2} ms", ms(at(0.95)));
    println!("git processes per repeat: {} (min {}, max {})", procs[procs.len() / 2], procs[0], procs[procs.len() - 1]);
}

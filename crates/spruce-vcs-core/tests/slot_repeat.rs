//! The path CM runs when it reuses a slot and writes the branch record (cm-git `Spruce::write_adopt`): open with a
//! local main and an identity, read a record that is not there, read the branch head twice and the base, write the
//! record, set its ref. It starts no git process (3 before trainrow#01); the record is the one the git path writes.
//!
//! Git processes are counted from `GIT_TRACE2_EVENT` set through `Options.git_env`: one `start` event per process.

use spruce_vcs_core::git::Git;
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::{Identity, JournalPush, Main, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Git config of the machine is not read: only what the test sets.
fn isolated() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
    ]
}

fn git_ok(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Seeder")
        .env("GIT_AUTHOR_EMAIL", "seeder@example.com")
        .env("GIT_COMMITTER_NAME", "Seeder")
        .env("GIT_COMMITTER_EMAIL", "seeder@example.com")
        .output()
        .unwrap();
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn git(dir: &Path, args: &[&str]) -> String {
    git_ok(dir, args).unwrap_or_else(|| panic!("git {args:?} failed"))
}

/// A remote with a commit on main and a clone of it with branches `cm/t-00`.. `cm/t-<n-1>` one commit ahead.
/// `None` when git cannot make it (a ref format it does not know).
fn slot(tmp: &Path, n: usize, ref_format: Option<&str>) -> Option<(PathBuf, String)> {
    let fmt: Vec<String> = ref_format.map(|f| vec![format!("--ref-format={f}")]).unwrap_or_default();
    let fmt: Vec<&str> = fmt.iter().map(String::as_str).collect();
    let seed = tmp.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git_ok(&seed, &[&["init", "-q", "-b", "main"][..], &fmt].concat())?;
    std::fs::write(seed.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "seed"]);
    let bare = tmp.join("remote.git");
    git(tmp, &[&["clone", "-q", "--bare"][..], &fmt, &[seed.to_str().unwrap(), bare.to_str().unwrap()]].concat());
    let clone = tmp.join("slot");
    git(tmp, &[&["clone", "-q"][..], &fmt, &[bare.to_str().unwrap(), clone.to_str().unwrap()]].concat());
    let base = git(&clone, &["rev-parse", "HEAD"]);
    std::fs::write(clone.join("work.txt"), "work\n").unwrap();
    git(&clone, &["add", "."]);
    git(&clone, &["commit", "-q", "-m", "work"]);
    let head = git(&clone, &["rev-parse", "HEAD"]);
    git(&clone, &["reset", "-q", "--hard", &base]);
    for i in 0..n {
        git(&clone, &["branch", &format!("cm/t-{i:02}"), &head]);
    }
    Some((clone, base))
}

/// The options CM opens a clone with (cm-git `options`), tracing git into `trace`.
fn cm_options(trace: &Path) -> Options {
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

/// CM's `write_adopt` for `branch` with `base` (a full commit id, as CM passes it): the record's commit and what it
/// says.
fn write_adopt(clone: &Path, trace: &Path, branch: &str, base: &str) -> (String, BranchMeta) {
    let r = Repo::open(clone, cm_options(trace)).unwrap();
    assert!(meta::read(&r.git, branch).unwrap().is_none(), "no record yet");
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
        description: "Title\n\nText".trim().to_string(),
        ..Default::default()
    };
    let c = meta::write(&r.git, &m, std::slice::from_ref(&head), "adopt").unwrap();
    r.update_local(&[RefUpdate { src: Some(c.clone()), dst: meta::meta_ref(branch), expect: None }]).unwrap();
    let _ = spruce_vcs_core::prepare::detect(&r.root);
    (c, m)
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

fn subcommands(trace: &Path) -> Vec<String> {
    starts(trace).iter().map(|a| a.get(1).cloned().unwrap_or_default()).collect()
}

/// The record reads back as written, and its commit is a commit.
fn reads_back(clone: &Path, trace: &Path, c: &str, m: &BranchMeta) {
    let r = Repo::open(clone, cm_options(trace)).unwrap();
    let got = r.branch(&m.name).unwrap();
    assert_eq!(toml::to_string(&got).unwrap(), toml::to_string(m).unwrap());
    assert_eq!(got.description, m.description);
    assert_eq!(git(clone, &["cat-file", "-t", c]), "commit");
    assert_eq!(git(clone, &["rev-parse", &meta::meta_ref(&m.name)]), c);
}

/// The lines of a commit object without the times: (tree, parents, author, committer, message).
fn commit_parts(clone: &Path, c: &str) -> (Vec<String>, String) {
    let raw = git(clone, &["cat-file", "commit", c]);
    let (head, msg) = raw.split_once("\n\n").unwrap();
    let head = head
        .lines()
        .map(|l| match l.split_once(' ') {
            Some((k @ ("author" | "committer"), v)) => {
                // `Name <email> <seconds> <zone>`: keep the zone, drop the second
                let mut f: Vec<&str> = v.rsplitn(3, ' ').collect();
                f.reverse();
                format!("{k} {} {}", f[0], f[2])
            }
            _ => l.to_string(),
        })
        .collect();
    (head, msg.to_string())
}

#[test]
fn slot_repeat_starts_at_most_three_git_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let (clone, base) = slot(tmp.path(), 3, None).unwrap();
    for i in 0..3 {
        let trace = tmp.path().join(format!("trace-{i}.json"));
        let branch = format!("cm/t-{i:02}");
        let (c, m) = write_adopt(&clone, &trace, &branch, &base);
        let subs = subcommands(&trace);
        assert!(subs.len() <= 3, "git processes on the slot-repeat path: {subs:?}");
        // since trainrow#01 none: `Repo::open` reads the files, the record's ref is written as git writes it
        assert_eq!(subs, Vec::<String>::new(), "{:?}", starts(&trace));
        reads_back(&clone, &tmp.path().join("read.json"), &c, &m);

        // the same record through git (`commit-tree`) is the same commit but for the second it was made in
        let g = Git::with_envs(&clone, Repo::open(&clone, cm_options(&trace)).unwrap().git.envs().to_vec());
        let by_git = meta::write(&g, &m, std::slice::from_ref(&m.head), "adopt").unwrap();
        assert!(starts(&trace).iter().any(|a| a[1] == "commit-tree"), "Git::with_envs goes through git");
        assert_eq!(commit_parts(&clone, &c), commit_parts(&clone, &by_git));
    }
}

#[test]
fn rev_reads_ref_files_as_rev_parse_does() {
    let tmp = tempfile::tempdir().unwrap();
    let (clone, base) = slot(tmp.path(), 2, None).unwrap();
    let head = git(&clone, &["rev-parse", "cm/t-00"]);
    let tree = git(&clone, &["rev-parse", "HEAD^{tree}"]);
    git(&clone, &["update-ref", "refs/spruce/tree", &tree]);
    git(&clone, &["tag", "-a", "-m", "t", "v1", &head]);
    let tag = git(&clone, &["rev-parse", "refs/tags/v1"]);
    git(&clone, &["update-ref", "refs/spruce/tag", &tag]);
    git(&clone, &["symbolic-ref", "refs/spruce/sym", "refs/heads/cm/t-01"]);
    let names = [
        "refs/heads/main",
        "refs/heads/cm/t-00",
        "refs/heads/cm",
        "refs/heads/none",
        "refs/remotes/origin/main",
        "refs/remotes/origin/HEAD",
        "refs/spruce/branches/cm/t-00",
        "refs/spruce/tree",
        "refs/spruce/tag",
        "refs/spruce/sym",
        "HEAD",
        "main",
        "cm/t-00^",
    ];
    let mut revs: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    revs.extend([base.clone(), format!("{base}^{{commit}}"), tree.clone(), tag.clone(), "0".repeat(40)]);
    let check = |label: &str| {
        let trace = tmp.path().join(format!("rev-{label}.json"));
        let r = Repo::open(&clone, cm_options(&trace)).unwrap();
        let plain = Git::with_envs(&clone, r.git.envs().to_vec());
        for name in &revs {
            assert_eq!(r.git.rev(name), plain.rev(name), "{name} ({label})");
        }
    };
    check("loose");
    // packed refs, packed objects
    git(&clone, &["gc", "-q", "--prune=now"]);
    git(&clone, &["pack-refs", "--all"]);
    check("packed");

    // what the files answer starts no process
    let trace = tmp.path().join("count.json");
    let r = Repo::open(&clone, cm_options(&trace)).unwrap();
    let before = starts(&trace).len();
    assert_eq!(r.git.rev("refs/heads/cm/t-00"), Some(head));
    assert_eq!(r.git.rev("refs/spruce/branches/none"), None);
    assert_eq!(r.git.rev(&format!("{base}^{{commit}}")), Some(base.clone()));
    assert_eq!(r.git.rev("refs/remotes/origin/HEAD"), Some(base));
    assert_eq!(starts(&trace).len(), before, "{:?}", starts(&trace));
}

#[test]
fn signing_settings_keep_the_record_in_process() {
    let tmp = tempfile::tempdir().unwrap();
    let (clone, base) = slot(tmp.path(), 1, None).unwrap();
    // `git commit-tree` itself does not sign for `commit.gpgsign` (only `-S` does): the record is the unsigned one
    // git would write, written in process
    git(&clone, &["config", "commit.gpgsign", "true"]);
    git(&clone, &["config", "user.signingkey", "/nonexistent/key"]);
    let trace = tmp.path().join("trace.json");
    let (c, m) = write_adopt(&clone, &trace, "cm/t-00", &base);
    let subs = subcommands(&trace);
    assert!(!subs.iter().any(|s| matches!(s.as_str(), "hash-object" | "mktree" | "commit-tree")), "{subs:?}");
    reads_back(&clone, &tmp.path().join("read.json"), &c, &m);
}

#[test]
fn reftable_repository_gives_the_same_record() {
    let tmp = tempfile::tempdir().unwrap();
    let Some((clone, base)) = slot(tmp.path(), 1, Some("reftable")) else {
        eprintln!("skipped: this git cannot create a reftable repository");
        return;
    };
    assert!(clone.join(".git/reftable").is_dir());
    let trace = tmp.path().join("trace.json");
    let (c, m) = write_adopt(&clone, &trace, "cm/t-00", &base);
    assert_eq!(m.head, git(&clone, &["rev-parse", "cm/t-00"]));
    assert_eq!(m.base, base);
    reads_back(&clone, &tmp.path().join("read.json"), &c, &m);
    // refs are not read from files here: git answers
    assert!(subcommands(&trace).iter().filter(|s| *s == "rev-parse").count() > 1, "{:?}", starts(&trace));
}

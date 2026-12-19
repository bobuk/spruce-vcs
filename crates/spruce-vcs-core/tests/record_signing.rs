//! Branch records under signing settings. `git commit-tree` does not sign without `-S`, so a record written through
//! git (`hash-object` x2, `mktree`, `commit-tree`) is unsigned whatever `commit.gpgsign` says; spruce writes that
//! same record in process: with `commit.gpgsign=true` and a key that does not exist, a record write and a record
//! change start no git process, and the commit is byte for byte the one written without the settings (but for the
//! time). Where git must write the commit (no identity in the environment, a commit encoding), the blobs and the
//! tree are still written in process and only `git commit-tree` runs, with the old path's bytes.
//!
//! Everything lives in a temporary folder: `HOME` and the test's own `GIT_CONFIG_GLOBAL`. The real global git
//! config and signing key are never read.

use spruce_vcs_core::git::Git;
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::{Identity, Main, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;

const DATES: [(&str, &str); 2] = [("GIT_AUTHOR_DATE", "1700000000 +0100"), ("GIT_COMMITTER_DATE", "1700000000 +0100")];

const SIGNING: &str = "[commit]\n\tgpgsign = true\n[gpg]\n\tformat = ssh\n[user]\n\tsigningkey = /nonexistent/key\n";

/// The test's own world: a home and a global config.
struct World {
    home: PathBuf,
    config: PathBuf,
    repo: PathBuf,
}

impl World {
    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".into(), self.home.to_string_lossy().into()),
            ("XDG_CONFIG_HOME".into(), self.home.join(".config").to_string_lossy().into()),
            ("GIT_CONFIG_GLOBAL".into(), self.config.to_string_lossy().into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            // no fsmonitor daemon for test repositories
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
            ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ]
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(&self.repo)
            .args(args)
            .envs(self.env())
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            // the test's own commits (`main`) are the same in every world, whatever second they are made in
            .envs(DATES)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    fn opts(&self, trace: &Path, identity: Option<Identity>, dates: bool) -> Options {
        let mut git_env = self.env();
        git_env.push(("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into()));
        if dates {
            git_env.extend(DATES.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        }
        Options { identity, main: Some(Main::Local("main".into())), git_env, ..Options::default() }
    }
}

/// A repository with one commit on `main`; `extra`: more of the test's global config.
fn world(tmp: &Path, extra: &str) -> World {
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let config = tmp.join("gitconfig");
    std::fs::write(&config, format!("[user]\n\tname = Config User\n\temail = config@example.com\n{extra}")).unwrap();
    let repo = tmp.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let w = World { home, config, repo };
    w.git(&["init", "-q", "-b", "main"]);
    std::fs::write(w.repo.join("a.txt"), "a\n").unwrap();
    w.git(&["add", "-A"]);
    w.git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "start"]);
    // `Repo::open` trusts a kept config only when its files were written a little before it read them
    std::thread::sleep(std::time::Duration::from_millis(40));
    w
}

/// The git processes started since `from` bytes into the trace: (next offset, subcommand of each).
fn started(trace: &Path, from: usize) -> (usize, Vec<String>) {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    let subs = text[from..]
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["event"] == "start")
        .map(|v| {
            let argv: Vec<String> =
                v["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap_or_default().to_string()).collect();
            let mut i = 1;
            while argv.get(i).is_some_and(|a| a == "-c") {
                i += 2;
            }
            argv.get(i).cloned().unwrap_or_default()
        })
        .collect();
    (text.len(), subs)
}

fn record(name: &str, head: &str) -> BranchMeta {
    BranchMeta {
        name: name.into(),
        author: "T <t@example.com>".into(),
        created: "2026-12-17T00:00:00Z".into(),
        base: head.into(),
        status: Status::Open,
        head: head.into(),
        description: "A record\n\nwith a description.\n".into(),
        ..BranchMeta::default()
    }
}

fn identity() -> Identity {
    Identity { name: "Runner".into(), email: "runner@example.com".into(), signing_key: None }
}

/// `git cat-file commit` with the times of the author and committer lines taken out.
fn timeless(w: &World, commit: &str) -> String {
    w.git(&["cat-file", "commit", commit])
        .split('\n')
        .map(|l| match l.split_once(' ') {
            Some((k @ ("author" | "committer"), rest)) => {
                let who = rest.rsplitn(3, ' ').nth(2).unwrap_or(rest);
                format!("{k} {who} <time>")
            }
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tree(w: &World, commit: &str) -> String {
    w.git(&["rev-parse", &format!("{commit}^{{tree}}")])
}

/// The record `meta::write` makes by the old path: a `Git` without the fast handle (`hash-object` x2, `mktree`,
/// `commit-tree`), the 4 processes checked.
fn old_path(repo: &Repo, trace: &Path, m: &BranchMeta, head: &str) -> String {
    let old_git = Git::with_envs(&repo.root, repo.git.envs().to_vec());
    let (from, _) = started(trace, 0);
    let c = meta::write(&old_git, m, &[head.to_string()], "start").unwrap();
    let (_, subs) = started(trace, from);
    assert_eq!(subs, ["hash-object", "hash-object", "mktree", "commit-tree"], "old path");
    c
}

#[test]
fn a_record_under_signing_settings_starts_no_git_process() {
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), SIGNING);
    let trace = tmp.path().join("trace.json");
    let repo = Repo::open(&w.repo, w.opts(&trace, Some(identity()), false)).unwrap();
    let head = w.git(&["rev-parse", "main"]);
    let name = "feature";

    // a record write
    let (from, _) = started(&trace, 0);
    let c = meta::write(&repo.git, &record(name, &head), std::slice::from_ref(&head), "start").unwrap();
    let (_, subs) = started(&trace, from);
    assert!(subs.is_empty(), "meta::write: {subs:?}");
    let text = w.git(&["cat-file", "commit", &c]);
    assert!(!text.contains("gpgsig"), "{text}");
    w.git(&["update-ref", &meta::meta_ref(name), &c]);

    // a record change
    let (from, _) = started(&trace, 0);
    meta::mutate(&repo, name, "ready", |m| {
        m.ready_head = Some(m.head.clone());
        Ok(())
    })
    .unwrap();
    let (_, subs) = started(&trace, from);
    assert!(subs.is_empty(), "meta::mutate: {subs:?}");
    let changed = w.git(&["rev-parse", &meta::meta_ref(name)]);
    assert_ne!(changed, c);
    assert!(!w.git(&["cat-file", "commit", &changed]).contains("gpgsig"));
    let (m, _) = meta::read(&repo.git, name).unwrap().unwrap();
    assert_eq!(m.ready_head.as_deref(), Some(head.as_str()));

    // the same as git writes it (unsigned: `commit-tree` without `-S`), and as without the settings
    let old = old_path(&repo, &trace, &record(name, &head), &head);
    assert_eq!(tree(&w, &old), tree(&w, &c));
    assert_eq!(timeless(&w, &old), timeless(&w, &c));
    let plain_tmp = tempfile::tempdir().unwrap();
    let p = world(plain_tmp.path(), "");
    let plain_trace = plain_tmp.path().join("trace.json");
    let plain_repo = Repo::open(&p.repo, p.opts(&plain_trace, Some(identity()), false)).unwrap();
    let plain_head = p.git(&["rev-parse", "main"]);
    let pc =
        meta::write(&plain_repo.git, &record(name, &plain_head), std::slice::from_ref(&plain_head), "start").unwrap();
    // both worlds' `main` is the same commit (fixed dates): the records differ in time only
    assert_eq!(plain_head, head);
    assert_eq!(tree(&p, &pc), tree(&w, &c));
    assert_eq!(timeless(&p, &pc), timeless(&w, &c));
}

#[test]
fn without_identity_only_commit_tree_runs_with_the_old_paths_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), "");
    let trace = tmp.path().join("trace.json");
    let repo = Repo::open(&w.repo, w.opts(&trace, None, true)).unwrap();
    let head = w.git(&["rev-parse", "main"]);
    let m = record("same", &head);
    let old = old_path(&repo, &trace, &m, &head);
    let (from, _) = started(&trace, 0);
    let new = meta::write(&repo.git, &m, std::slice::from_ref(&head), "start").unwrap();
    let (_, subs) = started(&trace, from);
    assert_eq!(subs, ["commit-tree"], "new path");
    assert_eq!(tree(&w, &old), tree(&w, &new));
    let text = w.git(&["cat-file", "commit", &new]);
    assert!(text.contains("\nauthor Config User <config@example.com> 1700000000 +0100\n"), "{text}");
    assert_eq!(w.git(&["cat-file", "commit", &old]), text);
    assert_eq!(old, new);
}

#[test]
fn a_commit_encoding_sends_only_commit_tree_through_git() {
    let tmp = tempfile::tempdir().unwrap();
    let w = world(tmp.path(), &format!("[i18n]\n\tcommitEncoding = ISO-8859-1\n{SIGNING}"));
    let trace = tmp.path().join("trace.json");
    let repo = Repo::open(&w.repo, w.opts(&trace, Some(identity()), true)).unwrap();
    let head = w.git(&["rev-parse", "main"]);
    let m = record("enc", &head);
    let old = old_path(&repo, &trace, &m, &head);
    let (from, _) = started(&trace, 0);
    let new = meta::write(&repo.git, &m, std::slice::from_ref(&head), "start").unwrap();
    let (_, subs) = started(&trace, from);
    assert_eq!(subs, ["commit-tree"], "new path");
    let text = w.git(&["cat-file", "commit", &new]);
    assert!(text.contains("\nencoding ISO-8859-1\n"), "{text}");
    assert!(!text.contains("gpgsig"), "{text}");
    assert_eq!(w.git(&["cat-file", "commit", &old]), text);
    assert_eq!(old, new);
}

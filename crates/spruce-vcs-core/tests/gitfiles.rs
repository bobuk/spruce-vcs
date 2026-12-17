//! `gitfiles` (what `Repo::open`, `has_remote` and the merge driver read from the files instead of starting git)
//! answers as git does: `rev-parse` for the places, `config -l -z` for the config, `remote get-url` for remotes; and
//! leaves to git (`None`) what it does not follow. Run under `GIT_CONFIG_GLOBAL=/dev/null`; the global config of
//! each case is a file of the test, given in the environment.

use spruce_vcs_core::gitfiles;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git_env(global: &Path) -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), global.to_string_lossy().into_owned()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_AUTHOR_NAME".into(), "T".into()),
        ("GIT_AUTHOR_EMAIL".into(), "t@example.com".into()),
        ("GIT_COMMITTER_NAME".into(), "T".into()),
        ("GIT_COMMITTER_EMAIL".into(), "t@example.com".into()),
    ]
}

fn git_out(dir: &Path, args: &[&str], env: &[(String, String)]) -> (bool, Vec<u8>) {
    let out = Command::new("git").current_dir(dir).args(args).envs(env.iter().cloned()).output().unwrap();
    (out.status.success(), out.stdout)
}

fn git(dir: &Path, args: &[&str], env: &[(String, String)]) -> String {
    let (ok, out) = git_out(dir, args, env);
    assert!(ok, "git {args:?} in {}", dir.display());
    String::from_utf8_lossy(&out).trim_end().to_string()
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spruce-gitfiles-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// `git config -l -z` as (key, value) pairs.
fn git_config(dir: &Path, env: &[(String, String)]) -> Vec<(String, String)> {
    let (ok, out) = git_out(dir, &["config", "-l", "-z"], env);
    assert!(ok);
    out.split(|&b| b == 0)
        .filter(|e| !e.is_empty())
        .map(|e| {
            let e = String::from_utf8_lossy(e);
            match e.split_once('\n') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => (e.to_string(), String::new()),
            }
        })
        .collect()
}

/// The files' answers for the worktree `dir` are git's.
fn same_as_git(dir: &Path, env: &[(String, String)]) {
    let f = gitfiles::open(dir, env).unwrap_or_else(|| panic!("the files do not tell for {}", dir.display()));
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--absolute-git-dir",
        "--git-common-dir",
        "--show-object-format",
    ];
    let rp = git(dir, &args, env);
    let lines: Vec<&str> = rp.lines().collect();
    assert_eq!(f.root, PathBuf::from(lines[0]));
    assert_eq!(f.git_dir, PathBuf::from(lines[1]));
    assert_eq!(f.common_dir, PathBuf::from(lines[2]));
    assert_eq!(f.format, lines[3]);
    assert_eq!(f.config, git_config(dir, env), "config of {}", dir.display());
    let (top, common) = gitfiles::worktree_dirs(dir, env).unwrap();
    assert_eq!((top, common), (f.root.clone(), f.common_dir.clone()));
    for remote in ["origin", "Other.Name", "none"] {
        let (ok, _) = git_out(dir, &["remote", "get-url", remote], env);
        let files = gitfiles::remote_configured(&f.git_dir, &f.common_dir, env, remote);
        assert_eq!(files, Some(ok), "remote {remote} in {}", dir.display());
    }
}

const GLOBAL: &str = "\u{feff}# a global config\n[user]\n\tname = \"Some  One\" ; comment\n\temail=one@example.com\n\
    [Alias \"Sub.Section\"]\n  Long = log \\\n  --oneline\n[core]\n\tautocrlf\n\teditor = \"vi\\t-x\" # tab\n\
    [color.UI]\nflag = yes\n";

#[test]
fn the_files_say_what_git_says() {
    let d = tmp("plain");
    let global = d.join("global.config");
    std::fs::write(&global, GLOBAL).unwrap();
    let mut env = git_env(&global);
    let work = d.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"], &env);
    git(&work, &["config", "remote.origin.url", "/nowhere.git"], &env);
    git(&work, &["config", "remote.Other.Name.fetch", "+refs/heads/*:refs/remotes/o/*"], &env);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "start"], &env);
    same_as_git(&work, &env);
    // a linked worktree, seen through a symlink too
    let linked = d.join("linked");
    git(&work, &["worktree", "add", "-q", "--detach", &linked.to_string_lossy()], &env);
    same_as_git(&linked, &env);
    let link = d.join("link");
    std::os::unix::fs::symlink(&linked, &link).unwrap();
    same_as_git(&link, &env);
    // per-worktree config
    git(&work, &["config", "extensions.worktreeConfig", "true"], &env);
    git(&linked, &["config", "--worktree", "spruce.main", "dev"], &env);
    same_as_git(&linked, &env);
    same_as_git(&work, &env);
    // config from the environment
    env.push(("GIT_CONFIG_COUNT".into(), "2".into()));
    env.push(("GIT_CONFIG_KEY_0".into(), "User.Name".into()));
    env.push(("GIT_CONFIG_VALUE_0".into(), "Env Name".into()));
    env.push(("GIT_CONFIG_KEY_1".into(), "Remote.Env.URL".into()));
    env.push(("GIT_CONFIG_VALUE_1".into(), "/x.git".into()));
    same_as_git(&work, &env);
    // a legacy remotes file: git decides
    std::fs::create_dir_all(work.join(".git/remotes")).unwrap();
    std::fs::write(work.join(".git/remotes/none"), "URL: /x\n").unwrap();
    let f = gitfiles::open(&work, &env).unwrap();
    assert_eq!(gitfiles::remote_configured(&f.git_dir, &f.common_dir, &env, "none"), None);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn what_the_files_do_not_settle_is_left_to_git() {
    let d = tmp("left");
    let global = d.join("global.config");
    std::fs::write(&global, "[user]\n\tname = x\n").unwrap();
    let env = git_env(&global);
    let work = d.join("work");
    std::fs::create_dir_all(work.join("sub")).unwrap();
    git(&work, &["init", "-q", "-b", "main"], &env);
    assert!(gitfiles::open(&work, &env).is_some());
    // not the worktree root
    assert!(gitfiles::open(&work.join("sub"), &env).is_none());
    // variables that move the repository or add config
    for k in ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_CONFIG_PARAMETERS", "GIT_CONFIG"] {
        let mut e = env.clone();
        e.push((k.into(), work.join(".git").to_string_lossy().into_owned()));
        assert!(gitfiles::open(&work, &e).is_none(), "{k}");
    }
    // an include
    std::fs::write(&global, "[include]\n\tpath = other\n").unwrap();
    assert!(gitfiles::open(&work, &env).is_none());
    std::fs::write(&global, "[user]\n\tname = x\n").unwrap();
    // a bare repository, a worktree set in the config, an unknown extension
    git(&work, &["config", "core.bare", "true"], &env);
    assert!(gitfiles::open(&work, &env).is_none());
    assert!(gitfiles::worktree_dirs(&work, &env).is_none());
    git(&work, &["config", "core.bare", "false"], &env);
    git(&work, &["config", "core.worktree", &work.to_string_lossy()], &env);
    assert!(gitfiles::open(&work, &env).is_none());
    git(&work, &["config", "--unset", "core.worktree"], &env);
    git(&work, &["config", "core.repositoryformatversion", "1"], &env);
    // (git refuses to work in such a repository: its config is edited from outside)
    let cfg = work.join(".git/config").to_string_lossy().into_owned();
    git(&d, &["config", "-f", &cfg, "extensions.somethingNew", "true"], &env);
    assert!(gitfiles::open(&work, &env).is_none());
    git(&d, &["config", "-f", &cfg, "--unset", "extensions.somethingNew"], &env);
    assert!(gitfiles::open(&work, &env).is_some());
    // the merge driver's view: command-line config is fine unless it places the worktree; GIT_DIR naming the same
    // git dir is fine
    let mut e = env.clone();
    e.push(("GIT_CONFIG_PARAMETERS".into(), "'attr.tree'='abc'".into()));
    e.push(("GIT_DIR".into(), work.join(".git").to_string_lossy().into_owned()));
    assert!(gitfiles::worktree_dirs(&work, &e).is_some());
    e.push(("GIT_CONFIG_PARAMETERS".into(), "'core.worktree'='/x'".into()));
    assert!(gitfiles::worktree_dirs(&work, &e).is_none());
    std::fs::remove_dir_all(&d).unwrap();
}

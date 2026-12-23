//! A GitHub for tests, on this machine only: bare repositories in the test's folder that a push reaches as
//! `git@github.com:fixture/<name>`, and a `gh` that says those are private. Full records and journals are exchanged only
//! with a repository known to be private; a plain folder is one that nobody can tell anything about.

use std::path::{Path, PathBuf};

/// Names (what they begin with) of the bare repositories that are private.
const PRIVATE: [&str; 3] = ["remote", "origin", "second"];

fn file(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../spruce-vcs/tests/common").join(name)
}

/// The ssh of the tests in git's config: `git@github.com:<owner>/<path>` is `<root>/<path>`.
pub fn ssh(root: &Path) -> String {
    let script = file("ssh.sh");
    format!("[core]\n\tsshCommand = \"sh '{}' '{}'\"\n[ssh]\n\tvariant = simple\n", script.display(), root.display())
}

/// Git config that makes the bare repositories of the tests in `root` private ones, as far as a push can tell.
pub fn private_remotes(root: &Path) -> String {
    let rule = |name: &&str| {
        format!(
            "[url \"git@github.com:fixture/{name}\"]\n\tpushInsteadOf = {root}/{name}\n\tpushInsteadOf = file://{root}/{name}\n",
            root = root.display()
        )
    };
    PRIVATE.iter().map(rule).collect::<String>() + &ssh(root)
}

/// `PATH` with the `gh` of the tests first (`bin/gh`).
pub fn path_with_gh() -> String {
    format!("{}:{}", file("bin").display(), std::env::var("PATH").unwrap_or_default())
}

/// The environment that goes with [`private_remotes`], for `Options::git_env`.
pub fn env(root: &Path) -> Vec<(String, String)> {
    let set = [("PATH", path_with_gh()), ("HOME", root.to_string_lossy().into_owned())];
    let mut env: Vec<(String, String)> = set.map(|(k, v)| (k.to_string(), v)).to_vec();
    env.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    env
}

//! Sparse worktrees: only some directories of the tree are checked out (git's cone mode: those directories, the
//! files at the top level and the files directly in their parent directories). The rest stays in the index with
//! the skip-worktree bit, so commits, merges and snapshots still carry the whole tree.
//!
//! Paths are always relative to the root of the worktree. `spruce clone --path` adds a partial clone
//! (`--filter=blob:none`): the contents of files outside the cone are fetched only when something reads them.

use crate::error::{DIRTY, Error, Result, USAGE};
use crate::git::Git;
use crate::output::Out;
use crate::repo::Repo;
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};

/// The sparse checkout of a worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sparse {
    /// Cone mode (directories); `false`: hand-written patterns, listed as they are in `paths`.
    pub cone: bool,
    pub paths: Vec<String>,
}

/// What a new worktree checks out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Checkout {
    /// The same as the worktree it is made from (git copies the sparse settings).
    #[default]
    Inherit,
    /// Only these directories (cone mode).
    Paths(Vec<String>),
    /// Everything.
    Full,
}

impl Checkout {
    /// From `--path P...` and `--full`.
    pub fn from_args(paths: Vec<String>, full: bool) -> Checkout {
        if full {
            Checkout::Full
        } else if paths.is_empty() {
            Checkout::Inherit
        } else {
            Checkout::Paths(paths)
        }
    }
}

/// Quick test, without running git: a worktree that never had a sparse checkout has no pattern file.
fn may_be_sparse(git_dir: &Path) -> bool {
    git_dir.join("info/sparse-checkout").is_file()
}

/// True when the worktree (git runner `git`, git directory `git_dir`) has a sparse checkout.
pub fn is_sparse(git: &Git, git_dir: &Path) -> bool {
    may_be_sparse(git_dir) && git.run(&["config", "--type=bool", "core.sparseCheckout"]).is_ok_and(|v| v == "true")
}

/// The sparse checkout of a worktree, `None` when it has everything.
pub fn of(git: &Git, git_dir: &Path) -> Option<Sparse> {
    if !is_sparse(git, git_dir) {
        return None;
    }
    let cone = git.run(&["config", "--type=bool", "core.sparseCheckoutCone"]).is_ok_and(|v| v == "true");
    let paths = git
        .run(&["sparse-checkout", "list"])
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    Some(Sparse { cone, paths })
}

/// The sparse checkout of the repository's worktree.
pub fn current(repo: &Repo) -> Option<Sparse> {
    of(&repo.git, &repo.git_dir)
}

/// Cone directories as given on the command line, made canonical: relative to the root, no `./`, no trailing
/// `/`, sorted, without duplicates. `..`, absolute paths and the root itself are refused.
pub fn normalize(paths: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for p in paths {
        let t = p.trim();
        let bad = |why: &str| Error::new(USAGE, "bad_path", format!("{p}: {why}"));
        if t.starts_with('/') || Path::new(t).is_absolute() {
            return Err(bad("sparse paths are relative to the root of the worktree"));
        }
        let parts: Vec<&str> = t.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
        if parts.contains(&"..") {
            return Err(bad("sparse paths are relative to the root of the worktree, without .."));
        }
        if parts.is_empty() {
            return Err(bad("the whole tree is not a sparse path").next("spruce sparse disable"));
        }
        out.push(parts.join("/"));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Whether `path` (a file, relative to the root) is checked out under the cone of `dirs`: files at the top level,
/// everything under a directory of the cone, and the files directly in the directories above one.
pub fn in_cone(path: &str, dirs: &[String]) -> bool {
    let parent = match path.rsplit_once('/') {
        None => return true,
        Some((p, _)) => p,
    };
    dirs.iter().any(|d| {
        path.strip_prefix(d.as_str()).is_some_and(|r| r.starts_with('/'))
            || d.strip_prefix(parent).is_some_and(|r| r.starts_with('/'))
    })
}

/// Check `dirs` against the tree of `rev`: a file is refused (cone mode takes directories); returns the ones the
/// tree does not have (allowed: a directory the task is about to create).
fn check_dirs(git: &Git, rev: &str, dirs: &[String]) -> Result<Vec<String>> {
    if git.rev(rev).is_none() {
        return Ok(vec![]);
    }
    let input: String = dirs.iter().map(|d| format!("{rev}:{d}\n")).collect();
    let out = git.run_input(&["cat-file", "--batch-check=%(objecttype)"], Some(input.as_bytes()))?;
    let mut missing = vec![];
    for (d, line) in dirs.iter().zip(out.lines()) {
        match line.trim() {
            "tree" => {}
            "blob" | "commit" => {
                return Err(Error::new(
                    USAGE,
                    "not_a_directory",
                    format!("{d} is a file: a sparse checkout takes directories (top-level files are always there)"),
                ));
            }
            _ => missing.push(d.clone()),
        }
    }
    Ok(missing)
}

/// Turn on the cone `dirs` in a worktree whose index is still empty (`--no-checkout`), then check it out.
fn checkout_cone(git: &Git, dirs: &[String]) -> Result<()> {
    let mut args: Vec<String> = ["sparse-checkout", "set", "--cone", "--"].map(String::from).to_vec();
    args.extend(dirs.iter().cloned());
    git.run_owned(&args)?;
    if git.rev("HEAD").is_some() {
        git.run(&["read-tree", "-mu", "HEAD"])?;
    }
    Ok(())
}

/// `git worktree add -b NAME DIR HEAD` with the checkout `how`. Returns the new worktree's sparse checkout.
pub fn add_worktree(repo: &Repo, name: &str, dir: &Path, head: &str, how: &Checkout) -> Result<Option<Sparse>> {
    let d = dir.to_string_lossy();
    let wt = repo.git.at(dir);
    match how {
        // git copies the sparse settings of the worktree it runs in to the new one
        Checkout::Inherit => {
            repo.git.run(&["worktree", "add", "-q", "-b", name, &d, head])?;
        }
        Checkout::Full if current(repo).is_none() => {
            repo.git.run(&["worktree", "add", "-q", "-b", name, &d, head])?;
        }
        Checkout::Full => {
            repo.git.run(&["worktree", "add", "-q", "--no-checkout", "-b", name, &d, head])?;
            wt.run(&["sparse-checkout", "disable"])?;
            wt.run(&["read-tree", "-mu", "HEAD"])?;
        }
        Checkout::Paths(p) => {
            let dirs = normalize(p)?;
            check_dirs(&repo.git, head, &dirs)?;
            repo.git.run(&["worktree", "add", "-q", "--no-checkout", "-b", name, &d, head])?;
            checkout_cone(&wt, &dirs)?;
        }
    }
    let gd = PathBuf::from(wt.run(&["rev-parse", "--absolute-git-dir"])?);
    Ok(of(&wt, &gd))
}

/// After a fresh `git clone --no-checkout`: check out only `dirs`.
pub fn clone_checkout(git: &Git, dirs: &[String]) -> Result<Vec<String>> {
    let missing = check_dirs(git, "HEAD", dirs)?;
    checkout_cone(git, dirs)?;
    Ok(missing)
}

/// For `status`: the sparse checkout as JSON (`null` when the worktree has everything).
pub fn to_json(s: &Option<Sparse>) -> serde_json::Value {
    match s {
        Some(s) => json!({ "cone": s.cone, "paths": s.paths }),
        None => serde_json::Value::Null,
    }
}

/// One line for human output: `sparse: a, b/c`.
pub fn describe(s: &Sparse) -> String {
    let what = if s.paths.is_empty() { "(top-level files only)".to_string() } else { s.paths.join(", ") };
    if s.cone { format!("sparse: {what}") } else { format!("sparse (patterns): {what}") }
}

fn report(repo: &Repo, verb: &str, missing: Vec<String>) -> Out {
    let s = current(repo);
    let mut human = match &s {
        Some(s) => format!("{verb}; {}", describe(s)),
        None => format!("{verb}; the worktree has every file"),
    };
    if !missing.is_empty() {
        human.push_str(&format!("\nnot in the tree (yet): {}", missing.join(", ")));
    }
    Out::new(
        human,
        json!({
            "sparse": s.is_some(),
            "cone": s.as_ref().is_some_and(|s| s.cone),
            "paths": s.as_ref().map(|s| s.paths.clone()).unwrap_or_default(),
            "missing": missing,
        }),
    )
}

/// `spruce sparse list`
pub fn list_cmd(repo: &Repo) -> Result<Out> {
    let s = current(repo);
    let human = match &s {
        Some(s) => describe(s),
        None => "not sparse: the worktree has every file".to_string(),
    };
    let out = Out::new(
        human,
        json!({
            "sparse": s.is_some(),
            "cone": s.as_ref().is_some_and(|s| s.cone),
            "paths": s.as_ref().map(|s| s.paths.clone()).unwrap_or_default(),
        }),
    );
    Ok(if s.is_some() { out } else { out.next("spruce sparse set <dir>...") })
}

/// Uncommitted changes (tracked or untracked, not ignored) that a checkout of `dirs` would leave outside it.
fn dirty_outside(repo: &Repo, dirs: &[String]) -> Result<Vec<String>> {
    let out = repo.git.run(&["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames"])?;
    Ok(out.split('\0').filter(|e| e.len() > 3).map(|e| e[3..].to_string()).filter(|p| !in_cone(p, dirs)).collect())
}

/// `spruce sparse set DIR...` (`add`: to the current ones): check out only these directories. Refused (exit 4)
/// when uncommitted changes would be left outside the new cone.
pub fn set_cmd(repo: &Repo, paths: Vec<String>, add: bool) -> Result<Out> {
    if paths.is_empty() {
        return Err(Error::new(USAGE, "usage", "name the directories to check out").next("spruce sparse list"));
    }
    if repo.merge_in_progress() {
        return Err(Error::new(USAGE, "merge_in_progress", "finish or abort the pull first"));
    }
    let mut dirs = normalize(&paths)?;
    if add {
        match current(repo) {
            None => {
                return Err(Error::new(USAGE, "not_sparse", "the worktree has every file already")
                    .next(format!("spruce sparse set {}", dirs.join(" "))));
            }
            Some(s) if !s.cone => {
                return Err(Error::new(
                    USAGE,
                    "not_cone",
                    "the sparse checkout uses hand-written patterns: `spruce sparse set` replaces them with directories",
                ));
            }
            Some(s) => {
                dirs.extend(s.paths);
                dirs = normalize(&dirs)?;
            }
        }
    }
    let missing = check_dirs(&repo.git, "HEAD", &dirs)?;
    let outside = dirty_outside(repo, &dirs)?;
    if !outside.is_empty() {
        return Err(Error::new(
            DIRTY,
            "dirty_outside",
            format!("uncommitted changes outside the new sparse paths: {}", outside.join(", ")),
        )
        .data(json!({ "paths": outside }))
        .next("spruce commit")
        .next(format!("spruce sparse add {}", dirs.join(" "))));
    }
    let mut args: Vec<String> = ["sparse-checkout", "set", "--cone", "--"].map(String::from).to_vec();
    args.extend(dirs.iter().cloned());
    repo.git.run_owned(&args)?;
    Ok(report(repo, if add { "added" } else { "set" }, missing))
}

/// `spruce sparse disable`: check out every file again.
pub fn disable_cmd(repo: &Repo) -> Result<Out> {
    if current(repo).is_none() {
        return Ok(report(repo, "nothing to do", vec![]));
    }
    if repo.merge_in_progress() {
        return Err(Error::new(USAGE, "merge_in_progress", "finish or abort the pull first"));
    }
    repo.git.run(&["sparse-checkout", "disable"])?;
    Ok(report(repo, "disabled", vec![]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cone() {
        let d = vec!["a/b".to_string(), "c".to_string()];
        assert!(in_cone("top.txt", &d));
        assert!(in_cone("a/file", &d));
        assert!(in_cone("a/b/x/y", &d));
        assert!(in_cone("c/z", &d));
        assert!(!in_cone("a/other/x", &d));
        assert!(!in_cone("a/bc/x", &d));
        assert!(!in_cone("cd/x", &d));
        assert!(!in_cone("d/x", &d));
        assert!(in_cone("x", &[]));
        assert!(!in_cone("a/x", &[]));
    }

    #[test]
    fn normalizes() {
        let n = normalize(&["./a/".into(), "b//c".into(), "a".into()]).unwrap();
        assert_eq!(n, vec!["a".to_string(), "b/c".to_string()]);
        assert!(normalize(&["../x".into()]).is_err());
        assert!(normalize(&["/x".into()]).is_err());
        assert!(normalize(&[".".into()]).is_err());
    }
}

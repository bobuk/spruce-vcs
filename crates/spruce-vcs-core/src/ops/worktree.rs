//! Worktrees: one per task, so several agents work in parallel. Creating one is made cheap by cloning the
//! main worktree's ignored build caches copy-on-write and by git's file-system monitor.

use crate::error::{DIRTY, Error, Result, USAGE};
use crate::git::Git;
use crate::meta::{self, Status};
use crate::output::Out;
use crate::repo::Repo;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct Wt {
    pub path: PathBuf,
    pub head: String,
    pub branch: Option<String>,
    pub main: bool,
}

/// All worktrees of the repository; the first one is the main worktree.
pub fn all(repo: &Repo) -> Vec<Wt> {
    let out = repo.git.run(&["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut list: Vec<Wt> = vec![];
    for block in out.split("\n\n") {
        let mut wt = Wt { path: PathBuf::new(), head: String::new(), branch: None, main: list.is_empty() };
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                wt.path = PathBuf::from(p);
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                wt.head = h.to_string();
            } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
                wt.branch = Some(b.to_string());
            }
        }
        if !wt.path.as_os_str().is_empty() {
            list.push(wt);
        }
    }
    list
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

pub fn main_root(repo: &Repo) -> PathBuf {
    all(repo).into_iter().next().map(|w| w.path).unwrap_or_else(|| repo.root.clone())
}

/// A branch name as one directory name: `/` becomes `~`, which git forbids in branch names, so two branches never
/// get the same directory (`cm/t1` → `cm~t1`, while `cm-t1` stays `cm-t1`).
pub fn dir_name(branch: &str) -> String {
    branch.replace('/', "~")
}

/// `worktree.dir` with `{repo}` and `{branch}` filled in, relative to the main worktree.
pub fn default_dir(repo: &Repo, branch: &str) -> PathBuf {
    let root = main_root(repo);
    let name = root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let rel = repo.config.worktree.dir.replace("{repo}", &name).replace("{branch}", &dir_name(branch));
    let p = root.join(rel);
    // normalise `..` without requiring the directory to exist
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Make a fresh worktree ready: fsmonitor, the language rules (`prepare.rs`), extra folders from `worktree.copy`.
pub fn prepare(repo: &Repo, dir: &Path) -> crate::prepare::Prepared {
    let t = Instant::now();
    let cfg = &repo.config.worktree;
    let wt = repo.git.at(dir);
    if crate::fsmonitor::wanted(cfg.fsmonitor, &wt) {
        enable_fsmonitor(&wt);
    }
    let src_root = main_root(repo);
    let rules = crate::prepare::rules_for(repo, dir);
    let mut p = crate::prepare::prepare_worktree(repo, dir, &src_root, &rules);
    if canonical(&src_root) != canonical(dir) {
        let extra: Vec<&String> = cfg.copy.iter().filter(|n| !p.cloned.contains(n)).collect();
        for name in extra {
            let (src, dst) = (src_root.join(name), dir.join(name));
            // only ignored caches: never copy over something the branch tracks
            let ignored = repo.git.at(&src_root).run(&["check-ignore", "-q", "--no-index", name]).is_ok();
            if src.exists() && !dst.exists() && ignored {
                match crate::prepare::clone_dir(&src, &dst) {
                    Ok(m) => {
                        p.cloned.push(name.clone());
                        p.fell_back_to_copy |= m == crate::prepare::CloneMethod::Copy;
                    }
                    Err(e) => p.steps.push(crate::prepare::Step {
                        rule: "copy".into(),
                        action: format!("clone {name}/"),
                        ok: false,
                        method: None,
                        ms: 0,
                        note: Some(e),
                    }),
                }
            }
        }
    }
    p.ms = t.elapsed().as_millis();
    p
}

/// `spruce worktree prepare [PATH] [--rule R]...`
pub fn prepare_cmd(repo: &Repo, path: Option<PathBuf>, rules: Vec<String>) -> Result<Out> {
    use crate::error::{Error, USAGE};
    let dir = path.unwrap_or_else(|| repo.root.clone());
    let parsed: Vec<crate::prepare::Rule> = rules
        .iter()
        .map(|r| {
            crate::prepare::Rule::parse(r).ok_or_else(|| {
                Error::new(USAGE, "bad_rule", format!("unknown rule {r}: uv, pip, node, bundler, go, cargo"))
            })
        })
        .collect::<Result<_>>()?;
    let p = repo.prepare_worktree(&dir, (!parsed.is_empty()).then_some(&parsed[..]));
    let mut human = String::new();
    for s in &p.steps {
        let how = s.method.map(|m| format!(" ({m:?})").to_lowercase()).unwrap_or_default();
        human.push_str(&format!("{} {}: {}{how}, {} ms\n", if s.ok { "ok " } else { "!! " }, s.rule, s.action, s.ms));
        if let Some(n) = &s.note {
            human.push_str(&format!("     {}\n", n.replace('\n', "\n     ")));
        }
    }
    if p.steps.is_empty() {
        human.push_str("no rule applies: set worktree.rules or worktree.prepare\n");
    }
    human.push_str(&format!("{} ms", p.ms));
    Ok(Out::new(human, serde_json::json!({ "dir": dir, "prepared": p })))
}

/// core.fsmonitor (where git has a built-in daemon) and core.untrackedCache, unless configured already.
pub fn enable_fsmonitor(git: &Git) {
    let unset = |k: &str| git.run(&["config", "--get", k]).is_err();
    if (cfg!(target_os = "macos") || cfg!(windows)) && unset("core.fsmonitor") {
        let _ = git.run(&["config", "core.fsmonitor", "true"]);
    }
    if unset("core.untrackedCache") {
        let _ = git.run(&["config", "core.untrackedCache", "true"]);
    }
}

pub fn dirty(repo: &Repo, path: &Path) -> usize {
    repo.git.at(path).run(&["status", "--porcelain"]).map(|s| s.lines().filter(|l| !l.is_empty()).count()).unwrap_or(0)
}

/// Local commits of `branch` that the remote does not have.
fn unpushed(repo: &Repo, branch: &str, head: &str) -> bool {
    match repo.remote_head(branch) {
        Some(r) => r != head && !repo.git.is_ancestor(head, &r),
        None => true,
    }
}

pub fn list(repo: &Repo) -> Result<Out> {
    let here = canonical(&repo.root);
    let mut rows = vec![];
    let mut human = vec![];
    for w in all(repo) {
        let status =
            w.branch.as_deref().and_then(|b| meta::read(&repo.git, b).ok().flatten().map(|x| x.0)).map(|m| m.status);
        let n = dirty(repo, &w.path);
        let current = canonical(&w.path) == here;
        let st = status.map(|s| format!("{s:?}").to_lowercase());
        human.push(format!(
            "{} {:<40} {:<10} {}{}",
            if current { "*" } else { " " },
            w.branch.as_deref().unwrap_or("(detached)"),
            st.as_deref().unwrap_or(if w.main { "main" } else { "-" }),
            w.path.display(),
            if n > 0 { format!("  {n} changed") } else { String::new() }
        ));
        rows.push(json!({ "path": w.path, "branch": w.branch, "head": w.head, "main": w.main, "current": current,
                          "status": st, "changed": n }));
    }
    Ok(Out::new(human.join("\n"), json!({ "worktrees": rows })))
}

pub(crate) fn find(repo: &Repo, target: Option<&str>) -> Result<Wt> {
    let list = all(repo);
    let here = canonical(&repo.root);
    let found = match target {
        None => list.into_iter().find(|w| canonical(&w.path) == here),
        Some(t) => {
            let p = canonical(Path::new(t));
            list.into_iter().find(|w| w.branch.as_deref() == Some(t) || canonical(&w.path) == p)
        }
    };
    found.ok_or_else(|| {
        Error::new(USAGE, "no_worktree", format!("no worktree for '{}'", target.unwrap_or(".")))
            .next("spruce worktree list")
    })
}

pub(crate) fn remove_one(repo: &Repo, w: &Wt, force: bool) -> Result<()> {
    if w.main {
        return Err(Error::new(USAGE, "main_worktree", "the main worktree cannot be removed"));
    }
    let n = dirty(repo, &w.path);
    if n > 0 && !force {
        return Err(Error::new(DIRTY, "dirty", format!("{} has {n} uncommitted change(s)", w.path.display()))
            .next(format!("cd {} && spruce commit --push", w.path.display()))
            .next("spruce worktree remove --force <branch>"));
    }
    if let Some(b) = &w.branch
        && !force
        && !matches!(
            meta::read(&repo.git, b).ok().flatten().map(|x| x.0).map(|m| m.status),
            Some(Status::Merged | Status::Closed)
        )
        && unpushed(repo, b, &w.head)
    {
        return Err(Error::new(DIRTY, "unpushed", format!("{b} has commits the remote does not have"))
            .next(format!("cd {} && spruce push", w.path.display())));
    }
    // its fsmonitor daemon would outlive it
    let wt = repo.git.at(&w.path);
    if crate::fsmonitor::is_on(&wt) {
        crate::fsmonitor::stop(&wt);
    }
    let main = repo.git.at(main_root(repo));
    let p = w.path.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&p);
    main.run(&args)?;
    Ok(())
}

pub fn remove(repo: &Repo, target: Option<String>, force: bool) -> Result<Out> {
    let w = find(repo, target.as_deref())?;
    remove_one(repo, &w, force)?;
    let mut out = Out::new(
        format!("removed worktree {} (branch {} is kept)", w.path.display(), w.branch.as_deref().unwrap_or("-")),
        json!({ "removed": w.path, "branch": w.branch }),
    );
    if canonical(&w.path) == canonical(&repo.root) {
        out = out.next(format!("cd {}", main_root(repo).display()));
    }
    Ok(out)
}

/// Remove clean worktrees spruce made whose task is merged or closed, and their local branches; the rules and
/// the background prune are in `worktree_gc`.
pub fn prune(repo: &Repo, dry_run: bool) -> Result<Out> {
<<<<<<< ours (fn prune)
    let _ = repo.fetch_soft();
    let here = canonical(&repo.root);
    let (mut removed, mut kept) = (vec![], vec![]);
    let runs = super::throwaway::prune(repo, dry_run, &mut removed, &mut kept);
    for w in all(repo).into_iter().filter(|w| !w.main && !runs.contains(&w.path)) {
        let (b, status, final_head) = match w.branch.clone() {
            Some(b) => {
                let Some((m, _)) = meta::read(&repo.git, &b).ok().flatten() else { continue };
                if !matches!(m.status, Status::Merged | Status::Closed) {
                    continue;
                }
                (Some(b), format!("{:?}", m.status).to_lowercase(), Some(m.head))
            }
            // detached on main (what `spruce merge` leaves behind): nothing there that main lacks
            None => match repo.main_head() {
                Some(mh) if w.head == mh || repo.git.is_ancestor(&w.head, &mh) => (None, "on main".to_string(), None),
                _ => continue,
            },
        };
        let why = if dirty(repo, &w.path) > 0 {
            Some("uncommitted changes")
        } else if canonical(&w.path) == here {
            Some("it is the current directory")
        } else {
            None
        };
        if let Some(why) = why {
            kept.push(json!({ "path": w.path, "branch": b, "reason": why }));
            continue;
        }
        if !dry_run {
            remove_one(repo, &w, false)?;
            if let (Some(b), Some(fh)) = (&b, &final_head)
                && (w.head == *fh || repo.git.is_ancestor(&w.head, fh))
            {
                let _ = repo.git.run(&["branch", "-q", "-D", b]);
            }
        }
        removed.push(json!({ "path": w.path, "branch": b, "status": status }));
    }
    if !dry_run {
        let _ = repo.git.run(&["worktree", "prune"]);
    }
    let verb = if dry_run { "would remove" } else { "removed" };
    let mut human: Vec<String> = removed
        .iter()
        .map(|r| {
            let b = r["branch"].as_str().map(|b| format!("{b} ")).unwrap_or_default();
            format!("{verb} {} ({b}{})", r["path"].as_str().unwrap_or(""), r["status"].as_str().unwrap_or(""))
        })
        .collect();
    human.extend(
        kept.iter()
            .map(|k| format!("kept {} ({})", k["path"].as_str().unwrap_or(""), k["reason"].as_str().unwrap_or(""))),
    );
    if human.is_empty() {
        human.push("nothing to prune".into());
    }
    Ok(Out::new(human.join("\n"), json!({ "removed": removed, "kept": kept, "dry_run": dry_run })))
||||||| base
    let _ = repo.fetch_soft();
    let here = canonical(&repo.root);
    let (mut removed, mut kept) = (vec![], vec![]);
    for w in all(repo).into_iter().filter(|w| !w.main) {
        let (b, status, final_head) = match w.branch.clone() {
            Some(b) => {
                let Some((m, _)) = meta::read(&repo.git, &b).ok().flatten() else { continue };
                if !matches!(m.status, Status::Merged | Status::Closed) {
                    continue;
                }
                (Some(b), format!("{:?}", m.status).to_lowercase(), Some(m.head))
            }
            // detached on main (what `spruce merge` leaves behind): nothing there that main lacks
            None => match repo.main_head() {
                Some(mh) if w.head == mh || repo.git.is_ancestor(&w.head, &mh) => (None, "on main".to_string(), None),
                _ => continue,
            },
        };
        let why = if dirty(repo, &w.path) > 0 {
            Some("uncommitted changes")
        } else if canonical(&w.path) == here {
            Some("it is the current directory")
        } else {
            None
        };
        if let Some(why) = why {
            kept.push(json!({ "path": w.path, "branch": b, "reason": why }));
            continue;
        }
        if !dry_run {
            remove_one(repo, &w, false)?;
            if let (Some(b), Some(fh)) = (&b, &final_head)
                && (w.head == *fh || repo.git.is_ancestor(&w.head, fh))
            {
                let _ = repo.git.run(&["branch", "-q", "-D", b]);
            }
        }
        removed.push(json!({ "path": w.path, "branch": b, "status": status }));
    }
    if !dry_run {
        let _ = repo.git.run(&["worktree", "prune"]);
    }
    let verb = if dry_run { "would remove" } else { "removed" };
    let mut human: Vec<String> = removed
        .iter()
        .map(|r| {
            let b = r["branch"].as_str().map(|b| format!("{b} ")).unwrap_or_default();
            format!("{verb} {} ({b}{})", r["path"].as_str().unwrap_or(""), r["status"].as_str().unwrap_or(""))
        })
        .collect();
    human.extend(
        kept.iter()
            .map(|k| format!("kept {} ({})", k["path"].as_str().unwrap_or(""), k["reason"].as_str().unwrap_or(""))),
    );
    if human.is_empty() {
        human.push("nothing to prune".into());
    }
    Ok(Out::new(human.join("\n"), json!({ "removed": removed, "kept": kept, "dry_run": dry_run })))
=======
    super::worktree_gc::prune(repo, super::worktree_gc::PruneOpts { dry_run, ..Default::default() })
>>>>>>> theirs
}

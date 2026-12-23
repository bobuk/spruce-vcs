//! File locks: a branch can lock paths no one else may change meanwhile (binary assets, generated files, anything a
//! merge cannot combine). The table is `locks.toml` in the commit chain `refs/spruce/locks/table`, updated with
//! compare-and-swap pushes like branch metadata and fetched with every fetch.
//!
//! A checkpoint, `finish` or `merge` of a branch that changes a path another branch holds is refused (exit 5,
//! naming the holder); with `[locks] required = ["*.png"]` a branch must hold the lock to change such paths. Locks
//! are released when their branch is merged or closed.

use crate::error::{CONFLICT, Error, GENERAL, Result, USAGE};
use crate::meta::{self, Status};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::now;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const REF: &str = "refs/spruce/locks/table";
const FILE: &str = "locks.toml";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Lock {
    /// A file, or a directory (covers everything below it).
    pub path: String,
    pub branch: String,
    pub owner: String,
    pub time: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Table {
    #[serde(default, rename = "lock")]
    pub locks: Vec<Lock>,
}

impl Lock {
    pub fn covers(&self, file: &str) -> bool {
        let p = self.path.trim_end_matches('/');
        file == p || file.strip_prefix(p).is_some_and(|r| r.starts_with('/'))
    }
}

impl Table {
    /// The lock another branch than `branch` holds on `file`.
    pub fn held_by_other(&self, file: &str, branch: &str) -> Option<&Lock> {
        self.locks.iter().find(|l| l.branch != branch && l.covers(file))
    }
    pub fn held_by(&self, file: &str, branch: &str) -> bool {
        self.locks.iter().any(|l| l.branch == branch && l.covers(file))
    }
}

/// The table as this clone knows it (after the last fetch), and its commit.
pub fn read(repo: &Repo) -> Result<(Table, Option<String>)> {
    let Some(found) = repo.git.read_commit_files(REF, &[FILE], &[])? else {
        return Ok((Table::default(), None));
    };
    let (c, files) = (found.commit, found.files);
    let t = files[0].as_ref().map(|(_, b)| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    let table = toml::from_str(&t).map_err(|e| Error::new(crate::error::INTEGRITY, "bad_locks", e.to_string()))?;
    Ok((table, Some(c)))
}

/// The table as it is stored; safe mode may refuse it.
fn text_of(repo: &Repo, table: &Table, msg: &str) -> Result<String> {
    let text = toml::to_string(table).map_err(|e| Error::new(GENERAL, "toml", e.to_string()))?;
    repo.check_record(FILE, text.as_bytes(), msg)?;
    Ok(text)
}

/// The table as the version after `old`.
fn next(repo: &Repo, table: &Table, old: Option<String>, msg: &str) -> Result<RefUpdate> {
    let text = text_of(repo, table, msg)?;
    let blob = repo.write_blob(text.as_bytes())?;
    let tree = repo.write_tree(&[(FILE.to_string(), blob)])?;
    let parents: Vec<String> = old.iter().cloned().collect();
    let c = repo.write_commit(&tree, &parents, msg)?;
    Ok(RefUpdate { src: Some(c), dst: REF.into(), expect: old })
}

/// What [`try_release`] would push; `None`: the branch holds no lock.
pub(crate) fn would_release(repo: &Repo, branch: &str) -> Result<Option<RefUpdate>> {
    let Ok((mut t, old)) = read(repo) else { return Ok(None) };
    let held = t.locks.len();
    t.locks.retain(|l| l.branch != branch);
    if t.locks.len() == held {
        return Ok(None);
    }
    next(repo, &t, old, &releasing(branch)).map(Some)
}

fn releasing(branch: &str) -> String {
    format!("release {branch}'s locks")
}

/// Change the table: fetch, apply `f`, CAS-push; retried when someone else changed it meanwhile.
pub fn mutate<T>(repo: &Repo, msg: &str, mut f: impl FnMut(&mut Table) -> Result<T>) -> Result<T> {
    let mut once = || {
        let _ = repo.fetch_soft();
        let (mut table, old) = read(repo)?;
        let out = f(&mut table)?;
        repo.push(&[next(repo, &table, old, msg)?])?;
        Ok(out)
    };
    for attempt in 0..5 {
        match repo.holding(&mut once) {
            Ok(out) => return Ok(out),
            Err(e) if e.slug == "remote_moved" && attempt < 4 => continue,
            Err(e) => return Err(e),
        }
    }
    Err(Error::new(crate::error::LOCKED, "busy", "the lock table keeps changing; try again"))
}

/// Paths relative to the repository root (given relative to the current directory).
pub(crate) fn rel(repo: &Repo, paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|p| {
            let abs = repo.cwd.join(p);
            let r =
                abs.strip_prefix(&repo.root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone());
            r.trim_end_matches('/').to_string()
        })
        .collect()
}

fn held_err(l: &Lock, file: &str) -> Error {
    Error::new(
        CONFLICT,
        "locked",
        format!(
            "{file} is locked by {} ({}, since {}){}",
            l.branch,
            l.owner,
            l.time.get(..16).unwrap_or(&l.time).replace('T', " "),
            if l.reason.is_empty() { String::new() } else { format!(": {}", l.reason) }
        ),
    )
    .data(json!({ "path": file, "lock": l }))
}

/// `spruce lock PATH... [--reason R]`: lock paths for the current branch.
pub fn lock_cmd(repo: &Repo, paths: Vec<String>, reason: Option<String>) -> Result<Out> {
    let branch = repo.require_branch()?;
    if paths.is_empty() {
        return Err(Error::new(USAGE, "no_paths", "name the files or directories to lock"));
    }
    let paths = rel(repo, &paths);
    let owner = repo.user();
    let msg = format!("lock {} for {branch}", paths.join(", "));
    let place = |t: &mut Table, p: &String| {
        let here = t.locks.iter().position(|l| l.branch == branch && l.path == *p);
        if here.is_none() {
            t.locks.push(Lock {
                path: p.clone(),
                branch: branch.clone(),
                owner: owner.clone(),
                time: now(),
                reason: reason.clone().unwrap_or_default(),
            });
        }
        (here.unwrap_or(t.locks.len() - 1), here.is_none())
    };
    // each path with the reason, as the table will have them
    let said = paths.iter().flat_map(|p| [p.as_str(), reason.as_deref().unwrap_or_default()]);
    let texts: Vec<&str> = said.chain([msg.as_str()]).collect();
    repo.safe_values("lock", &texts, || {
        let _ = repo.fetch_soft();
        let (mut table, _) = read(repo)?;
        let at = paths.iter().map(|p| place(&mut table, p).0);
        let names = at.flat_map(|i| [format!("{FILE}#lock[{i}].path"), format!("{FILE}#lock[{i}].reason")]);
        Ok(names.chain(["commit-message".to_string()]).collect())
    })?;
    let add = |t: &mut Table| {
        let mut added = vec![];
        for p in &paths {
            // a lock held elsewhere on this path, on a directory above it or on a file below it
            if let Some(l) = t.locks.iter().find(|l| l.branch != branch && (l.covers(p) || covers_path(p, &l.path))) {
                return Err(held_err(l, p).next(format!("spruce locks   # {} holds it", l.branch)));
            }
            if place(t, p).1 {
                added.push(p.clone());
            }
        }
        Ok(added)
    };
    if meta::read(&repo.git, &branch)?.is_none() {
        if repo.is_safe() {
            // the task is not published for a table that is refused then
            let _ = repo.fetch_soft();
            let (mut table, _) = read(repo)?;
            add(&mut table)?;
            text_of(repo, &table, &msg)?;
        }
        crate::ops::work::push_in(repo, false)?;
    }
    let added = mutate(repo, &msg, add)?;
    let out = Out::new(
        format!("{branch} holds {} (released when it is merged or closed)", paths.join(", ")),
        json!({ "branch": branch, "locked": paths, "added": added }),
    );
    Ok(crate::records::tell(repo, out, "the lock holds in this clone and its worktrees only, not for other people")
        .next("spruce locks"))
}

fn covers_path(dir: &str, file: &str) -> bool {
    file.strip_prefix(dir.trim_end_matches('/')).is_some_and(|r| r.starts_with('/'))
}

/// `spruce unlock [PATH...] [--force]`: release the current branch's locks (all of them without paths); `force`
/// breaks another branch's lock.
pub fn unlock_cmd(repo: &Repo, paths: Vec<String>, force: bool) -> Result<Out> {
    let branch = repo.current_branch();
    let paths = rel(repo, &paths);
    if paths.is_empty() && branch.is_none() {
        return Err(Error::new(USAGE, "no_paths", "name the paths to unlock (or run it in the branch)"));
    }
    let removed = mutate(repo, "unlock", |t| {
        let mut removed = vec![];
        for p in &paths {
            match t.locks.iter().find(|l| &l.path == p) {
                None => return Err(Error::new(USAGE, "not_locked", format!("{p} is not locked"))),
                Some(l) if Some(&l.branch) != branch.as_ref() && !force => {
                    return Err(held_err(l, p).next(format!("spruce unlock --force {p}   # break the lock")));
                }
                _ => {}
            }
        }
        t.locks.retain(|l| {
            let gone = if paths.is_empty() { Some(&l.branch) == branch.as_ref() } else { paths.contains(&l.path) };
            if gone {
                removed.push(l.clone());
            }
            !gone
        });
        Ok(removed)
    })?;
    let names: Vec<&str> = removed.iter().map(|l| l.path.as_str()).collect();
    Ok(Out::new(
        if names.is_empty() { "no locks to release".to_string() } else { format!("released {}", names.join(", ")) },
        json!({ "released": removed }),
    ))
}

/// `spruce locks`: every lock.
pub fn list_cmd(repo: &Repo) -> Result<Out> {
    let _ = repo.fetch_to_read();
    let (t, _) = read(repo)?;
    let mut human = String::new();
    for l in &t.locks {
        human.push_str(&format!(
            "{:<40} {:<28} {:<14} {}{}\n",
            l.path,
            l.branch,
            l.owner.split(" <").next().unwrap_or(&l.owner),
            l.time.get(..16).unwrap_or(&l.time).replace('T', " "),
            if l.reason.is_empty() { String::new() } else { format!("  {}", l.reason) }
        ));
    }
    if human.is_empty() {
        human = "no locks".into();
    }
    let data = json!({ "locks": t.locks, "required": repo.config.locks.required,
                       "fetched_secs_ago": crate::fetched::secs_ago(repo, None) });
    let out = Out::new(human, data);
    Ok(crate::records::tell(repo, out, "locks of other clones are not seen here, nor these there"))
}

/// gitignore-like glob: `*` (no `/`), `**` (anything), `?`; a pattern without `/` matches the file name or a
/// directory name on its path.
pub fn glob(pat: &str, path: &str) -> bool {
    fn m(p: &[u8], s: &[u8]) -> bool {
        match p.first() {
            None => s.is_empty(),
            Some(b'*') if p.get(1) == Some(&b'*') => {
                let rest = p[2..].strip_prefix(b"/").unwrap_or(&p[2..]);
                (0..=s.len()).any(|i| m(rest, &s[i..]))
            }
            Some(b'*') => (0..=s.len()).take_while(|&i| i == 0 || s[i - 1] != b'/').any(|i| m(&p[1..], &s[i..])),
            Some(b'?') => !s.is_empty() && s[0] != b'/' && m(&p[1..], &s[1..]),
            Some(c) => s.first() == Some(c) && m(&p[1..], &s[1..]),
        }
    }
    let pat = pat.trim_start_matches('/');
    if pat.contains('/') {
        m(pat.as_bytes(), path.as_bytes()) || m(format!("{}/**", pat.trim_end_matches('/')).as_bytes(), path.as_bytes())
    } else {
        // like .gitignore: the name of the file or of any directory above it
        path.split('/').any(|seg| m(pat.as_bytes(), seg.as_bytes()))
    }
}

/// Refuse when `files` (changed by `branch`) include a path another branch holds, or a required one it does not.
pub fn check(repo: &Repo, branch: &str, files: &[String]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let (t, _) = read(repo)?;
    for f in files {
        if let Some(l) = t.held_by_other(f, branch) {
            return Err(held_err(l, f)
                .next(format!("spruce locks   # wait for {} to land, or ask its owner", l.branch))
                .next(format!("git restore --source=HEAD -- {f}   # drop your change")));
        }
    }
    let required = &repo.config.locks.required;
    for f in files {
        if required.iter().any(|g| glob(g, f)) && !t.held_by(f, branch) {
            return Err(Error::new(CONFLICT, "lock_required", format!("{f} needs a lock (`[locks] required`)"))
                .data(json!({ "path": f }))
                .next(format!("spruce lock {f}")));
        }
    }
    Ok(())
}

/// `check` of the files branch `m` changes up to `head` (`branch_files`); they are not even listed when no lock of
/// another branch and no `[locks] required` pattern could refuse one.
pub(crate) fn check_branch(repo: &Repo, branch: &str, m: &meta::BranchMeta, head: &str) -> Result<()> {
    if repo.config.locks.required.is_empty()
        && read(repo).is_ok_and(|(t, _)| t.locks.iter().all(|l| l.branch == branch))
    {
        return Ok(());
    }
    check(repo, branch, &branch_files(repo, m, head))
}

/// Files a branch changes since its base.
pub fn branch_files(repo: &Repo, m: &meta::BranchMeta, head: &str) -> Vec<String> {
    let Some(base) = crate::stack::diff_base(repo, m, head) else { return vec![] };
    repo.git
        .run(&["diff", "--name-only", "--no-renames", &base, head])
        .map(|s| s.lines().filter(|l| !l.is_empty()).map(String::from).collect())
        .unwrap_or_default()
}

/// Release a branch's locks (after it was merged or closed). Best effort.
pub fn release(repo: &Repo, branch: &str) {
    let _ = try_release(repo, branch);
}

/// [`release`]; safe mode refusing the table is an error.
pub(crate) fn try_release(repo: &Repo, branch: &str) -> Result<()> {
    let Ok((t, _)) = read(repo) else { return Ok(()) };
    if !t.locks.iter().any(|l| l.branch == branch) {
        return Ok(());
    }
    let released = mutate(repo, &releasing(branch), |t| {
        t.locks.retain(|l| l.branch != branch);
        Ok(())
    });
    crate::safe::only_refusal(released).map(|_| ())
}

/// Safe mode: the locks of `branches` may be released, one branch after the other, asked before they are landed or
/// closed. (Another task's lock in the table may be from before safe mode.)
pub(crate) fn check_release(repo: &Repo, branches: &[String]) -> Result<()> {
    let Some((mut t, _)) = repo.is_safe().then(|| read(repo).ok()).flatten() else { return Ok(()) };
    for b in branches {
        let held = t.locks.len();
        t.locks.retain(|l| l.branch != *b);
        if t.locks.len() != held {
            text_of(repo, &t, "release")?;
        }
    }
    Ok(())
}

/// Locks of open branches only (a lock of a merged or closed branch that was not released is stale).
pub fn held(repo: &Repo) -> Vec<Lock> {
    let Ok((t, _)) = read(repo) else { return vec![] };
    t.locks
        .into_iter()
        .filter(|l| meta::read(&repo.git, &l.branch).ok().flatten().is_none_or(|(m, _)| m.status == Status::Open))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("*.png", "logo.png") && glob("*.png", "assets/img/logo.png"));
        assert!(!glob("*.png", "logo.png.txt"));
        assert!(glob("assets/**", "assets/a/b.bin") && glob("assets", "assets/x"));
        assert!(glob("assets/*.bin", "assets/b.bin") && !glob("assets/*.bin", "assets/a/b.bin"));
        assert!(glob("**/*.psd", "a/b/c.psd") && glob("**/*.psd", "c.psd"));
        assert!(glob("?.txt", "a.txt") && !glob("?.txt", "ab.txt"));
    }

    #[test]
    fn covers() {
        let l = Lock {
            path: "assets".into(),
            branch: "b".into(),
            owner: "o".into(),
            time: String::new(),
            reason: String::new(),
        };
        assert!(l.covers("assets") && l.covers("assets/a.png") && !l.covers("assets2/a.png"));
    }
}

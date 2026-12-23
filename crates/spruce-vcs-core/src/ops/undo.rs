//! `spruce undo --step N[..M]`: reverse exactly what journal steps did, keeping everything after them.
//! Per file, a 3-way merge with the snapshot after the steps as the base, the snapshot before them as
//! "theirs" and the working tree as "ours" (what `git revert` does, but on journal snapshots).

use crate::error::{CONFLICT, Error, Result, USAGE};
use crate::git::Git;
use crate::journal::{self, Event, Rec, record};
use crate::journal_spool::{StepId, StepOutcome};
use crate::journal_store as store;
use crate::output::Out;
use crate::repo::Repo;
use crate::util::short;
use serde_json::{Value, json};
use std::path::Path;

const ZERO_MODE: &str = "000000";

/// `12` or `12..15` (inclusive).
pub fn parse_range(s: &str) -> Result<(u64, u64)> {
    let bad = || Error::new(USAGE, "bad_step", format!("'{s}' is not a step or a range like 12..15"));
    let (a, b) = match s.split_once("..") {
        Some((a, b)) => (a.trim(), b.trim().trim_start_matches('=')),
        None => (s.trim(), s.trim()),
    };
    let (a, b): (u64, u64) = (a.parse().map_err(|_| bad())?, b.parse().map_err(|_| bad())?);
    if a > b {
        return Err(bad());
    }
    Ok((a, b))
}

fn label(a: u64, b: u64) -> String {
    if a == b { format!("step {a}") } else { format!("steps {a}..{b}") }
}

fn arg(a: u64, b: u64) -> String {
    if a == b { a.to_string() } else { format!("{a}..{b}") }
}

/// One path the steps touched, from `git diff-tree --raw` between the snapshots before and after.
struct Entry {
    path: String,
    /// Before the steps (what undo wants back); `None` if absent.
    theirs: Option<(String, String)>,
    /// After the steps (the merge base); `None` if absent.
    base: Option<(String, String)>,
}

fn changed_paths(git: &Git, from: &str, to: &str) -> Result<Vec<Entry>> {
    let out = git.output(&["diff-tree", "-r", "-z", "--no-renames", from, to], None)?;
    if !out.status.success() {
        return Err(Error::new(USAGE, "git", String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let raw = String::from_utf8_lossy(&out.stdout).to_string();
    let mut parts = raw.split('\0').filter(|p| !p.is_empty());
    let mut res = vec![];
    while let (Some(head), Some(path)) = (parts.next(), parts.next()) {
        let f: Vec<&str> = head.trim_start_matches(':').split(' ').collect();
        if f.len() < 4 {
            continue;
        }
        let side = |mode: &str, sha: &str| (mode != ZERO_MODE).then(|| (mode.to_string(), sha.to_string()));
        res.push(Entry { path: path.to_string(), theirs: side(f[0], f[2]), base: side(f[1], f[3]) });
    }
    Ok(res)
}

enum Cur {
    Absent,
    Dir,
    File {
        oid: String,
        link: bool,
    },
    /// Outside a sparse worktree's cone: not on disk, the index has it (skip-worktree).
    Skipped {
        oid: String,
        link: bool,
    },
}

/// Blob ids of the working-tree versions (clean filters applied, as snapshots do).
fn current(repo: &Repo, paths: &[&str]) -> Result<Vec<Cur>> {
    let mut res: Vec<Cur> = vec![];
    let mut regular: Vec<(usize, &str)> = vec![];
    for (i, p) in paths.iter().enumerate() {
        let full = repo.root.join(p);
        match std::fs::symlink_metadata(&full) {
            Err(_) => res.push(Cur::Absent),
            Ok(m) if m.is_dir() => res.push(Cur::Dir),
            Ok(m) if m.file_type().is_symlink() => {
                let target = std::fs::read_link(&full)?;
                let oid = repo.git.run_input(&["hash-object", "--stdin"], Some(target.to_string_lossy().as_bytes()))?;
                res.push(Cur::File { oid, link: true });
            }
            Ok(_) => {
                regular.push((i, p));
                res.push(Cur::Absent);
            }
        }
    }
    if !regular.is_empty() {
        let input: String = regular.iter().map(|(_, p)| format!("{p}\n")).collect();
        let out = repo.git.run_input(&["hash-object", "--stdin-paths"], Some(input.as_bytes()))?;
        for ((i, _), oid) in regular.iter().zip(out.lines()) {
            res[*i] = Cur::File { oid: oid.to_string(), link: false };
        }
    }
    // a sparse worktree: a file outside the cone is absent on disk but unchanged in the index
    let absent: Vec<usize> = (0..paths.len()).filter(|i| matches!(res[*i], Cur::Absent)).collect();
    if !absent.is_empty() && crate::sparse::current(repo).is_some() {
        let mut args: Vec<String> = ["ls-files", "-s", "-t", "-z", "--"].map(String::from).to_vec();
        args.extend(absent.iter().map(|i| format!(":(top,literal){}", paths[*i])));
        let out = repo.git.run_owned(&args)?;
        for entry in out.split('\0').filter(|e| !e.is_empty()) {
            // `S <mode> <oid> <stage>\t<path>`
            let Some((info, path)) = entry.split_once('\t') else { continue };
            let f: Vec<&str> = info.split_whitespace().collect();
            if f.len() < 4 || f[0] != "S" || f[3] != "0" {
                continue;
            }
            if let Some(i) = absent.iter().copied().find(|i| paths[*i] == path) {
                res[i] = Cur::Skipped { oid: f[2].to_string(), link: f[1] == "120000" };
            }
        }
    }
    Ok(res)
}

/// What happens to one path.
enum Plan {
    /// Write this content (and mode) — or delete the file when `None`.
    Set(Option<(String, Vec<u8>)>),
    /// Merged content with or without conflict markers.
    Merged { bytes: Vec<u8>, conflicts: bool },
    /// Leave as is: a conflict that markers cannot express.
    Leave(&'static str),
}

fn blob(git: &Git, sha: &str) -> Result<Vec<u8>> {
    let out = git.output(&["cat-file", "blob", sha], None)?;
    if !out.status.success() {
        return Err(Error::new(USAGE, "git", format!("missing object {sha}")));
    }
    Ok(out.stdout)
}

fn merge_file(
    repo: &Repo,
    path: &str,
    cur: &Cur,
    base: &[u8],
    theirs: &[u8],
    what: &str,
) -> Result<Option<(Vec<u8>, bool)>> {
    let tmp = repo.spruce_dir()?.join("undo-tmp");
    std::fs::create_dir_all(&tmp)?;
    let (bp, tp) = (tmp.join("base"), tmp.join("theirs"));
    std::fs::write(&bp, base)?;
    std::fs::write(&tp, theirs)?;
    let ours = match cur {
        // outside the cone: the index's version stands for the file
        Cur::Skipped { oid, .. } => {
            let p = tmp.join("ours");
            std::fs::write(&p, blob(&repo.git, oid)?)?;
            p
        }
        _ => repo.root.join(path),
    };
    let (after, before) = (format!("after {what}"), format!("before {what}"));
    let args = [
        "merge-file",
        "-p",
        "-L",
        "current",
        "-L",
        &after,
        "-L",
        &before,
        &ours.to_string_lossy(),
        &bp.to_string_lossy(),
        &tp.to_string_lossy(),
    ]
    .map(|s| s.to_string());
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = repo.git.output(&a, None)?;
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(match out.status.code() {
        Some(0) => Some((out.stdout, false)),
        Some(n) if (1..128).contains(&n) => Some((out.stdout, true)),
        _ => None, // binary or unmergeable
    })
}

/// `git` reads the snapshots the steps left.
fn plan(repo: &Repo, git: &Git, e: &Entry, cur: &Cur, what: &str) -> Result<Option<Plan>> {
    let cur_oid = match cur {
        Cur::Dir => return Ok(Some(Plan::Leave("now a directory"))),
        Cur::Absent => None,
        Cur::File { oid, .. } | Cur::Skipped { oid, .. } => Some(oid.as_str()),
    };
    let base_oid = e.base.as_ref().map(|(_, s)| s.as_str());
    let theirs_oid = e.theirs.as_ref().map(|(_, s)| s.as_str());
    // untouched since the steps: take the version from before them
    if cur_oid == base_oid {
        return Ok(Some(Plan::Set(match &e.theirs {
            Some((mode, sha)) => Some((mode.clone(), blob(git, sha)?)),
            None => None,
        })));
    }
    // already as it was before the steps
    if cur_oid == theirs_oid {
        return Ok(None);
    }
    let link = matches!(cur, Cur::File { link: true, .. } | Cur::Skipped { link: true, .. })
        || [&e.base, &e.theirs].iter().any(|s| s.as_ref().is_some_and(|(m, _)| m == "120000"));
    match (cur_oid, &e.theirs) {
        (None, _) => Ok(Some(Plan::Leave("deleted after the step"))),
        (Some(_), None) => Ok(Some(Plan::Leave("created by the step and changed since"))),
        _ if link => Ok(Some(Plan::Leave("symlink changed since"))),
        (Some(_), Some((_, t))) => {
            let base = match base_oid {
                Some(b) => blob(git, b)?,
                None => vec![],
            };
            let theirs = blob(git, t)?;
            Ok(match merge_file(repo, &e.path, cur, &base, &theirs, what)? {
                // the step's change is already gone from this file
                Some((bytes, false)) if std::fs::read(repo.root.join(&e.path)).ok().as_ref() == Some(&bytes) => None,
                Some((bytes, conflicts)) => Some(Plan::Merged { bytes, conflicts }),
                None => Some(Plan::Leave("binary file changed since")),
            })
        }
    }
}

pub(crate) fn write_file(path: &Path, bytes: &[u8], mode: Option<&str>) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        std::fs::remove_file(path)?;
    }
    #[cfg(unix)]
    if mode == Some("120000") {
        let target = String::from_utf8_lossy(bytes).to_string();
        let _ = std::fs::remove_file(path);
        std::os::unix::fs::symlink(target, path)?;
        return Ok(());
    }
    std::fs::write(path, bytes)?;
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        let mut p = std::fs::metadata(path)?.permissions();
        let exec = m == "100755";
        let bits = if exec { p.mode() | 0o111 } else { p.mode() & !0o111 };
        p.set_mode(bits);
        std::fs::set_permissions(path, p)?;
    }
    Ok(())
}

fn remove_file(root: &Path, path: &str) -> Result<()> {
    let full = root.join(path);
    std::fs::remove_file(&full)?;
    // drop directories the file leaves empty
    let mut dir = full.parent();
    while let Some(d) = dir {
        if d == root || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(())
}

fn agent_name(repo: &Repo) -> &str {
    repo.opts.agent.as_deref().unwrap_or("user")
}

/// Make sure the journal session `into` holds a snapshot of the working tree as it is now; returns its step. `evs`:
/// its steps so far.
fn snapshot_before(repo: &Repo, git: &Git, into: &str, evs: &[(String, Event)], what: &str) -> Result<u64> {
    if let Some(e) = evs.iter().rev().map(|(_, e)| e).find(|e| e.snapshot.is_some()) {
        let tree = journal::working_tree(repo, into)?;
        let snap = e.snapshot.as_deref().unwrap_or_default();
        let has = || git.run(&["rev-parse", &format!("{snap}^{{tree}}")]).ok();
        if e.tree.clone().or_else(has).as_deref() == Some(tree.as_str()) {
            return Ok(e.seq);
        }
    }
    let r = Rec::new("snapshot", &format!("before undo of {what}"), json!({})).snap();
    Ok(record(repo, into, agent_name(repo), r)?.seq)
}

pub fn undo(repo: &Repo, step: String, session: Option<String>, dry_run: bool) -> Result<Out> {
    if repo.merge_in_progress() {
        return Err(Error::new(USAGE, "merge_in_progress", "finish or abort the pull first"));
    }
    let (a, b) = parse_range(&step)?;
    let what = label(a, b);
    let s = journal::resolve_session(repo, session)?;
    let (source, bare) = store::locate(repo, &s)?;
    let evs = source.events(repo, &bare)?;
    let find = |n: u64| {
        evs.iter()
            .position(|(_, e)| e.seq == n)
            .ok_or_else(|| Error::new(USAGE, "unknown_step", format!("no step {n} in {s}")).next("spruce journal"))
    };
    let (ia, ib) = (find(a)?, find(b)?);
    let snaps: Vec<&str> = evs[ia..=ib].iter().filter_map(|(_, e)| e.snapshot.as_deref()).collect();
    let nothing = |why: &str| {
        Out::new(
            format!("{why}; nothing to undo"),
            json!({ "session": s, "source": source.id(), "steps": [a, b], "files": [], "conflicts": [] }),
        )
        .next("spruce journal")
    };
    let (Some(first), Some(to)) = (snaps.first(), snaps.last()) else {
        if evs.iter().all(|(_, e)| e.snapshot.is_none()) {
            return Err(journal::no_snapshots(&bare));
        }
        return Ok(nothing(&format!("{what} recorded no file changes")));
    };
    let to = to.to_string();
    let before = evs[..ia].iter().rev().find_map(|(_, e)| e.snapshot.clone());
    let needed: Vec<&str> = before.iter().map(String::as_str).chain([to.as_str()]).collect();
    let view = source.view(repo, &needed)?;
    let git = crate::journal_private::read_with(repo, &view);
    let from = before
        .clone()
        .or_else(|| source.base_commit(repo, first))
        .ok_or_else(|| Error::new(USAGE, "no_base", format!("nothing before {what} to compare with")))?;
    let entries = changed_paths(&git, &from, &to)?;
    if entries.is_empty() {
        return Ok(nothing(&format!("{what} changed no files")));
    }

    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    let curs = current(repo, &paths)?;
    let mut plans = vec![];
    for (e, c) in entries.iter().zip(&curs) {
        if let Some(p) = plan(repo, &git, e, c, &what)? {
            plans.push((e, c, p));
        }
    }
    if plans.is_empty() {
        return Ok(nothing(&format!("the working tree is already as before {what}")));
    }

    let mut files = vec![];
    let mut conflicts = vec![];
    for (e, c, p) in &plans {
        let action = match p {
            Plan::Set(None) => "deleted",
            Plan::Set(Some(_)) if matches!(c, Cur::Absent) => "created",
            Plan::Set(Some(_)) => "reverted",
            Plan::Merged { conflicts: false, .. } => "merged",
            Plan::Merged { conflicts: true, .. } => {
                conflicts.push(json!({ "path": e.path, "reason": "conflict markers" }));
                "conflict"
            }
            Plan::Leave(why) => {
                conflicts.push(json!({ "path": e.path, "reason": why }));
                "conflict"
            }
        };
        files.push(json!({ "path": e.path, "action": action }));
    }
    let conflict_paths: Vec<&str> = conflicts.iter().filter_map(|c| c["path"].as_str()).collect();
    let human_files = |files: &[Value]| -> String {
        files
            .iter()
            .map(|f| format!("  {:<9} {}", f["action"].as_str().unwrap_or(""), f["path"].as_str().unwrap_or("")))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let base = json!({ "session": s, "source": source.id(), "steps": [a, b], "from": from, "to": to, "files": files,
                       "conflicts": conflicts, "conflict_paths": conflict_paths, "dry_run": dry_run });

    if dry_run {
        if !conflicts.is_empty() {
            return Err(Error::new(
                CONFLICT,
                "conflict",
                format!("undoing {what} would conflict with later changes in {} file(s)", conflicts.len()),
            )
            .data(base)
            .next(format!("spruce journal diff {b}")));
        }
        return Ok(Out::new(format!("undo of {what} would apply cleanly:\n{}", human_files(&files)), base)
            .next(format!("spruce undo --step {} --session {s}", arg(a, b))));
    }

    // the current working tree goes into the journal first, so the undo itself can be undone
    // (in a new session when this one belongs to a journal source nothing is recorded in now)
    let into = journal::continuation(repo, &source, &bare)?;
    let own = store::split(&into).1 == bare;
    let before = snapshot_before(repo, &git, &into, if own { &evs } else { &[] }, &what)?;
    for (e, c, p) in &plans {
        let full = repo.root.join(&e.path);
        match p {
            // outside the cone, only the index has it (written files come back into the worktree, and git takes
            // them as changed)
            Plan::Set(None) if matches!(c, Cur::Skipped { .. }) => {
                repo.git.run(&["rm", "-q", "--cached", "--sparse", "--", &format!(":(top,literal){}", e.path)])?;
            }
            Plan::Set(None) => remove_file(&repo.root, &e.path)?,
            Plan::Set(Some((mode, bytes))) => write_file(&full, bytes, Some(mode))?,
            Plan::Merged { bytes, .. } => write_file(&full, bytes, None)?,
            Plan::Leave(_) => {}
        }
    }
    let mut data = base.clone();
    data["before_step"] = json!(before);
    let into_name = if own { s.clone() } else { into.clone() };
    data["undo_session"] = json!(into_name);
    let r = Rec::new("undo", &format!("undo {what}"), data.clone()).snap();
    // the files are undone already: a step that waits, or was lost, has no number, and is no failure of the undo
    data["undo_step"] = match journal::record_step(repo, StepId::New, &into, agent_name(repo), r)? {
        StepOutcome::Recorded(ev) => json!(ev.seq),
        _ => json!(null),
    };
    let back = format!("spruce restore --step {before} --session {into_name}   # back to before the undo");
    if !conflicts.is_empty() {
        let leave: Vec<String> = conflicts
            .iter()
            .map(|c| format!("{} ({})", c["path"].as_str().unwrap_or(""), c["reason"].as_str().unwrap_or("")))
            .collect();
        return Err(Error::new(
            CONFLICT,
            "conflict",
            format!(
                "undo of {what} conflicts with later changes in {} file(s): {}. Edit them (resolve the <<<<<<< \
                 markers, keep or delete files as intended), then checkpoint",
                conflicts.len(),
                leave.join(", ")
            ),
        )
        .data(data)
        .next("spruce diff")
        .next("spruce commit")
        .next(back));
    }
    let redo = data["undo_step"].as_u64().map(|n| format!("spruce undo --step {n} --session {into_name}   # redo"));
    let human = format!("undid {what} of {} ({} → {}):\n{}", s, short(&to), short(&from), human_files(&files));
    let mut out = Out::new(human, data).next("spruce diff").next("spruce commit");
    if let Some(redo) = redo {
        out = out.next(redo);
    }
    Ok(out.next(back))
}

#[cfg(test)]
mod tests {
    use super::parse_range;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("7").unwrap(), (7, 7));
        assert_eq!(parse_range("12..15").unwrap(), (12, 15));
        assert_eq!(parse_range("12..=15").unwrap(), (12, 15));
        assert!(parse_range("15..12").is_err());
        assert!(parse_range("x").is_err());
    }
}

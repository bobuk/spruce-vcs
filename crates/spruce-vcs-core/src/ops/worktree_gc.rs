//! Worktrees of finished tasks go away by themselves (decision d-0017).
//!
//! A worktree spruce made is removed when its task was merged or closed at least `worktree.prune_after` ago (24h;
//! `"0"` turns it off), `git status` in it is clean, its HEAD holds no commit that is neither on a remote nor in
//! the task's record, and no file in it outside the cache paths changed after the task ended. `spruce status`,
//! `start`, `commit` and `serve` look at most once an hour ([`due`], a time stamp in the common git dir) and hand
//! the work to a detached `spruce worktree prune --auto`; the same rules answer `spruce worktree prune
//! [--dry-run]`, which removes at once (no age) and says why each other worktree stays. The task's branch record
//! and journal stay. Worktrees spruce did not make (another program's, CM's) and the main worktree are never
//! touched.

use super::worktree::{self, Wt};
use crate::error::{DIRTY, Error, Result, USAGE};
use crate::meta::{self, Status};
use crate::output::Out;
use crate::paths::{Class, PathRules};
use crate::repo::{RefUpdate, Repo};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// `worktree.prune_after` when it is not set.
pub const DEFAULT_AFTER: &str = "24h";
/// How often (seconds) the commands look for worktrees to remove.
pub const LOOK_EVERY: i64 = 3600;
/// In `<common git dir>/spruce/`: when the commands last looked (unix seconds).
const STAMP: &str = "worktree-prune";
/// In `<common git dir>/spruce/`: held by the running background prune.
const LOCK: &str = "worktree-prune.lock";
/// In `<common git dir>/spruce/`: one line per worktree the background prune removed.
const LOG: &str = "worktree-prune.log";
/// In a worktree's own git dir: spruce made this worktree; the file holds the task's name.
const MADE: &str = "spruce/made-for";

/// `[worktree] prune_after`, read on its own so `config::Worktree` keeps its fields.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Section {
    prune_after: Option<String>,
}

/// `worktree.prune_after` in seconds; `None`: off (`"0"`, or a value that does not parse).
pub fn prune_after(repo: &Repo) -> Option<i64> {
    let s: Section = repo.config.section("worktree").unwrap_or_default();
    let v = s.prune_after.unwrap_or_else(|| DEFAULT_AFTER.into());
    crate::journal_prune::parse_age(&v).ok().map(|ms| ms / 1000).filter(|s| *s > 0)
}

/// What says which paths are rebuildable caches, whose changes do not count and that are not walked: the path
/// classes of d-0015 (`[paths] rules`, `worktree.copy`, the built-in rules), class `cache`.
pub fn cache_rules(repo: &Repo) -> PathRules {
    PathRules::lenient(&repo.config)
}

/// `rel` (from the root) is of class `cache` or `hidden` by its own first matching rule: rebuildable or noise
/// (`target/`, `.DS_Store` that Finder writes, `__pycache__/`). Such a folder is not walked, so its files are never
/// asked about.
fn is_cache(rules: &PathRules, rel: &str, is_dir: bool) -> bool {
    rules.first(rel.as_bytes(), is_dir).is_some_and(|i| matches!(rules.rules[i].class, Class::Cache | Class::Hidden))
}

/// The first file under `dir` (not `.git`, not of class `cache` or `hidden`) changed after `since_ns` (ns since the
/// epoch).
/// Folders count by the files in them, not by their own times.
pub fn touched_after(dir: &Path, since_ns: i128, caches: &PathRules) -> Option<PathBuf> {
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                continue;
            }
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if is_cache(caches, &r, m.is_dir()) {
                continue;
            }
            if m.is_dir() {
                stack.push((e.path(), r));
            } else if mtime_ns(&m).is_some_and(|t| t > since_ns) {
                return Some(PathBuf::from(r));
            }
        }
    }
    None
}

fn mtime_ns(m: &std::fs::Metadata) -> Option<i128> {
    let t = m.modified().ok()?;
    Some(match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    })
}

/// A time as ns since the epoch: RFC 3339 or unix seconds.
pub fn parse_time(s: &str) -> Result<i128> {
    let t = s.trim();
    if let Ok(secs) = t.parse::<i64>() {
        return Ok(secs as i128 * 1_000_000_000);
    }
    chrono::DateTime::parse_from_rfc3339(t)
        .map(|d| d.timestamp() as i128 * 1_000_000_000 + d.timestamp_subsec_nanos() as i128)
        .map_err(|_| {
            Error::new(
                USAGE,
                "bad_time",
                format!("bad time '{s}' (RFC 3339 like 2026-12-20T10:00:00Z, or unix seconds)"),
            )
        })
}

/// A linked worktree's own git dir, from its `.git` file (no git process).
fn git_dir_of(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path.join(".git")).ok()?;
    let p = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    Some(if p.is_absolute() { p } else { path.join(p) })
}

/// Note in a new worktree's git dir that spruce made it, for `task` (`spruce start --worktree`, `agent run`).
pub fn mark_made(dir: &Path, task: &str) {
    if let Some(gd) = git_dir_of(dir) {
        let f = gd.join(MADE);
        if let Some(p) = f.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let _ = std::fs::write(f, format!("{task}\n"));
    }
}

/// When HEAD of the worktree last moved (its reflog), unix seconds.
fn head_moved_at(gd: &Path) -> Option<i64> {
    let log = std::fs::read_to_string(gd.join("logs/HEAD")).ok()?;
    let line = log.lines().rev().find(|l| !l.is_empty())?;
    let who = line.split('\t').next()?;
    let mut f = who.rsplitn(3, ' ');
    let _tz = f.next()?;
    f.next()?.parse().ok()
}

fn iso(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// What prune thinks of one worktree.
struct Verdict {
    path: PathBuf,
    head: String,
    branch: Option<String>,
    task: Option<String>,
    status: Option<Status>,
    /// When the task ended (or HEAD last moved after it), unix seconds.
    ended: Option<i64>,
    /// Why it stays: (kind, text); `None`: it goes.
    keep: Option<(&'static str, String)>,
    /// The local branch to delete with it (at or behind the task's last head).
    drop_branch: Option<(String, String)>,
}

impl Verdict {
    fn json(&self, after: Option<i64>) -> Value {
        let mut v = json!({ "path": self.path, "branch": self.branch, "task": self.task,
                            "status": self.status.map(|s| s.as_str()).unwrap_or(if self.branch.is_none() { "on main" } else { "-" }),
                            "ended": self.ended.map(iso) });
        if let Some((kind, why)) = &self.keep {
            v["reason"] = json!(why);
            v["kind"] = json!(kind);
        }
        if let (Some(e), Some(a)) = (self.ended, after) {
            v["auto_after"] = json!(iso(e + a));
        }
        v
    }
}

/// Look at every worktree but the main one. `age`: only tasks that ended at least that long before `now` go.
fn plan(repo: &Repo, now: i64, age: Option<i64>) -> Vec<Verdict> {
    let here = repo.root.canonicalize().unwrap_or_else(|_| repo.root.clone());
    let caches = cache_rules(repo);
    worktree::all(repo).into_iter().filter(|w| !w.main).map(|w| judge(repo, &w, &here, &caches, now, age)).collect()
}

fn judge(repo: &Repo, w: &Wt, here: &Path, caches: &PathRules, now: i64, age: Option<i64>) -> Verdict {
    let mut v = Verdict {
        path: w.path.clone(),
        head: w.head.clone(),
        branch: w.branch.clone(),
        task: None,
        status: None,
        ended: None,
        keep: None,
        drop_branch: None,
    };
    let keep = |v: &mut Verdict, kind: &'static str, why: String| {
        v.keep = Some((kind, why));
    };
    let Some(gd) = git_dir_of(&w.path) else {
        keep(&mut v, "missing", "its folder is gone (git worktree prune clears it)".into());
        return v;
    };
    let made_for = std::fs::read_to_string(gd.join(MADE)).ok().map(|s| s.trim().to_string());
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let path = canon(&w.path);
    let at_default = |b: &str| canon(&worktree::default_dir(repo, b)) == path;
    // the task: the branch checked out, else the one spruce made it for (`spruce merge` leaves it detached)
    let task = w.branch.clone().or(made_for.clone());
    let ours = made_for.is_some() || task.as_deref().is_some_and(at_default);
    if !ours {
        keep(&mut v, "not_spruce", "not made by spruce".into());
        return v;
    }
    if path == here {
        keep(&mut v, "current", "it is the current directory".into());
        return v;
    }
    if gd.join("locked").exists() {
        keep(&mut v, "locked", "locked (git worktree unlock)".into());
        return v;
    }
    let record = task.as_deref().and_then(|t| meta::read(&repo.git, t).ok().flatten());
    v.task = task.clone();
    let landed = match &record {
        Some((m, commit)) => {
            v.status = Some(m.status);
            if m.status == Status::Open {
                keep(&mut v, "open", "the task is open".into());
                return v;
            }
            v.ended = repo.git.run(&["log", "-1", "--format=%ct", commit]).ok().and_then(|s| s.trim().parse().ok());
            Some(m.head.clone())
        }
        // detached on main with no task record (what an older `spruce merge` left): nothing main lacks
        None if w.branch.is_none()
            && repo.main_head().is_some_and(|mh| w.head == mh || repo.git.is_ancestor(&w.head, &mh)) =>
        {
            None
        }
        None => {
            keep(&mut v, "no_task", "no finished task for it".into());
            return v;
        }
    };
    // a HEAD that moved after the task ended (the detach of `spruce merge`) counts as its end
    let last = v.ended.into_iter().chain(head_moved_at(&gd)).max();
    v.ended = last;
    if let (Some(a), Some(l)) = (age, last)
        && l + a > now
    {
        keep(&mut v, "fresh", format!("ended {}; goes after {}", iso(l), iso(l + a)));
        return v;
    }
    if age.is_some() && last.is_none() {
        keep(&mut v, "fresh", "no time the task ended".into());
        return v;
    }
    // no optional locks: an agent's git in that worktree does not meet our index.lock
    let wt = repo.git.at(&w.path).with_env("GIT_OPTIONAL_LOCKS", "0");
    let n = wt.run(&["status", "--porcelain"]).map(|s| s.lines().filter(|l| !l.is_empty()).count()).unwrap_or(1);
    if n > 0 {
        keep(&mut v, "dirty", format!("{n} uncommitted change(s)"));
        return v;
    }
    if unsaved(repo, &w.head, landed.as_deref()) {
        keep(&mut v, "unsaved", "commits that are neither on a remote nor in the task".into());
        return v;
    }
    // files a checkout wrote carry times up to a second past the reflog's whole second
    let since = last.map(|l| (l as i128 + 1) * 1_000_000_000).unwrap_or(i128::MAX);
    if let Some(f) = touched_after(&w.path, since, caches) {
        keep(&mut v, "touched", format!("{} changed after the task ended", f.display()));
        return v;
    }
    if let (Some(b), Some(l)) = (&w.branch, &landed)
        && (w.head == *l || repo.git.is_ancestor(&w.head, l))
    {
        v.drop_branch = Some((b.clone(), w.head.clone()));
    }
    v
}

/// HEAD holds a commit that no remote ref, main or the task's record (its last head) has.
fn unsaved(repo: &Repo, head: &str, landed: Option<&str>) -> bool {
    if head.is_empty() || landed.is_some_and(|l| l == head || repo.git.is_ancestor(head, l)) {
        return false;
    }
    let main = repo.main_ref();
    let args = ["rev-list", "-n", "1", head, "--not", "--remotes", main.as_str(), "--glob=refs/spruce/branches"];
    repo.git.run(&args).map(|s| !s.trim().is_empty()).unwrap_or(true)
}

/// How `spruce worktree prune` runs.
#[derive(Clone, Copy, Debug, Default)]
pub struct PruneOpts {
    pub dry_run: bool,
    /// The background prune: only tasks that ended `worktree.prune_after` ago, no fetch, a log line per removal.
    pub auto: bool,
    /// Unix seconds; default: the clock.
    pub now: Option<i64>,
}

/// `spruce worktree prune [--dry-run]`.
pub fn prune(repo: &Repo, o: PruneOpts) -> Result<Out> {
    let now = o.now.unwrap_or_else(|| chrono::Utc::now().timestamp());
    let after = prune_after(repo);
    if o.auto && after.is_none() {
        return Ok(Out::new("worktree.prune_after is off", json!({ "removed": [], "kept": [], "dry_run": o.dry_run })));
    }
    let _lock = match o.auto && !o.dry_run {
        true => match Lock::take(repo, now) {
            Some(l) => Some(l),
            None => {
                return Ok(Out::new("another prune is running", json!({ "removed": [], "kept": [], "busy": true })));
            }
        },
        false => None,
    };
    if !o.auto {
        let _ = repo.fetch_soft();
    }
    let verdicts = plan(repo, now, if o.auto { after } else { None });
    let (mut removed, mut kept) = (vec![], vec![]);
    // worktrees of `spruce run` (locked): kept while their process lives, removed once it is gone, at any age
    let runs = super::throwaway::prune(repo, o.dry_run, &mut removed, &mut kept);
    if o.auto && !o.dry_run {
        for r in &removed {
            log_line(
                repo,
                &format!("{} removed {} (left by spruce run)\n", iso(now), r["path"].as_str().unwrap_or("")),
            );
        }
    }
    let mut gone = vec![];
    for v in verdicts.into_iter().filter(|v| !runs.contains(&v.path)) {
        if v.keep.is_some() {
            kept.push(v.json(after));
            continue;
        }
        if !o.dry_run {
            let w = Wt { path: v.path.clone(), head: v.head.clone(), branch: v.branch.clone(), main: false };
            if let Err(e) = worktree::remove_one(repo, &w, false) {
                let mut j = v.json(after);
                j["reason"] = json!(e.message);
                j["kind"] = json!("failed");
                kept.push(j);
                continue;
            }
            if let Some((b, head)) = &v.drop_branch {
                gone.push(RefUpdate { src: None, dst: format!("refs/heads/{b}"), expect: Some(head.clone()) });
            }
            if o.auto {
                log(repo, now, &v);
            }
        }
        removed.push(v.json(after));
    }
    if !o.dry_run {
        let _ = repo.git.run(&["worktree", "prune"]);
        // one by one: a branch someone moved meanwhile stays. The background prune records only these in the
        // operation log (a scan of every branch would take in what the command beside it did)
        let drop = || {
            for u in &gone {
                let _ = repo.update_local(std::slice::from_ref(u));
            }
            Ok(())
        };
        let _ = match o.auto && !gone.is_empty() {
            true => repo.op_noted("worktree prune", &["worktree".into(), "prune".into(), "--auto".into()], drop),
            false => drop(),
        };
    }
    Ok(report(removed, kept, o, after))
}

fn report(removed: Vec<Value>, kept: Vec<Value>, o: PruneOpts, after: Option<i64>) -> Out {
    let verb = if o.dry_run { "would remove" } else { "removed" };
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let mut human: Vec<String> = removed
        .iter()
        .map(|r| {
            let b = r["task"].as_str().map(|b| format!("{b} ")).unwrap_or_default();
            let auto = match (o.auto, r["auto_after"].as_str()) {
                (false, Some(a)) => format!("; by itself after {a}"),
                _ => String::new(),
            };
            format!("{verb} {} ({b}{}{auto})", s(r, "path"), s(r, "status"))
        })
        .collect();
    human.extend(kept.iter().map(|k| format!("kept {} ({})", s(k, "path"), s(k, "reason"))));
    if human.is_empty() {
        human.push("nothing to prune".into());
    }
    if after.is_none() {
        human.push("worktree.prune_after is off: finished worktrees stay until pruned".into());
    }
    Out::new(
        human.join("\n"),
        json!({ "removed": removed, "kept": kept, "dry_run": o.dry_run, "auto": o.auto,
                "prune_after_secs": after }),
    )
}

fn spruce_common(repo: &Repo) -> PathBuf {
    repo.common_dir.join("spruce")
}

fn log(repo: &Repo, now: i64, v: &Verdict) {
    let line = format!(
        "{} removed {} (task {}, {}, ended {})\n",
        iso(now),
        v.path.display(),
        v.task.as_deref().unwrap_or("-"),
        v.status.map(|s| s.as_str()).unwrap_or("on main"),
        v.ended.map(iso).unwrap_or_default()
    );
    log_line(repo, &line);
}

fn log_line(repo: &Repo, line: &str) {
    use std::io::Write;
    let f = std::fs::OpenOptions::new().create(true).append(true).open(spruce_common(repo).join(LOG));
    if let Ok(mut f) = f {
        let _ = f.write_all(line.as_bytes());
    }
}

/// The background prune's lock file: one at a time; a lock older than [`LOOK_EVERY`] is taken for left over.
struct Lock(PathBuf);

impl Lock {
    fn take(repo: &Repo, now: i64) -> Option<Lock> {
        let d = spruce_common(repo);
        std::fs::create_dir_all(&d).ok()?;
        let p = d.join(LOCK);
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(_) => {
                    let _ = std::fs::write(&p, format!("{now} {}\n", std::process::id()));
                    return Some(Lock(p));
                }
                Err(_) => {
                    let since: Option<i64> = std::fs::read_to_string(&p)
                        .ok()
                        .and_then(|s| s.split_whitespace().next().and_then(|t| t.parse().ok()));
                    if since.is_some_and(|t| t <= now && now - t < LOOK_EVERY) {
                        return None;
                    }
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        None
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Time to look again: the stamp is missing, unreadable, from the future or `LOOK_EVERY` old.
pub fn due_at(stamp: Option<i64>, now: i64) -> bool {
    stamp.is_none_or(|t| t > now || now - t >= LOOK_EVERY)
}

/// Should a command hand a prune to the background now? Cheap: the config, one directory listing (are there
/// linked worktrees at all) and one small file; no git process.
pub fn due(repo: &Repo, now: i64) -> bool {
    if prune_after(repo).is_none() {
        return false;
    }
    let linked = std::fs::read_dir(repo.common_dir.join("worktrees")).is_ok_and(|mut d| d.next().is_some());
    if !linked {
        return false;
    }
    let stamp = std::fs::read_to_string(spruce_common(repo).join(STAMP)).ok().and_then(|s| s.trim().parse().ok());
    due_at(stamp, now)
}

/// Write the stamp: the next hour's commands do not look again.
pub fn claim(repo: &Repo, now: i64) {
    let d = spruce_common(repo);
    if std::fs::create_dir_all(&d).is_ok() {
        let tmp = d.join(format!("{STAMP}.{}", std::process::id()));
        if std::fs::write(&tmp, format!("{now}\n")).is_ok() {
            let _ = std::fs::rename(&tmp, d.join(STAMP));
        }
    }
}

/// Conditions of `spruce worktree remove`: tools that looked at a worktree before do not race a live agent.
#[derive(Clone, Debug, Default)]
pub struct RemoveIf {
    /// Refuse when a file (outside the cache paths) changed after this time (RFC 3339 or unix seconds).
    pub touched: Option<String>,
    /// Refuse when the worktree's HEAD is not this commit.
    pub head: Option<String>,
}

/// `spruce worktree remove [TARGET] [--force] [--if-touched TIME] [--if-head SHA]`: the conditions hold even with
/// `--force`.
pub fn remove(repo: &Repo, target: Option<String>, force: bool, cond: RemoveIf) -> Result<Out> {
    if cond.touched.is_some() || cond.head.is_some() {
        let w = worktree::find(repo, target.as_deref())?;
        if let Some(h) = &cond.head {
            let want = repo
                .git
                .run(&["rev-parse", "--verify", "--quiet", &format!("{h}^{{commit}}")])
                .map(|s| s.trim().to_string())
                .map_err(|_| Error::new(USAGE, "bad_head", format!("'{h}' is not a commit")))?;
            if w.head != want {
                return Err(Error::new(
                    DIRTY,
                    "head_moved",
                    format!(
                        "HEAD of {} is {}, not {}",
                        w.path.display(),
                        crate::util::short(&w.head),
                        crate::util::short(&want)
                    ),
                )
                .data(json!({ "head": w.head, "expected": want })));
            }
        }
        if let Some(t) = &cond.touched {
            let since = parse_time(t)?;
            if let Some(f) = touched_after(&w.path, since, &cache_rules(repo)) {
                return Err(Error::new(
                    DIRTY,
                    "touched",
                    format!("{} changed in {} after {t}", f.display(), w.path.display()),
                )
                .data(json!({ "file": f, "path": w.path })));
            }
        }
    }
    worktree::remove(repo, target, force)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_once_an_hour() {
        assert!(due_at(None, 1000));
        assert!(!due_at(Some(1000), 1000));
        assert!(!due_at(Some(1000), 1000 + LOOK_EVERY - 1));
        assert!(due_at(Some(1000), 1000 + LOOK_EVERY));
        // a stamp from the future (a clock set back) does not stop it for good
        assert!(due_at(Some(5000), 1000));
    }

    #[test]
    fn times_parse() {
        assert_eq!(parse_time("1700000000").unwrap(), 1_700_000_000_000_000_000);
        assert_eq!(parse_time("2023-11-14T22:13:20Z").unwrap(), 1_700_000_000_000_000_000);
        assert_eq!(parse_time("2023-11-14T22:13:20.5+00:00").unwrap(), 1_700_000_000_500_000_000);
        assert!(parse_time("yesterday").is_err());
    }

    #[test]
    fn walk_skips_caches_and_git() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        for f in ["src/a.rs", "target/debug/x", "web/node_modules/m/i.js", "cache/c", ".git"] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
        }
        let mut caches = PathRules::built_in();
        caches.rules.insert(0, crate::paths::PathRule::parse("cache cache/", crate::paths::Origin::BuiltIn).unwrap());
        assert_eq!(touched_after(d, 0, &caches), Some(PathBuf::from("src/a.rs")));
        std::fs::remove_file(d.join("src/a.rs")).unwrap();
        assert_eq!(touched_after(d, 0, &caches), None);
        // a later time than every file: nothing
        std::fs::write(d.join("b.txt"), "x").unwrap();
        let future = (chrono::Utc::now().timestamp() as i128 + 100) * 1_000_000_000;
        assert_eq!(touched_after(d, future, &caches), None);
        assert_eq!(touched_after(d, 0, &caches), Some(PathBuf::from("b.txt")));
    }

    #[test]
    fn cache_class_from_the_config() {
        let text = "[paths]\nrules = [\"cache build/\", \"source target/\"]\n[worktree]\ncopy = [\"out\"]\n";
        let t: toml::Table = toml::from_str(text).unwrap();
        let mut c: crate::config::Config = toml::Value::Table(t.clone()).try_into().unwrap();
        c.raw = t;
        let rules = PathRules::lenient(&c);
        let d = tempfile::tempdir().unwrap();
        for f in ["build/x.o", "out/y", "web/node_modules/m.js", ".DS_Store", "src/__pycache__/a.pyc", ".env"] {
            let p = d.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
        }
        // `[paths]` cache, `worktree.copy`, the built-in node_modules and the hidden .DS_Store and __pycache__ do
        // not count; `.env` (local) does
        assert_eq!(touched_after(d.path(), 0, &rules), Some(PathBuf::from(".env")));
        std::fs::remove_file(d.path().join(".env")).unwrap();
        assert_eq!(touched_after(d.path(), 0, &rules), None);
        // the project's own rule comes first: `target/` is source here, so a change in it counts
        std::fs::create_dir_all(d.path().join("target")).unwrap();
        std::fs::write(d.path().join("target/z"), "x").unwrap();
        assert_eq!(touched_after(d.path(), 0, &rules), Some(PathBuf::from("target/z")));
    }

    #[test]
    fn reflog_time() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("logs")).unwrap();
        let z = "0".repeat(40);
        std::fs::write(
            t.path().join("logs/HEAD"),
            format!("{z} {z} A B <a@b> 1700000000 +0100\tcheckout: x\n{z} {z} A <a@b> 1700000100 -0500\tcheckout: y\n"),
        )
        .unwrap();
        assert_eq!(head_moved_at(t.path()), Some(1_700_000_100));
    }
}

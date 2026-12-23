//! Marks: named pointers to commits on main, for deploys (`prod`, `staging`). A mark moves only forward along main;
//! going back is an explicit rollback. It can be paused, and it keeps a free-form log ("what was done with this mark
//! at this commit").
//!
//! Two refs per mark, always updated together in one compare-and-swap push:
//! - `refs/spruce/marks/<name>`: the history, one commit per event. Tree: `mark.toml` ([`Mark`]); parents:
//!   [previous meta commit, target] (the first one: [target]); message = the event: `create <sha>`,
//!   `move <old>..<new>`, `rollback <old>..<new>[: reason]`, `pause[: reason]`, `resume`, `log: <text>`,
//!   `check: pass|fail <sha>` (written by `mark follow`, [`crate::mark_follow`]).
//! - `refs/marks/<name>`: the target itself, so `git checkout marks/<name>` works.
//!
//! The functions here are the library API (`Repo::mark_*` in `api.rs` wrap them in the operation log); the `*_cmd`
//! functions are the CLI's `spruce mark` commands.

use crate::error::{CONFLICT, Error, INTEGRITY, LOCKED, Result, USAGE};
use crate::landing::Violation;
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::{now, one_line, short};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Format of `mark.toml` this build writes. Readers accept every version up to this one.
pub const FORMAT: u32 = 1;
const FILE: &str = "mark.toml";
/// How long a write keeps retrying its compare-and-swap while other writers win (each round at least one does).
const PATIENCE: Duration = Duration::from_secs(30);
/// The first pause between attempts; it doubles up to [`MAX_PAUSE`].
const FIRST_PAUSE: Duration = Duration::from_millis(25);
const MAX_PAUSE: Duration = Duration::from_secs(1);

/// A mark's state: `mark.toml` of its newest meta commit.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Mark {
    #[serde(default)]
    pub format: u32,
    pub name: String,
    /// The commit on main it points to.
    pub target: String,
    /// Paths the mark cares about (for `mark follow`): a change to main outside them does not concern it.
    /// Empty: everything.
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub paused_reason: Option<String>,
    pub created: String,
    /// Who created it.
    pub author: String,
}

/// One event of a mark's history.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Event {
    /// The meta commit.
    pub commit: String,
    pub time: String,
    /// `Name <email>`.
    pub author: String,
    /// `create`, `move`, `rollback`, `pause`, `resume`, `log`, `check` (or another word written by a newer spruce).
    pub kind: String,
    /// The whole commit message.
    pub message: String,
    /// The target after the event.
    pub target: String,
    pub paused: bool,
    /// The log entry, the reason of a rollback or pause, or a check's result (`pass <sha>`, `fail <sha>`).
    pub text: Option<String>,
}

/// The result of a change: the mark before and after; `changed: false` when there was nothing to do (nothing written).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Changed {
    pub mark: Mark,
    pub before: Mark,
    pub changed: bool,
}

pub fn meta_ref(name: &str) -> String {
    format!("refs/spruce/marks/{name}")
}

pub fn target_ref(name: &str) -> String {
    format!("refs/marks/{name}")
}

pub fn not_found(name: &str) -> Error {
    Error::not_found("mark", format!("no mark named '{name}'")).next("spruce mark list")
}

/// A mark name: one valid ref name component (no `/`), not starting with `-`.
pub fn validate_name(repo: &Repo, name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name.starts_with('-')
        || name.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '\\')
        || !repo.git.ok(&["check-ref-format", &target_ref(name)]);
    if bad {
        return Err(Error::new(USAGE, "bad_mark_name", format!("invalid mark name '{name}'")));
    }
    Ok(())
}

fn parse(commit: &str, text: &str) -> Result<Mark> {
    let m: Mark = toml::from_str(text)
        .map_err(|e| Error::new(INTEGRITY, "bad_mark", format!("mark commit {commit}: {}", e.message())))?;
    crate::util::check_format("mark metadata", commit, m.format, FORMAT)?;
    Ok(m)
}

pub fn read_commit(repo: &Repo, commit: &str) -> Result<Mark> {
    let t = repo
        .git
        .show_file(commit, FILE)
        .ok_or_else(|| Error::new(INTEGRITY, "bad_mark", format!("mark commit {commit} has no {FILE}")))?;
    parse(commit, &t)
}

/// A mark as this clone knows it (after the last fetch), and its meta commit.
pub fn read(repo: &Repo, name: &str) -> Result<Option<(Mark, String)>> {
    match repo.git.rev(&meta_ref(name)) {
        Some(c) => Ok(Some((read_commit(repo, &c)?, c))),
        None => Ok(None),
    }
}

/// Every mark (sorted by name) with its meta commit: one `for-each-ref` and one `cat-file --batch`.
pub fn list(repo: &Repo) -> Result<Vec<(Mark, String)>> {
    let out = repo.git.run(&["for-each-ref", "--format=%(objectname) %(refname)", "refs/spruce/marks/"])?;
    let rows: Vec<(&str, &str)> = out
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter_map(|(c, r)| Some((c, r.strip_prefix("refs/spruce/marks/")?)))
        .collect();
    let specs: Vec<String> = rows.iter().map(|(c, _)| format!("{c}:{FILE}")).collect();
    let blobs = repo.git.read_many(&specs)?;
    rows.iter()
        .zip(blobs)
        .map(|((c, name), b)| {
            let b = b.ok_or_else(|| Error::new(INTEGRITY, "bad_mark", format!("mark commit {c} has no {FILE}")))?;
            let mut m = parse(c, &String::from_utf8_lossy(&b))?;
            m.name = name.to_string();
            Ok((m, c.to_string()))
        })
        .collect()
}

fn write(repo: &Repo, m: &Mark, parents: &[String], event: &str) -> Result<String> {
    let m = Mark { format: FORMAT, ..m.clone() };
    let text = toml::to_string(&m)?;
    repo.check_record(FILE, text.as_bytes(), event)?;
    let blob = repo.write_blob(text.as_bytes())?;
    let tree = repo.write_tree(&[(FILE.to_string(), blob)])?;
    repo.write_commit(&tree, parents, event)
}

/// The kind and text of an event message.
fn parse_event(msg: &str) -> (String, Option<String>) {
    let msg = msg.trim_end();
    let kind: String = msg.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    let text = match kind.as_str() {
        "log" => msg.strip_prefix("log:").map(|t| t.trim().to_string()),
        "rollback" | "pause" | "check" => msg.split_once(": ").map(|(_, r)| r.trim().to_string()),
        _ => None,
    };
    (kind, text.filter(|t| !t.is_empty()))
}

/// A mark's events, newest first. Stops at its `create` (the first meta commit's parent is a commit of main).
pub fn events(repo: &Repo, name: &str) -> Result<Vec<Event>> {
    let r = meta_ref(name);
    if repo.git.rev(&r).is_none() {
        return Err(not_found(name));
    }
    let mut args = vec!["log".to_string(), "--first-parent".into(), "--format=%H%x1f%aI%x1f%an <%ae>%x1f%B%x1e".into()];
    args.push(r);
    // every target is on main: leave main's own history out of the walk
    if let Some(mh) = repo.main_head() {
        args.push(format!("^{mh}"));
    }
    let out = repo.git.run_owned(&args)?;
    let rows: Vec<Vec<&str>> = out
        .split('\x1e')
        .map(|r| r.trim_start_matches('\n'))
        .filter(|r| !r.is_empty())
        .map(|r| r.splitn(4, '\x1f').collect::<Vec<_>>())
        .filter(|f| f.len() == 4)
        .collect();
    let specs: Vec<String> = rows.iter().map(|f| format!("{}:{FILE}", f[0])).collect();
    let blobs = repo.git.read_many(&specs)?;
    let mut evs = vec![];
    for (f, b) in rows.iter().zip(blobs) {
        let Some(b) = b else { break };
        let m = parse(f[0], &String::from_utf8_lossy(&b))?;
        let (kind, text) = parse_event(f[3]);
        let first = kind == "create";
        evs.push(Event {
            commit: f[0].to_string(),
            time: f[1].to_string(),
            author: f[2].to_string(),
            kind,
            message: f[3].trim_end().to_string(),
            target: m.target,
            paused: m.paused,
            text,
        });
        if first {
            break;
        }
    }
    Ok(evs)
}

fn main_head(repo: &Repo) -> Result<String> {
    repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", format!("{} has no commits", repo.main)))
}

/// A commit id from a revision; `main`, `main~2`, `main^` mean main where it lives (also on the remote).
pub fn resolve(repo: &Repo, rev: &str) -> Result<String> {
    let on_main = rev
        .strip_prefix(repo.main.as_str())
        .filter(|rest| rest.is_empty() || rest.starts_with(['~', '^']))
        .and_then(|rest| repo.git.rev(&format!("{}{rest}", repo.main_ref())));
    on_main.or_else(|| repo.git.rev(rev)).ok_or_else(|| Error::not_found("commit", format!("no commit {rev}")))
}

/// The commit is main's head or an ancestor of it.
pub fn on_main(repo: &Repo, commit: &str) -> bool {
    repo.main_head().is_some_and(|mh| repo.git.is_ancestor(commit, &mh))
}

fn require_on_main(repo: &Repo, commit: &str, given: &str) -> Result<()> {
    if on_main(repo, commit) {
        return Ok(());
    }
    Err(Error::new(USAGE, "not_on_main", format!("{given} ({}) is not on {}", short(commit), repo.main))
        .next(format!("spruce log   # commits of {}", repo.main)))
}

/// How many first-parent commits of main come after `target`.
pub fn behind(repo: &Repo, target: &str) -> usize {
    let Some(mh) = repo.main_head() else { return 0 };
    repo.git
        .run(&["rev-list", "--count", "--first-parent", &format!("{target}..{mh}")])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Subject line of a commit.
pub fn title(repo: &Repo, commit: &str) -> String {
    repo.git.run(&["log", "-1", "--format=%s", commit]).unwrap_or_default()
}

/// Run `attempt` (fetch, write, compare-and-swap push) until it does not lose the race: only `remote_moved` is
/// retried, any other result is returned at once. Pauses start at [`FIRST_PAUSE`] and double up to [`MAX_PAUSE`],
/// each a random value inside its step so racing writers spread out. After `limit`: `busy` (exit 3).
fn retry<T>(name: &str, limit: Duration, attempt: impl FnMut() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    retry_with(name, limit, attempt, || start.elapsed(), std::thread::sleep, jitter)
}

/// The loop of [`retry`] with the clock given: `elapsed` is the time since the start, `sleep` pauses, `pick` chooses
/// a pause inside a step. Tests pass a fake clock.
fn retry_with<T>(
    name: &str,
    limit: Duration,
    mut attempt: impl FnMut() -> Result<T>,
    mut elapsed: impl FnMut() -> Duration,
    mut sleep: impl FnMut(Duration),
    pick: impl Fn(Duration) -> Duration,
) -> Result<T> {
    let mut step = FIRST_PAUSE;
    loop {
        match attempt() {
            Err(e) if e.slug == "remote_moved" => {}
            other => return other,
        }
        let spent = elapsed();
        if spent >= limit {
            return Err(busy(name, spent));
        }
        sleep(pick(step).min(limit - spent));
        step = (step * 2).min(MAX_PAUSE);
    }
}

/// A random pause in the upper half of `step`.
fn jitter(step: Duration) -> Duration {
    let r = u64::from_str_radix(&crate::util::rand_hex(8), 16).unwrap_or(0) % 1000;
    step / 2 + step.mul_f64(r as f64 / 2000.0)
}

fn busy(name: &str, spent: Duration) -> Error {
    Error::new(LOCKED, "busy", format!("mark {name} keeps changing on the remote; try again"))
        .data(json!({ "mark": name, "elapsed_ms": spent.as_millis() as u64 }))
        .next("spruce mark show ".to_string() + name)
}

/// Fetch, change the mark, write one meta commit and push it with `refs/marks/<name>` in one compare-and-swap;
/// retried when someone else changed either meanwhile. `f` returns the event message, or `None` when there is
/// nothing to do (nothing is written).
pub fn mutate(repo: &Repo, name: &str, mut f: impl FnMut(&mut Mark) -> Result<Option<String>>) -> Result<Changed> {
    let _publication = repo.publication();
    retry(name, PATIENCE, || {
        repo.fetch()?;
        let (before, old) = read(repo, name)?.ok_or_else(|| not_found(name))?;
        let mut m = before.clone();
        m.name = name.to_string();
        let Some(event) = f(&mut m)? else { return Ok(Changed { mark: m, before, changed: false }) };
        let c = write(repo, &m, &[old.clone(), m.target.clone()], &event)?;
        let ups = [
            RefUpdate { src: Some(c), dst: meta_ref(name), expect: Some(old) },
            RefUpdate { src: Some(m.target.clone()), dst: target_ref(name), expect: repo.git.rev(&target_ref(name)) },
        ];
        repo.push(&ups)?;
        Ok(Changed { mark: m, before, changed: true })
    })
}

/// Create mark `name` at `at` (default: main's head), which must be on main. `paths`: what the mark cares about.
pub fn create(repo: &Repo, name: &str, at: Option<&str>, paths: &[String]) -> Result<Mark> {
    validate_name(repo, name)?;
    let paths = crate::locks::rel(repo, paths);
    let _publication = repo.publication();
    retry(name, PATIENCE, || {
        repo.fetch()?;
        if read(repo, name)?.is_some() {
            return Err(Error::new(USAGE, "mark_exists", format!("mark {name} exists"))
                .next(format!("spruce mark show {name}"))
                .next(format!("spruce mark move {name}")));
        }
        if let Some(r) = repo.git.rev(&target_ref(name)) {
            return Err(Error::new(
                USAGE,
                "mark_exists",
                format!("{} exists ({}) without mark metadata: pushed with plain git?", target_ref(name), short(&r)),
            )
            .next(format!("git push {} :{}   # remove it", repo.remote, target_ref(name))));
        }
        let main = main_head(repo)?;
        let (target, given) = match at {
            Some(a) => (resolve(repo, a)?, a.to_string()),
            None => (main, repo.main.clone()),
        };
        require_on_main(repo, &target, &given)?;
        let m = Mark {
            format: FORMAT,
            name: name.to_string(),
            target: target.clone(),
            paths: paths.clone(),
            paused: false,
            paused_reason: None,
            created: now(),
            author: repo.identity_string(),
        };
        let c = write(repo, &m, std::slice::from_ref(&target), &format!("create {target}"))?;
        let ups = [
            RefUpdate { src: Some(c), dst: meta_ref(name), expect: None },
            RefUpdate { src: Some(target), dst: target_ref(name), expect: None },
        ];
        repo.push_new(&ups)?;
        Ok(m)
    })
}

/// Move the mark forward to `to` (default: main's head): the current target must be an ancestor of it, and it
/// must be on main. The same commit is a no-op. Refused while the mark is paused.
pub fn move_to(repo: &Repo, name: &str, to: Option<&str>) -> Result<Changed> {
    mutate(repo, name, |m| {
        let (new, given) = match to {
            Some(t) => (resolve(repo, t)?, t.to_string()),
            None => (main_head(repo)?, repo.main.clone()),
        };
        if new == m.target {
            return Ok(None);
        }
        if m.paused {
            return Err(Error::new(
                CONFLICT,
                "mark_paused",
                format!(
                    "mark {name} is paused{}",
                    m.paused_reason.as_ref().map(|r| format!(": {r}")).unwrap_or_default()
                ),
            )
            .next(format!("spruce mark resume {name}")));
        }
        require_on_main(repo, &new, &given)?;
        if !repo.git.is_ancestor(&m.target, &new) {
            return Err(Error::new(
                CONFLICT,
                "not_forward",
                format!(
                    "{given} ({}) is not ahead of mark {name} ({}): marks move only forward",
                    short(&new),
                    short(&m.target)
                ),
            )
            .data(json!({ "target": m.target, "requested": new }))
            .next(format!("spruce mark rollback {name} {}", short(&new))));
        }
        let event = format!("move {}..{new}", m.target);
        m.target = new;
        Ok(Some(event))
    })
}

/// Roll the mark back to `to`, a strict ancestor of its target on main.
pub fn rollback(repo: &Repo, name: &str, to: &str, reason: Option<&str>) -> Result<Changed> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    mutate(repo, name, |m| {
        let new = resolve(repo, to)?;
        require_on_main(repo, &new, to)?;
        if new == m.target || !repo.git.is_ancestor(&new, &m.target) {
            return Err(Error::new(
                CONFLICT,
                "not_backward",
                format!(
                    "{to} ({}) is not behind mark {name} ({}): a rollback goes back",
                    short(&new),
                    short(&m.target)
                ),
            )
            .data(json!({ "target": m.target, "requested": new }))
            .next(format!("spruce mark move {name} {}", short(&new))));
        }
        let mut event = format!("rollback {}..{new}", m.target);
        if let Some(r) = reason {
            event.push_str(&format!(": {}", one_line(r, 200)));
        }
        m.target = new;
        Ok(Some(event))
    })
}

/// Pause the mark: `move` is refused until it is resumed. Pausing a paused mark changes nothing.
pub fn pause(repo: &Repo, name: &str, reason: Option<&str>) -> Result<Changed> {
    let reason = reason.map(|r| one_line(r, 200)).filter(|r| !r.is_empty());
    mutate(repo, name, |m| {
        if m.paused {
            return Ok(None);
        }
        m.paused = true;
        m.paused_reason = reason.clone();
        Ok(Some(match &reason {
            Some(r) => format!("pause: {r}"),
            None => "pause".into(),
        }))
    })
}

/// Resume a paused mark (a mark that is not paused: nothing changes).
pub fn resume(repo: &Repo, name: &str) -> Result<Changed> {
    mutate(repo, name, |m| {
        if !m.paused {
            return Ok(None);
        }
        m.paused = false;
        m.paused_reason = None;
        Ok(Some("resume".into()))
    })
}

/// Append a log entry ("what was done with this mark at this commit") at the current target.
pub fn log(repo: &Repo, name: &str, text: &str) -> Result<Changed> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::new(USAGE, "no_text", "a log entry needs text"));
    }
    mutate(repo, name, |_| Ok(Some(format!("log: {text}"))))
}

/// Remove the mark: both refs, in one compare-and-swap push. Returns the mark as it was.
pub fn delete(repo: &Repo, name: &str) -> Result<Mark> {
    let _publication = repo.publication();
    retry(name, PATIENCE, || {
        repo.fetch()?;
        let (m, old) = read(repo, name)?.ok_or_else(|| not_found(name))?;
        let mut ups = vec![RefUpdate { src: None, dst: meta_ref(name), expect: Some(old) }];
        if let Some(r) = repo.git.rev(&target_ref(name)) {
            ups.push(RefUpdate { src: None, dst: target_ref(name), expect: Some(r) });
        }
        repo.push(&ups)?;
        Ok(Mark { name: name.to_string(), ..m })
    })
}

/// A mark checked by `spruce verify`.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub name: String,
    /// `mark.toml`'s target (for `no_meta`: what `refs/marks/<name>` points to).
    pub target: String,
    pub violations: Vec<Violation>,
}

fn violation(kind: &str, message: String) -> Violation {
    Violation { kind: kind.into(), message, paths: vec![], accepted: false }
}

/// Check every mark: each move went forward and each rollback back, nothing else moved it, `refs/marks/<name>`
/// is `mark.toml`'s target, the target is on main; and no `refs/marks/*` lacks its metadata.
pub fn verify(repo: &Repo) -> Result<Vec<Checked>> {
    let marks = list(repo)?;
    let mut out = vec![];
    for (m, _) in &marks {
        let mut v = vec![];
        let evs = events(repo, &m.name)?;
        let mut prev: Option<&Event> = None;
        for e in evs.iter().rev() {
            if let Some(p) = prev
                && p.target != e.target
            {
                let (from, to) = (short(&p.target), short(&e.target));
                match e.kind.as_str() {
                    "move" if !repo.git.is_ancestor(&p.target, &e.target) => v.push(violation(
                        "move_not_forward",
                        format!(
                            "event {} moved it from {from} to {to}, which does not descend from it",
                            short(&e.commit)
                        ),
                    )),
                    "rollback" if !repo.git.is_ancestor(&e.target, &p.target) => v.push(violation(
                        "rollback_not_back",
                        format!("event {} rolled it from {from} to {to}, which is not behind it", short(&e.commit)),
                    )),
                    "move" | "rollback" => {}
                    other => v.push(violation(
                        "silent_move",
                        format!("event {} ({other}) moved it from {from} to {to}", short(&e.commit)),
                    )),
                }
            }
            prev = Some(e);
        }
        match repo.git.rev(&target_ref(&m.name)) {
            None => v.push(violation("ref_missing", format!("{} is missing", target_ref(&m.name)))),
            Some(r) if r != m.target => v.push(violation(
                "ref_mismatch",
                format!(
                    "{} points to {}, its metadata to {} (moved with plain git?)",
                    target_ref(&m.name),
                    short(&r),
                    short(&m.target)
                ),
            )),
            Some(_) => {}
        }
        if !on_main(repo, &m.target) {
            v.push(violation("target_off_main", format!("its target {} is not on {}", short(&m.target), repo.main)));
        }
        out.push(Checked { name: m.name.clone(), target: m.target.clone(), violations: v });
    }
    let refs = repo.git.run(&["for-each-ref", "--format=%(objectname) %(refname)", "refs/marks/"])?;
    for (c, r) in refs.lines().filter_map(|l| l.split_once(' ')) {
        let Some(name) = r.strip_prefix("refs/marks/") else { continue };
        if !marks.iter().any(|(m, _)| m.name == name) {
            out.push(Checked {
                name: name.to_string(),
                target: c.to_string(),
                violations: vec![violation("no_meta", format!("{r} exists without {}", meta_ref(name)))],
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

// ---- the `spruce mark` commands ----

/// A mark as the commands print it: its state plus the target's title and how far behind main it is.
pub fn view(repo: &Repo, m: &Mark) -> Value {
    json!({
        "name": m.name,
        "target": m.target,
        "title": title(repo, &m.target),
        "behind": behind(repo, &m.target),
        "paused": m.paused,
        "paused_reason": m.paused_reason,
        "paths": m.paths,
        "created": m.created,
        "author": m.author,
    })
}

fn line(repo: &Repo, m: &Mark) -> String {
    let n = behind(repo, &m.target);
    let mut s = format!("{:<16} {} {:<44}", m.name, short(&m.target), one_line(&title(repo, &m.target), 44));
    s.push_str(&if n == 0 { "  at main".to_string() } else { format!("  {n} behind") });
    if m.paused {
        s.push_str("  paused");
        if let Some(r) = &m.paused_reason {
            s.push_str(&format!(": {r}"));
        }
    }
    s
}

/// `<sha> <title> (N behind main)`.
fn target_line(repo: &Repo, m: &Mark) -> String {
    let n = behind(repo, &m.target);
    let at = if n == 0 { format!("at {}", repo.main) } else { format!("{n} behind {}", repo.main) };
    format!("{} {} ({at})", short(&m.target), one_line(&title(repo, &m.target), 60))
}

fn changed_out(repo: &Repo, c: &Changed, human: String) -> Out {
    Out::new(
        human,
        json!({ "mark": view(repo, &c.mark), "from": c.before.target, "to": c.mark.target, "changed": c.changed }),
    )
}

/// `spruce mark create NAME [--at COMMIT] [--paths P...]`.
pub fn create_cmd(repo: &Repo, name: &str, at: Option<&str>, paths: &[String]) -> Result<Out> {
    let m = create(repo, name, at, paths)?;
    Ok(Out::new(format!("created mark {name} at {}", target_line(repo, &m)), json!({ "mark": view(repo, &m) }))
        .next(format!("git checkout marks/{name}   # what it points to"))
        .next(format!("spruce mark move {name}   # after the next landing")))
}

/// `spruce mark move NAME [COMMIT]`.
pub fn move_cmd(repo: &Repo, name: &str, to: Option<&str>) -> Result<Out> {
    let c = move_to(repo, name, to)?;
    let human = if c.changed {
        format!("moved mark {name} {} → {}", short(&c.before.target), target_line(repo, &c.mark))
    } else {
        format!("mark {name} is already at {}", short(&c.mark.target))
    };
    Ok(changed_out(repo, &c, human).next(format!("spruce mark log {name} \"<what was done>\"")))
}

/// `spruce mark rollback NAME COMMIT [--reason R]`.
pub fn rollback_cmd(repo: &Repo, name: &str, to: &str, reason: Option<&str>) -> Result<Out> {
    let c = rollback(repo, name, to, reason)?;
    let human = format!("rolled mark {name} back {} → {}", short(&c.before.target), target_line(repo, &c.mark));
    let out = changed_out(repo, &c, human);
    Ok(if c.mark.paused {
        out.next(format!("spruce mark log {name} \"<what was done>\""))
    } else {
        out.next(format!("spruce mark pause {name} --reason \"<why>\"   # keep it from moving forward again"))
    })
}

/// `spruce mark pause NAME [--reason R]`.
pub fn pause_cmd(repo: &Repo, name: &str, reason: Option<&str>) -> Result<Out> {
    let c = pause(repo, name, reason)?;
    let human = if c.changed { format!("paused mark {name}") } else { format!("mark {name} is already paused") };
    Ok(changed_out(repo, &c, human).next(format!("spruce mark resume {name}")))
}

/// `spruce mark resume NAME`.
pub fn resume_cmd(repo: &Repo, name: &str) -> Result<Out> {
    let c = resume(repo, name)?;
    let human = if c.changed { format!("resumed mark {name}") } else { format!("mark {name} is not paused") };
    Ok(changed_out(repo, &c, human).next(format!("spruce mark move {name}")))
}

/// `spruce mark log NAME TEXT...`.
pub fn log_cmd(repo: &Repo, name: &str, text: &str) -> Result<Out> {
    let c = log(repo, name, text)?;
    let mut out = changed_out(repo, &c, format!("logged at mark {name} ({})", short(&c.mark.target)));
    out.data["text"] = json!(text.trim());
    Ok(out.next(format!("spruce mark show {name}")))
}

/// `spruce mark show NAME`: the state and every event, newest first.
pub fn show_cmd(repo: &Repo, name: &str) -> Result<Out> {
    repo.fetch_to_read()?;
    let (m, _) = read(repo, name)?.ok_or_else(|| not_found(name))?;
    let evs = events(repo, name)?;
    let mut human = line(repo, &m);
    if !m.paths.is_empty() {
        human.push_str(&format!("\npaths: {}", m.paths.join(", ")));
    }
    human.push_str(&format!(
        "\ncreated {} by {}\n",
        m.created.get(..16).unwrap_or(&m.created).replace('T', " "),
        m.author
    ));
    for e in &evs {
        let what = match (e.kind.as_str(), &e.text) {
            ("move" | "rollback", t) => {
                let (from, to) =
                    e.message.split_whitespace().nth(1).and_then(|r| r.split_once("..")).unwrap_or(("", ""));
                let to = to.split(':').next().unwrap_or(to);
                format!(
                    "{} {}..{}{}",
                    e.kind,
                    short(from),
                    short(to),
                    t.as_ref().map(|t| format!(": {t}")).unwrap_or_default()
                )
            }
            ("check", Some(t)) => match t.split_once(' ') {
                Some((result, commit)) => format!("check: {result} {}", short(commit)),
                None => format!("check: {t}"),
            },
            (k, Some(t)) => format!("{k}: {t}"),
            (k, None) => k.to_string(),
        };
        human.push_str(&format!(
            "\n{}  {} {:<20} {}",
            e.time.get(..16).unwrap_or(&e.time).replace('T', " "),
            short(&e.target),
            e.author.split(" <").next().unwrap_or(&e.author),
            one_line(&what, 80)
        ));
    }
    let data =
        json!({ "mark": view(repo, &m), "events": evs, "fetched_secs_ago": crate::fetched::secs_ago(repo, None) });
    Ok(Out::new(human, data).next(format!("spruce mark move {name}")))
}

/// `spruce mark list`: every mark.
pub fn list_cmd(repo: &Repo) -> Result<Out> {
    repo.fetch_to_read()?;
    let ms = list(repo)?;
    let ago = crate::fetched::secs_ago(repo, None);
    if ms.is_empty() {
        return Ok(
            Out::new("no marks", json!({ "marks": [], "fetched_secs_ago": ago })).next("spruce mark create <name>")
        );
    }
    let human = ms.iter().map(|(m, _)| line(repo, m)).collect::<Vec<_>>().join("\n");
    let views: Vec<Value> = ms.iter().map(|(m, _)| view(repo, m)).collect();
    Ok(Out::new(human, json!({ "marks": views, "fetched_secs_ago": ago })).next("spruce mark show <name>"))
}

/// `spruce mark delete NAME`.
pub fn delete_cmd(repo: &Repo, name: &str) -> Result<Out> {
    let m = delete(repo, name)?;
    Ok(Out::new(
        format!("deleted mark {name} (was at {})", short(&m.target)),
        json!({ "deleted": name, "target": m.target }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_messages() {
        assert_eq!(parse_event("create abc"), ("create".into(), None));
        assert_eq!(parse_event("move a..b"), ("move".into(), None));
        assert_eq!(parse_event("rollback a..b: broke login"), ("rollback".into(), Some("broke login".into())));
        assert_eq!(parse_event("rollback a..b"), ("rollback".into(), None));
        assert_eq!(parse_event("pause: freeze"), ("pause".into(), Some("freeze".into())));
        assert_eq!(parse_event("pause"), ("pause".into(), None));
        assert_eq!(parse_event("check: fail abc"), ("check".into(), Some("fail abc".into())));
        assert_eq!(parse_event("resume\n"), ("resume".into(), None));
        assert_eq!(
            parse_event("log: deployed: v1\nsecond line"),
            ("log".into(), Some("deployed: v1\nsecond line".into()))
        );
    }

    #[test]
    fn toml_round_trip() {
        let m = Mark {
            format: FORMAT,
            name: "prod".into(),
            target: "a".repeat(40),
            paths: vec!["api".into()],
            paused: true,
            paused_reason: None,
            created: "2026-12-16T00:00:00Z".into(),
            author: "T <t@x>".into(),
        };
        let t = toml::to_string(&m).unwrap();
        assert!(!t.contains("paused_reason"), "{t}");
        assert_eq!(parse("c", &t).unwrap(), m);
    }

    fn moved() -> Error {
        crate::error::Error::of(
            crate::error::ErrorKind::RefMoved { name: String::new(), expected: String::new(), actual: String::new() },
            "remote_moved",
            "the remote changed underneath us",
        )
    }

    /// `retry_with` on a fake clock: the sleep moves "now" forward and records the pause, the pause is the step.
    fn fake<T>(limit: Duration, attempt: impl FnMut() -> Result<T>) -> (Result<T>, Vec<Duration>) {
        use std::cell::{Cell, RefCell};
        let now = Cell::new(Duration::ZERO);
        let pauses = RefCell::new(Vec::new());
        let r = retry_with(
            "prod",
            limit,
            attempt,
            || now.get(),
            |d| {
                now.set(now.get() + d);
                pauses.borrow_mut().push(d);
            },
            |step| step,
        );
        (r, pauses.into_inner())
    }

    fn ms(v: &[u64]) -> Vec<Duration> {
        v.iter().map(|&m| Duration::from_millis(m)).collect()
    }

    #[test]
    fn retry_gives_up_with_busy_after_the_limit() {
        let mut n = 0;
        let (r, pauses) = fake::<()>(Duration::from_millis(200), || {
            n += 1;
            Err(moved())
        });
        let e = r.unwrap_err();
        assert_eq!((e.code(), e.slug.as_str()), (LOCKED, "busy"));
        assert_eq!(e.message, "mark prod keeps changing on the remote; try again");
        assert_eq!(e.data["mark"], json!("prod"));
        assert_eq!(e.data["elapsed_ms"], json!(200), "{:?}", e.data);
        assert_eq!(e.next, ["spruce mark show prod"]);
        // pauses 25, 50, 100, then 200 ms cut to the 25 ms that are left
        assert_eq!(pauses, ms(&[25, 50, 100, 25]));
        assert_eq!(n, 5, "{n} attempts");
    }

    #[test]
    fn retry_steps_stop_growing_at_the_max_pause() {
        let limit = Duration::from_secs(5);
        let mut n = 0;
        let (r, pauses) = fake::<()>(limit, || {
            n += 1;
            Err(moved())
        });
        assert_eq!(r.unwrap_err().slug, "busy");
        // 25, 50, ... 800 ms (1575 ms), then 1 s steps, the last one cut to what is left of 5 s
        assert_eq!(pauses, ms(&[25, 50, 100, 200, 400, 800, 1000, 1000, 1000, 425]));
        assert!(pauses.iter().all(|&p| p <= MAX_PAUSE));
        assert_eq!(pauses.iter().sum::<Duration>(), limit);
        assert_eq!(n, pauses.len() + 1);
    }

    #[test]
    fn retry_returns_another_error_at_once() {
        let mut n = 0;
        let (r, pauses) = fake::<()>(PATIENCE, || {
            n += 1;
            Err(Error::new(USAGE, "mark_not_found", "no mark prod"))
        });
        assert_eq!((r.unwrap_err().slug.as_str(), n), ("mark_not_found", 1));
        assert_eq!(pauses, []);
        // a win after a lost race: the result of the winning attempt
        let mut n = 0;
        let (r, pauses) = fake(PATIENCE, || {
            n += 1;
            if n < 3 { Err(moved()) } else { Ok(n) }
        });
        assert_eq!(r.unwrap(), 3);
        assert_eq!(pauses, ms(&[25, 50]));
    }

    #[test]
    fn pauses_stay_inside_their_step() {
        for _ in 0..100 {
            let p = jitter(FIRST_PAUSE);
            assert!(p >= FIRST_PAUSE / 2 && p <= FIRST_PAUSE, "{p:?}");
        }
    }
}

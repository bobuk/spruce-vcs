//! `spruce mark follow` and `spruce mark watch`.
//!
//! `follow` is a local runner that moves a mark along main by itself: every interval it fetches and takes main's
//! head as the candidate. When the mark has `paths` and main changed none of them since its target, the mark is
//! moved to the candidate without running anything (what it deploys is the same). Otherwise the `check` command runs
//! on the candidate: a failure is recorded in the mark's history (`check: fail <sha>`) and the mark stays where it
//! is; that commit is not checked again until main moves (or the mark is paused and resumed). A pass is recorded
//! (`check: pass <sha>`), the mark moves to the candidate and the `run` command (the deploy) runs. When the deploy
//! fails the mark is paused (`pause: run failed ...`) and rolled back to where it was.
//!
//! The commands run with `sh -c` in the root of the working tree, whatever is checked out there: the candidate is
//! in `SPRUCE_COMMIT` (with `SPRUCE_MARK`, `SPRUCE_PREVIOUS`, `SPRUCE_MARK_PATHS`, `SPRUCE_EVENT`); a command that
//! needs the candidate's files checks it out itself (`git worktree add`, `git archive`). A line `::step NAME` in
//! their output becomes a log entry of the mark.
//!
//! The library prints nothing: events and the commands' output go to a [`Sink`].

use crate::error::{CONFLICT, Error, GENERAL, LOCKED, Result, USAGE};
use crate::marks::{self, Mark};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{one_line, short};
use serde_json::{Value, json};
use std::io::BufRead;
use std::time::{Duration, Instant};

/// What `follow` does.
pub struct FollowOpts {
    /// The mark.
    pub name: String,
    /// The deploy: a shell command run after the mark moved.
    pub run: String,
    /// The check: a shell command run on the candidate before the mark moves.
    pub check: Option<String>,
    /// Time between iterations.
    pub interval: Duration,
    /// One iteration; the result says what happened.
    pub once: bool,
}

/// Where `follow` reports.
pub trait Sink {
    /// An event: JSON (its `event` field names it) and a line for people.
    fn event(&mut self, data: &Value, human: &str);
    /// One line of a command's output (with its newline); `stderr`: it came from the command's stderr.
    fn output(&mut self, line: &[u8], stderr: bool);
}

/// What one iteration did.
struct Iteration {
    /// `deployed`, `moved`, `up_to_date`, `held`, `paused`, `check_failed`, `run_failed`.
    outcome: &'static str,
    mark: Mark,
    /// The target before the iteration.
    from: String,
    /// The candidate (main's head), when there was one.
    commit: Option<String>,
    /// Exit code of the command that failed.
    code: Option<i32>,
    human: String,
}

/// The environment of one command run.
struct Ctx<'a> {
    name: &'a str,
    commit: &'a str,
    previous: &'a str,
    paths: &'a [String],
}

fn ev(name: &str, kind: &str, extra: Value) -> Value {
    let mut v = json!({ "event": kind, "mark": name });
    if let (Some(o), Value::Object(e)) = (v.as_object_mut(), extra) {
        o.extend(e);
    }
    v
}

/// Main changed one of `paths` between `from` and `to`.
fn touched(repo: &Repo, from: &str, to: &str, paths: &[String]) -> Result<bool> {
    let mut args = vec!["diff".to_string(), "--name-only".into(), "--no-renames".into(), from.into(), to.into()];
    args.push("--".into());
    args.extend(paths.iter().map(|p| format!(":(top,literal){p}")));
    Ok(!repo.git.run_owned(&args)?.trim().is_empty())
}

/// `check: fail <commit>` is in the mark's history since its last move, rollback or resume.
fn failed_before(repo: &Repo, name: &str, commit: &str) -> Result<bool> {
    let fail = format!("check: fail {commit}");
    for e in marks::events(repo, name)? {
        match e.kind.as_str() {
            "check" if e.message == fail => return Ok(true),
            "move" | "rollback" | "create" | "resume" => return Ok(false),
            _ => {}
        }
    }
    Ok(false)
}

/// Run `cmd` with `sh -c` in the working tree's root, its output streamed to the sink line by line; `::step NAME`
/// lines become log entries of the mark. Returns the exit code (-1: killed by a signal).
fn run_cmd(repo: &Repo, cx: &Ctx, event: &str, cmd: &str, sink: &mut dyn Sink) -> Result<i32> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(&repo.root)
        .env("SPRUCE_MARK", cx.name)
        .env("SPRUCE_COMMIT", cx.commit)
        .env("SPRUCE_PREVIOUS", cx.previous)
        .env("SPRUCE_MARK_PATHS", cx.paths.join("\n"))
        .env("SPRUCE_EVENT", event)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::new(GENERAL, "spawn_failed", format!("cannot run sh: {e}")))?;
    let (tx, rx) = std::sync::mpsc::channel::<(Vec<u8>, bool)>();
    let readers: Vec<_> = [
        (Box::new(child.stdout.take().expect("piped")) as Box<dyn std::io::Read + Send>, false),
        (Box::new(child.stderr.take().expect("piped")), true),
    ]
    .into_iter()
    .map(|(r, err)| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut r = std::io::BufReader::new(r);
            loop {
                let mut line = vec![];
                match r.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send((line, err)).is_err() {
                            break;
                        }
                    }
                }
            }
        })
    })
    .collect();
    drop(tx);
    for (line, err) in rx {
        sink.output(&line, err);
        let text = String::from_utf8_lossy(&line);
        if let Some(step) = text.trim().strip_prefix("::step ").map(str::trim).filter(|s| !s.is_empty()) {
            let step = one_line(step, 120);
            let entry = format!("step: {step} ({event} {})", short(cx.commit));
            match marks::log(repo, cx.name, &entry) {
                Ok(_) => sink.event(
                    &ev(cx.name, "step", json!({ "for": event, "commit": cx.commit, "step": step })),
                    &format!("[{}] {event} step: {step}", cx.name),
                ),
                Err(e) => sink.event(
                    &ev(cx.name, "error", json!({ "kind": e.slug, "message": e.message })),
                    &format!("[{}] cannot log step {step}: {}", cx.name, e.message),
                ),
            }
        }
    }
    for r in readers {
        let _ = r.join();
    }
    Ok(child.wait()?.code().unwrap_or(-1))
}

fn record(repo: &Repo, name: &str, event: String) -> Result<Mark> {
    Ok(marks::mutate(repo, name, |_| Ok(Some(event.clone())))?.mark)
}

/// One iteration of `follow`.
fn iterate(repo: &Repo, o: &FollowOpts, sink: &mut dyn Sink) -> Result<Iteration> {
    let name = o.name.as_str();
    repo.fetch()?;
    let (m, _) = marks::read(repo, name)?.ok_or_else(|| marks::not_found(name))?;
    let from = m.target.clone();
    let it = |outcome, mark: Mark, commit: Option<&str>, code, human: String| Iteration {
        outcome,
        mark,
        from: from.clone(),
        commit: commit.map(String::from),
        code,
        human,
    };
    if m.paused {
        let why = m.paused_reason.as_ref().map(|r| format!(": {r}")).unwrap_or_default();
        return Ok(it("paused", m, None, None, format!("mark {name} is paused{why}")));
    }
    let head = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", format!("{} has no commits", repo.main)))?;
    if head == m.target {
        let human = format!("mark {name} is at {} ({})", repo.main, short(&head));
        return Ok(it("up_to_date", m, None, None, human));
    }
    if !repo.git.is_ancestor(&m.target, &head) {
        return Err(Error::new(
            CONFLICT,
            "not_forward",
            format!("{} ({}) is not ahead of mark {name} ({})", repo.main, short(&head), short(&m.target)),
        )
        .data(json!({ "target": m.target, "requested": head }))
        .next(format!("spruce mark show {name}")));
    }
    if failed_before(repo, name, &head)? {
        let human = format!("mark {name} stays at {}: the check of {} failed before", short(&from), short(&head));
        return Ok(it("held", m, Some(&head), None, human));
    }
    if !m.paths.is_empty() && !touched(repo, &m.target, &head, &m.paths)? {
        let c = marks::move_to(repo, name, Some(&head))?;
        sink.event(
            &ev(name, "move", json!({ "from": from, "to": head, "ran": false })),
            &format!("[{name}] move {}..{}: no change in {}", short(&from), short(&head), m.paths.join(", ")),
        );
        let human = format!("moved mark {name} {}..{} (nothing to run)", short(&from), short(&head));
        return Ok(it("moved", c.mark, Some(&head), None, human));
    }
    let cx = Ctx { name, commit: &head, previous: &from, paths: &m.paths };
    if let Some(check) = &o.check {
        sink.event(
            &ev(name, "check", json!({ "commit": head, "previous": from })),
            &format!("[{name}] check {}", short(&head)),
        );
        let code = run_cmd(repo, &cx, "check", check, sink)?;
        let pass = code == 0;
        let mark = record(repo, name, format!("check: {} {head}", if pass { "pass" } else { "fail" }))?;
        let kind = if pass { "check_pass" } else { "check_fail" };
        sink.event(
            &ev(name, kind, json!({ "commit": head, "code": code })),
            &format!("[{name}] check {} {}", if pass { "passed" } else { "failed" }, short(&head)),
        );
        if !pass {
            let human =
                format!("check of {} failed (exit {code}): mark {name} stays at {}", short(&head), short(&from));
            return Ok(it("check_failed", mark, Some(&head), Some(code), human));
        }
    }
    let c = marks::move_to(repo, name, Some(&head))?;
    sink.event(
        &ev(name, "move", json!({ "from": from, "to": head, "ran": true })),
        &format!("[{name}] move {}..{}", short(&from), short(&head)),
    );
    sink.event(
        &ev(name, "run", json!({ "commit": head, "previous": from })),
        &format!("[{name}] run {}", short(&head)),
    );
    let code = run_cmd(repo, &cx, "run", &o.run, sink)?;
    if code == 0 {
        sink.event(&ev(name, "run_ok", json!({ "commit": head })), &format!("[{name}] run done {}", short(&head)));
        let human =
            format!("deployed {} {}: mark {name} moved from {}", short(&head), marks::title(repo, &head), short(&from));
        return Ok(it("deployed", c.mark, Some(&head), None, human));
    }
    sink.event(
        &ev(name, "run_fail", json!({ "commit": head, "code": code })),
        &format!("[{name}] run failed (exit {code}) {}", short(&head)),
    );
    // pause first, so that no other follower moves it meanwhile; then roll back, unless someone moved it since
    let reason = format!("run failed (exit {code}) at {}", short(&head));
    let p = marks::pause(repo, name, Some(&reason))?;
    let mark = if p.mark.target == head {
        let r = marks::rollback(repo, name, &from, Some(&reason))?;
        sink.event(
            &ev(name, "rollback", json!({ "from": head, "to": from, "reason": reason })),
            &format!("[{name}] rollback {}..{} and pause: {reason}", short(&head), short(&from)),
        );
        r.mark
    } else {
        p.mark
    };
    let human = format!("{reason}: mark {name} rolled back to {} and paused", short(&mark.target));
    Ok(it("run_failed", mark, Some(&head), Some(code), human))
}

/// Outcomes that only say how things stand (in the loop, reported when they change).
fn quiet(outcome: &str) -> bool {
    matches!(outcome, "up_to_date" | "paused" | "held")
}

fn result(repo: &Repo, name: &str, i: Iteration) -> Result<Out> {
    let data = json!({
        "outcome": i.outcome,
        "mark": marks::view(repo, &i.mark),
        "from": i.from,
        "commit": i.commit,
        "code": i.code,
    });
    let fail = |code, slug: &str| {
        let mut e = Error::new(code, slug, i.human.clone()).data(data.clone());
        e.next.push(format!("spruce mark show {name}"));
        e
    };
    match i.outcome {
        "paused" => Err(fail(CONFLICT, "mark_paused").next(format!("spruce mark resume {name}"))),
        "run_failed" => Err(fail(CONFLICT, "run_failed").next(format!("spruce mark resume {name}"))),
        "check_failed" => Err(fail(GENERAL, "check_failed")),
        "held" => {
            let mut e = fail(GENERAL, "check_failed");
            e.data["recorded_before"] = json!(true);
            Err(e)
        }
        _ => Ok(Out::new(i.human, data).next(format!("spruce mark show {name}"))),
    }
}

/// `spruce mark follow`: iterate every interval until a fatal error; with `once`, one iteration, whose outcome
/// is the result: `deployed`, `moved`, `up_to_date` (exit 0); `check_failed` (exit 1, also when the head of main
/// failed its check before: `recorded_before`); `mark_paused`, `run_failed` (exit 5).
pub fn follow_cmd(repo: &Repo, o: &FollowOpts, sink: &mut dyn Sink) -> Result<Out> {
    marks::validate_name(repo, &o.name)?;
    let mut last: Option<(&'static str, String, Option<String>)> = None;
    loop {
        match iterate(repo, o, sink) {
            Ok(i) if o.once => return result(repo, &o.name, i),
            Ok(i) => {
                let state = (i.outcome, i.mark.target.clone(), i.commit.clone());
                if quiet(i.outcome) && last.as_ref() != Some(&state) {
                    let data = json!({ "target": i.mark.target, "commit": i.commit, "reason": i.mark.paused_reason });
                    sink.event(&ev(&o.name, i.outcome, data), &format!("[{}] {}", o.name, i.human));
                }
                last = Some(state);
            }
            Err(e) if o.once || e.code() == USAGE => return Err(e),
            Err(e) => {
                sink.event(
                    &ev(&o.name, "error", json!({ "code": e.code(), "kind": e.slug, "message": e.message })),
                    &format!("[{}] error: {}", o.name, e.message),
                );
                last = None;
            }
        }
        std::thread::sleep(o.interval);
    }
}

/// `spruce mark watch NAME`: poll (fetching) until the mark's target or paused state differs from what it was
/// when the watch began (or from `from`, a commit taken as its target then); exit 3 (`timeout`) when that does not
/// happen within `timeout`.
pub fn watch_cmd(
    repo: &Repo,
    name: &str,
    timeout: Option<Duration>,
    interval: Duration,
    from: Option<&str>,
) -> Result<Out> {
    let start = Instant::now();
    repo.fetch_soft()?;
    let (m, _) = marks::read(repo, name)?.ok_or_else(|| marks::not_found(name))?;
    let target = match from {
        Some(f) => marks::resolve(repo, f)?,
        None => m.target.clone(),
    };
    let paused = m.paused;
    let mut m = m;
    loop {
        if m.target != target || m.paused != paused {
            let mut changed = vec![];
            let mut human = vec![];
            if m.target != target {
                changed.push("target");
                human.push(format!("moved {}..{}", short(&target), short(&m.target)));
            }
            if m.paused != paused {
                changed.push("paused");
                human.push(match (&m.paused, &m.paused_reason) {
                    (true, Some(r)) => format!("paused: {r}"),
                    (true, None) => "paused".into(),
                    (false, _) => "resumed".into(),
                });
            }
            let human = format!(
                "mark {name} {}; now at {} {}",
                human.join(", "),
                short(&m.target),
                one_line(&marks::title(repo, &m.target), 60)
            );
            return Ok(Out::new(
                human,
                json!({
                    "mark": marks::view(repo, &m),
                    "before": { "target": target, "paused": paused },
                    "changed": changed,
                }),
            )
            .next(format!("spruce mark show {name}")));
        }
        let left = timeout.map(|t| t.saturating_sub(start.elapsed()));
        if left == Some(Duration::ZERO) {
            let secs = timeout.unwrap_or_default().as_secs();
            return Err(Error::new(LOCKED, "timeout", format!("mark {name} did not change in {secs}s"))
                .data(json!({ "mark": marks::view(repo, &m) }))
                .next(format!("spruce mark watch {name} --from {}", short(&m.target))));
        }
        std::thread::sleep(left.map_or(interval, |l| l.min(interval)));
        repo.fetch_soft()?;
        m = marks::read(repo, name)?.ok_or_else(|| marks::not_found(name))?.0;
    }
}

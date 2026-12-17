//! What a journal turn costs in a clone of a real repository: `Repo::open`, a tracked file edited, a step with a
//! snapshot, a step without one (the turn of `tests/journal_turn_cost.rs`). Prints the median and p95 turn time
//! and the git processes per turn.
//!
//! `cargo run --release -p spruce-vcs-core --example journal_bench -- <repo> [--cm [--after-checkout]] [--turns N]
//! [--git-reads] [--at <rev>]`
//!
//! The clone is made in a temporary folder (`git clone --no-local`, so its objects are packed as in a real clone)
//! and removed at the end. `--git-reads` takes the steps through git (`journal::force_git_reads`): the tip, HEAD,
//! the snapshot (`git add` + `write-tree`) and the ref update, as spruce did before it did them in process.
//! `--at <rev>` checks the clone out at that commit (on `main`) first, to measure the same tree anywhere.
//!
//! `--cm` repeats what CM does, with a `Repo::open` for every step: a turn is a `prompt` step without a snapshot
//! and a `turn` step with one; between them each turn makes 2 calls, a call being one `.rs` file changed in the
//! worktree and a `tool` step with a snapshot that excludes `target`. Prints the median and p95 of a turn (its two
//! steps) and of a call (its step, the file write not counted), the git processes per step, and the limits for
//! the machine. Exits non-zero when a step fails (not when a limit is passed: the numbers are for a person).
//!
//! `--after-checkout` (with `--cm`): after the usual run, 10 rounds of all tracked files rewritten as a checkout does
//! (removed, then `git checkout-index -f -a`), then a pause past the snapshot's `recent` margin (30 ms, or 2.1 s where
//! file times are whole seconds: in CM an agent starts and a model answers before the first step), then 3 CM turns.
//! Prints one more line, `after checkout:`: the first snapshot step of each exclusion set (the `tool` steps and the
//! `turn` steps keep separate private indexes, so each reads the rewritten files once) and the later snapshot steps,
//! median/p95 ms, and the most files a later step read (`journal::snapshot_reads`). Then the same 10 rounds with no
//! pause, on a line of their own (`no pause after checkout:`): a step that read files written within the margin smudges
//! them, so the next step of its exclusion set reads them again (and so on while the steps keep within the margin). No
//! limits for these lines.
//! `JOURNAL_BENCH_VERBOSE=1` prints each step's time (and the git processes of the traced ones) to stderr.

use serde_json::json;
use spruce_vcs_core::journal::{force_git_reads, snapshot_reads};
use spruce_vcs_core::{Identity, Main, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut repo, mut turns, mut git_reads, mut cm, mut at) = (None, 50usize, false, false, None);
    let mut after_checkout = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--turns" => turns = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).unwrap_or_else(|| usage()),
            "--git-reads" => git_reads = true,
            "--cm" => cm = true,
            "--after-checkout" => after_checkout = true,
            "--at" => at = Some(args.next().unwrap_or_else(|| usage())),
            "-h" | "--help" => usage(),
            _ if repo.is_none() && !a.starts_with('-') => repo = Some(PathBuf::from(a)),
            _ => usage(),
        }
    }
    let Some(src) = repo else { usage() };
    if after_checkout && !cm {
        usage()
    }
    let src = src.canonicalize().unwrap_or_else(|e| fail(&format!("{}: {e}", src.display())));
    let tmp = std::env::temp_dir().join(format!("spruce-journal-bench-{}", std::process::id()));
    let dir = tmp.join("clone");
    let res = if cm {
        run_cm(&src, &tmp, &dir, turns, git_reads, at.as_deref(), after_checkout)
    } else {
        run(&src, &tmp, &dir, turns, git_reads, at.as_deref())
    };
    let _ = std::fs::remove_dir_all(&tmp);
    if let Err(e) = res {
        fail(&e);
    }
}

fn usage() -> ! {
    eprintln!("usage: journal_bench <repo> [--cm [--after-checkout]] [--turns N] [--git-reads] [--at <rev>]");
    std::process::exit(2)
}

fn fail(msg: &str) -> ! {
    eprintln!("journal_bench: {msg}");
    std::process::exit(1)
}

fn opts(trace: Option<&Path>) -> Options {
    Options {
        identity: Some(Identity { name: "Bench".into(), email: "bench@example.com".into(), signing_key: None }),
        main: Some(Main::Local("main".into())),
        git_env: trace.map(|t| vec![("GIT_TRACE2_EVENT".into(), t.to_string_lossy().into())]).unwrap_or_default(),
        ..Options::default()
    }
}

/// A clone of `src` in `dir` (inside `tmp`), on `main` at `at` when given, and its tracked files.
fn clone(src: &Path, tmp: &Path, dir: &Path, at: Option<&str>) -> Result<String, String> {
    std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    let out = Command::new("git")
        .args(["clone", "-q", "--no-local"])
        .arg(src)
        .arg(dir)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git clone: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if let Some(rev) = at {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["checkout", "-q", "-B", "main", rev])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("git checkout {rev}: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
    }
    let files = Command::new("git").current_dir(dir).args(["ls-files"]).output().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&files.stdout).to_string())
}

fn trace_len(t: &Path) -> usize {
    std::fs::read_to_string(t).map(|t| t.len()).unwrap_or(0)
}

/// The git processes in the trace after `from` bytes.
fn starts_after(trace: &Path, from: usize) -> usize {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    text.get(from..).unwrap_or_default().lines().filter(|l| l.contains(r#""event":"start""#)).count()
}

/// The median and p95 of `ms`.
fn quantiles(ms: &mut [f64]) -> (f64, f64) {
    ms.sort_by(f64::total_cmp);
    let pick = |q: f64| ms[((ms.len() as f64 * q).ceil() as usize).clamp(1, ms.len()) - 1];
    (pick(0.5), pick(0.95))
}

/// One CM step: `Repo::open`, then the step. `snapshot`: the worktree, with `exclude`.
fn cm_step(dir: &Path, trace: Option<&Path>, kind: &str, n: usize, snapshot: bool) -> Result<(), String> {
    let repo = Repo::open(dir, opts(trace)).map_err(|e| format!("Repo::open: {e}"))?;
    let step = Step {
        session: "bench-cm".into(),
        kind: kind.into(),
        summary: format!("{kind} {n}"),
        data: json!({ "n": n }),
        worktree: snapshot.then(|| dir.to_path_buf()),
        exclude: if snapshot && kind == "tool" { vec!["target".into()] } else { vec![] },
        ..Step::default()
    };
    repo.journal_record(step).map(|_| ()).map_err(|e| format!("{kind} step: {e}"))
}

fn run_cm(
    src: &Path,
    tmp: &Path,
    dir: &Path,
    turns: usize,
    git_reads: bool,
    at: Option<&str>,
    after_checkout: bool,
) -> Result<(), String> {
    const CALLS: usize = 2;
    let files = clone(src, tmp, dir, at)?;
    let file = files
        .lines()
        .find(|l| l.ends_with(".rs") && l.contains("/src/"))
        .or_else(|| files.lines().find(|l| l.ends_with(".rs")))
        .or_else(|| files.lines().next())
        .ok_or("the repository has no files")?
        .to_string();
    let path = dir.join(&file);
    let original = std::fs::read(&path).map_err(|e| e.to_string())?;
    force_git_reads(git_reads);
    let edit = |n: usize, c: usize| -> Result<(), String> {
        let mut text = original.clone();
        text.extend_from_slice(format!("\n// turn {n} call {c}\n").as_bytes());
        std::fs::write(&path, text).map_err(|e| e.to_string())
    };
    // one turn: (prompt + turn ms, each call's ms); with a trace, the git processes of each step
    let turn = |n: usize, trace: Option<&Path>, procs: &mut Vec<(String, usize)>| -> Result<(f64, Vec<f64>), String> {
        let timed = |kind: &str, snapshot: bool, procs: &mut Vec<(String, usize)>| -> Result<f64, String> {
            let before = trace.map_or(0, trace_len);
            let t = Instant::now();
            cm_step(dir, trace, kind, n, snapshot)?;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            if std::env::var_os("JOURNAL_BENCH_VERBOSE").is_some() {
                eprintln!("{kind} {n}: {ms:.1} ms");
                if let Some(tr) = trace {
                    let text = std::fs::read_to_string(tr).unwrap_or_default();
                    for l in text.get(before..).unwrap_or_default().lines().filter(|l| l.contains(r#""event":"start""#))
                    {
                        eprintln!("  {l}");
                    }
                }
            }
            if let Some(tr) = trace {
                procs.push((kind.to_string(), starts_after(tr, before)));
            }
            Ok(ms)
        };
        let mut turn_ms = timed("prompt", false, procs)?;
        let mut calls = vec![];
        for c in 0..CALLS {
            edit(n, c)?;
            calls.push(timed("tool", true, procs)?);
        }
        turn_ms += timed("turn", true, procs)?;
        Ok((turn_ms, calls))
    };
    // a first turn: the first snapshot of a clone reads every file and HEAD's packed tree
    turn(0, None, &mut vec![])?;
    let (mut turn_ms, mut call_ms) = (vec![], vec![]);
    for n in 1..=turns {
        let (t, c) = turn(n, None, &mut vec![])?;
        turn_ms.push(t);
        call_ms.extend(c);
    }
    // the processes of a few more turns, traced (outside the timing: tracing costs a little)
    let trace = tmp.join("trace.json");
    let mut procs = vec![];
    // the first open with the trace's environment is a new one (`Repo::open` keeps what it learns per environment)
    turn(turns + 1, Some(&trace), &mut vec![])?;
    for n in turns + 2..=turns + 1 + turns.min(3) {
        turn(n, Some(&trace), &mut procs)?;
    }
    let most = |kind: &str| procs.iter().filter(|(k, _)| k == kind).map(|(_, p)| *p).max().unwrap_or(0);
    let (tm, tp) = quantiles(&mut turn_ms);
    let (cmed, cp) = quantiles(&mut call_ms);
    let way = if git_reads { "through git (as before)" } else { "in process" };
    println!(
        "journal_bench --cm: {turns} turns of {CALLS} calls in a clone of {}{} ({way}; calls edit {file})",
        src.display(),
        at.map(|a| format!(" at {a}")).unwrap_or_default()
    );
    println!("turn ms (prompt + turn step): median {tm:.1}, p95 {tp:.1}");
    println!("call ms (tool step): median {cmed:.1}, p95 {cp:.1}");
    println!(
        "git processes per step (Repo::open included): prompt {}, tool {}, turn {}",
        most("prompt"),
        most("tool"),
        most("turn")
    );
    // (turn median, turn p95, call median, call p95)
    let (machine, limits) = if cfg!(target_os = "macos") {
        ("macOS", (21.0, 32.6, 59.0, 73.2))
    } else {
        ("Linux", (11.2, 12.5, 12.6, 13.8))
    };
    let within = tm <= limits.0 && tp <= limits.1 && cmed <= limits.2 && cp <= limits.3;
    println!(
        "limits on {machine}: turn <= {:.1}/{:.1} ms, call <= {:.1}/{:.1} ms (median/p95): {}",
        limits.0,
        limits.1,
        limits.2,
        limits.3,
        if within { "within" } else { "OVER" }
    );
    if after_checkout {
        after_checkout_rounds(dir, &files, turns + 2 + turns.min(3), &edit)?;
    }
    Ok(())
}

/// `--after-checkout`: 10 rounds of every tracked file (`files`, `git ls-files`) rewritten (removed, then
/// `git checkout-index -f -a`: it skips a file whose stat data matches the index), then 3 CM turns, the snapshot
/// steps timed and their file reads counted. Turn numbers start at `first`. The rounds run twice: first with a pause
/// after the checkout past the snapshot's `recent` margin (in CM an agent starts and a model answers before the
/// first step), then with no pause (the files a step read within the margin are smudged, and the next step of the
/// same exclusion set reads them again: a separate line).
fn after_checkout_rounds(
    dir: &Path,
    files: &str,
    first: usize,
    edit: &dyn Fn(usize, usize) -> Result<(), String>,
) -> Result<(), String> {
    const ROUNDS: usize = 10;
    let mut n = first;
    // the margin of `snapshot::recent`: 20 ms where times have nanoseconds, else 2 s; a little more to be sure
    let fine = files.lines().any(|f| {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(dir.join(f)).is_ok_and(|m| m.mtime_nsec() != 0)
    });
    let pause = Duration::from_millis(if fine { 30 } else { 2100 });
    for wait in [Some(pause), None] {
        let (mut first_ms, mut later_ms, mut later_reads) = (vec![], vec![], 0u64);
        for _ in 0..ROUNDS {
            let (f, l, r) = after_checkout_round(dir, files, &mut n, wait, edit)?;
            first_ms.extend(f);
            later_ms.extend(l);
            later_reads = later_reads.max(r);
        }
        let (fm, fp) = quantiles(&mut first_ms);
        let (lm, lp) = quantiles(&mut later_ms);
        // the line with the pause starts with `after checkout:`, the one without starts otherwise
        let (head, tail) = match wait {
            Some(p) => ("after checkout".to_string(), format!(" ({} ms pause first)", p.as_millis())),
            None => {
                ("no pause after checkout".to_string(), " (files read within the recent margin are read again)".into())
            }
        };
        println!(
            "{head}: first step ms {fm:.1}/{fp:.1}, later steps ms {lm:.1}/{lp:.1}, files read per later step max {later_reads}{tail}"
        );
    }
    Ok(())
}

/// One round of [`after_checkout_rounds`]: (first steps ms, later steps ms, the most files a later step read).
fn after_checkout_round(
    dir: &Path,
    files: &str,
    n: &mut usize,
    wait: Option<Duration>,
    edit: &dyn Fn(usize, usize) -> Result<(), String>,
) -> Result<(Vec<f64>, Vec<f64>, u64), String> {
    const TURNS: usize = 3;
    const CALLS: usize = 2;
    let (mut first_ms, mut later_ms, mut later_reads) = (vec![], vec![], 0u64);
    for f in files.lines() {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let out = Command::new("git")
        .current_dir(dir)
        .args(["checkout-index", "-f", "-a"])
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git checkout-index: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if let Some(p) = wait {
        std::thread::sleep(p);
    }
    // the first snapshot step of each exclusion set (`tool`, `turn`) after the checkout
    let mut seen: Vec<&str> = vec![];
    let mut snap = |kind: &'static str, n: usize| -> Result<(), String> {
        let before = snapshot_reads().0;
        let t = Instant::now();
        cm_step(dir, None, kind, n, true)?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let read = snapshot_reads().0 - before;
        if std::env::var_os("JOURNAL_BENCH_VERBOSE").is_some() {
            let w = if wait.is_some() { "" } else { ", no pause" };
            eprintln!("after checkout{w} {kind} {n}: {ms:.1} ms, {read} files read");
        }
        if seen.contains(&kind) {
            later_ms.push(ms);
            later_reads = later_reads.max(read);
        } else {
            seen.push(kind);
            first_ms.push(ms);
        }
        Ok(())
    };
    for _ in 0..TURNS {
        cm_step(dir, None, "prompt", *n, false)?;
        for c in 0..CALLS {
            edit(*n, c)?;
            snap("tool", *n)?;
        }
        snap("turn", *n)?;
        *n += 1;
    }
    Ok((first_ms, later_ms, later_reads))
}

fn run(src: &Path, tmp: &Path, dir: &Path, turns: usize, git_reads: bool, at: Option<&str>) -> Result<(), String> {
    let files = clone(src, tmp, dir, at)?;
    let file = ["README.md", "README"]
        .into_iter()
        .find(|f| files.lines().any(|l| l == *f))
        .or_else(|| files.lines().next())
        .ok_or("the repository has no files")?
        .to_string();
    let path = dir.join(&file);
    let original = std::fs::read(&path).map_err(|e| e.to_string())?;
    force_git_reads(git_reads);

    // a turn; with a trace, returns how long the trace was after `Repo::open`
    let turn = |n: usize, trace: Option<&Path>| -> Result<usize, String> {
        let repo = Repo::open(dir, opts(trace)).map_err(|e| e.to_string())?;
        let opened = trace.map_or(0, trace_len);
        let mut text = original.clone();
        text.extend_from_slice(format!("\nturn {n}\n").as_bytes());
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        for snapshot in [true, false] {
            let step = Step {
                session: "bench".into(),
                kind: if snapshot { "tool" } else { "message" }.into(),
                summary: format!("turn {n}"),
                data: json!({ "turn": n }),
                worktree: snapshot.then(|| dir.to_path_buf()),
                ..Step::default()
            };
            repo.journal_record(step).map_err(|e| e.to_string())?;
        }
        Ok(opened)
    };

    // one turn first: the first step in a worktree lists its tracked `snapshot_ignore` folders and reads HEAD's tree
    turn(0, None)?;
    let mut ms = vec![];
    for n in 1..=turns {
        let t = Instant::now();
        turn(n, None)?;
        ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    // the processes of a few more turns, traced (outside the timing: tracing costs a little)
    let trace = tmp.join("trace.json");
    let counted = turns.min(5);
    let mut per_turn = vec![];
    for n in turns + 1..=turns + counted {
        let before = trace_len(&trace);
        let opened = turn(n, Some(&trace))?;
        let text = std::fs::read_to_string(&trace).unwrap_or_default();
        let starts = |t: &str| t.lines().filter(|l| l.contains(r#""event":"start""#)).count();
        per_turn.push((starts(&text[before..]), starts(&text[opened..])));
    }
    ms.sort_by(f64::total_cmp);
    let pick = |q: f64| ms[((ms.len() as f64 * q).ceil() as usize).clamp(1, ms.len()) - 1];
    let path_name = if git_reads { "git reads (as before)" } else { "file reads" };
    println!("journal_bench: {} turns in a clone of {} ({path_name}; edits {file})", turns, src.display());
    println!("turn ms: median {:.1}, p95 {:.1}", pick(0.5), pick(0.95));
    let (all, steps) = per_turn[per_turn.len() / 2];
    println!("git processes per turn: {all} ({} for Repo::open, {steps} for the two steps)", all - steps);
    Ok(())
}

//! What a journal turn costs in a clone of a real repository: `Repo::open`, a tracked file edited, a step with a
//! snapshot, a step without one (the turn of `tests/journal_turn_cost.rs`). Prints the median and p95 turn time
//! and the git processes per turn.
//!
//! `cargo run --release -p spruce-vcs-core --example journal_bench -- <repo> [--turns N] [--git-reads]`
//!
//! The clone is made in a temporary folder (`git clone --no-local`, so its objects are packed as in a real clone)
//! and removed at the end. `--git-reads` reads the journal tip, HEAD and the tracked `snapshot_ignore` folders with
//! git, as spruce did before it read them from the files.

use serde_json::json;
use spruce_vcs_core::journal::force_git_reads;
use spruce_vcs_core::{Identity, Main, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut repo, mut turns, mut git_reads) = (None, 50usize, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--turns" => turns = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).unwrap_or_else(|| usage()),
            "--git-reads" => git_reads = true,
            "-h" | "--help" => usage(),
            _ if repo.is_none() && !a.starts_with('-') => repo = Some(PathBuf::from(a)),
            _ => usage(),
        }
    }
    let Some(src) = repo else { usage() };
    let src = src.canonicalize().unwrap_or_else(|e| fail(&format!("{}: {e}", src.display())));
    let tmp = std::env::temp_dir().join(format!("spruce-journal-bench-{}", std::process::id()));
    let dir = tmp.join("clone");
    let res = run(&src, &tmp, &dir, turns, git_reads);
    let _ = std::fs::remove_dir_all(&tmp);
    if let Err(e) = res {
        fail(&e);
    }
}

fn usage() -> ! {
    eprintln!("usage: journal_bench <repo> [--turns N] [--git-reads]");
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

fn run(src: &Path, tmp: &Path, dir: &Path, turns: usize, git_reads: bool) -> Result<(), String> {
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
    let files = Command::new("git").current_dir(dir).args(["ls-files"]).output().map_err(|e| e.to_string())?;
    let files = String::from_utf8_lossy(&files.stdout).to_string();
    let file = ["README.md", "README"]
        .into_iter()
        .find(|f| files.lines().any(|l| l == *f))
        .or_else(|| files.lines().next())
        .ok_or("the repository has no files")?
        .to_string();
    let path = dir.join(&file);
    let original = std::fs::read(&path).map_err(|e| e.to_string())?;
    force_git_reads(git_reads);

    let trace_len = |t: &Path| std::fs::read_to_string(t).map(|t| t.len()).unwrap_or(0);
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

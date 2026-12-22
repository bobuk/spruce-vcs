//! What safe mode costs: a commit, a repeated agent snapshot and the check of a history before it is published, each with
//! safe mode off, on with an empty cache (cold) and on with the checks of the time before (warm).
//!
//! ```sh
//! cargo run --release -p spruce-vcs --example safe_bench                 # the numbers
//! cargo run -p spruce-vcs --example safe_bench -- --smoke                # small and quick: is every number there?
//! ```
//!
//! Options: `--files N`, `--commits N` (of the published branch), `--rounds N`, `--json`.
//!
//! The repository is made up by a fixed generator, so every run and every mode has the same bytes: N source files of
//! about 4 KB and one of 1 MB, a task branch with a history of small commits, a local bare remote. Each mode works on
//! its own copy, and the modes take turns round by round, so that a busy moment of the machine hits all of them. Each
//! measured step opens the repository anew, as a command or a hook does.
//!
//! - `commit`: 5 files changed, `spruce commit`.
//! - `snapshot`: one file changed, a journal step with a snapshot of the worktree.
//! - `history`: the branch pushed under a new name: in safe mode every commit that main does not have is walked first.
//!
//! `bytes` is what went through the detectors, `reused` the checks answered by earlier ones; medians of the rounds.

use serde_json::{Value, json};
use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::ops::{branch, setup, work};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::{Error, Identity, Options, Repo, Step};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

type Res<T> = Result<T, String>;

const MODES: [&str; 3] = ["off", "cold", "warm"];
const OPS: [&str; 3] = ["commit", "snapshot", "history"];

struct Size {
    files: usize,
    commits: usize,
    rounds: usize,
}

/// One measured step.
#[derive(Clone, Copy)]
struct Sample {
    ms: f64,
    bytes: u64,
    reused: u64,
}

struct Row {
    op: &'static str,
    mode: &'static str,
    rounds: usize,
    median: f64,
    p95: f64,
    bytes: u64,
    reused: u64,
}

fn main() {
    let mut size = Size { files: 2000, commits: 300, rounds: 30 };
    let (mut smoke, mut as_json) = (false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut number = || args.next().and_then(|n| n.parse().ok()).filter(|n| *n > 0).unwrap_or_else(|| usage());
        match a.as_str() {
            "--smoke" => {
                smoke = true;
                size = Size { files: 30, commits: 8, rounds: 3 };
            }
            "--json" => as_json = true,
            "--files" => size.files = number(),
            "--commits" => size.commits = number(),
            "--rounds" => size.rounds = number(),
            _ => usage(),
        }
    }
    let done = measure(&size).and_then(|rows| {
        if as_json {
            println!("{}", to_json(&size, &rows));
        } else {
            print!("{}", table(&size, &rows));
        }
        check(&rows, size.rounds)
    });
    match done {
        Ok(()) if smoke => eprintln!("smoke: {} rows, every number is there", OPS.len() * MODES.len()),
        Ok(()) => {}
        Err(e) => {
            eprintln!("safe_bench: {e}");
            std::process::exit(1);
        }
    }
}

fn usage() -> ! {
    eprintln!("usage: safe_bench [--smoke] [--json] [--files N] [--commits N] [--rounds N]");
    std::process::exit(2)
}

// ---- the repository ---------------------------------------------------------------------------------------------

/// Numbers that are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self, below: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % below
    }

    /// About `len` bytes that read like code.
    fn source(&mut self, len: usize) -> String {
        const WORDS: [&str; 16] = [
            "buffer", "index", "value", "result", "count", "offset", "parse", "render", "column", "reader", "entry",
            "status", "handler", "version", "branch", "worker",
        ];
        let mut out = String::with_capacity(len + 80);
        while out.len() < len {
            let mut word = || WORDS[self.next(16) as usize];
            let (a, b, c) = (word(), word(), word());
            let n = self.next(10_000);
            let _ = match n % 4 {
                0 => writeln!(out, "fn {a}_{b}({c}: usize) -> usize {{ {c} + {n} }}"),
                1 => writeln!(out, "    let {a} = {b}.{c}({n});"),
                2 => writeln!(out, "    // {a} {b} of the {c}, see {n}"),
                _ => writeln!(out, "    assert_eq!({a}, \"{b} {c}\");"),
            };
        }
        out
    }
}

fn name(i: usize) -> String {
    format!("src/m{:02}/file{i:04}.rs", i % 40)
}

fn isolated() -> Vec<(String, String)> {
    let set = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", "false"),
        // no background repack in the middle of a round
        ("GIT_CONFIG_KEY_1", "gc.auto"),
        ("GIT_CONFIG_VALUE_1", "0"),
    ];
    set.map(|(k, v)| (k.to_string(), v.to_string())).to_vec()
}

fn options(safe: bool) -> Options {
    let who = Identity { name: "Bench".into(), email: "bench@example.com".into(), signing_key: None };
    let o = Options { identity: Some(who), git_env: isolated(), ..Options::default() };
    if safe { o.safe() } else { o }
}

fn git(dir: &Path, args: &[&str], stdin: &[u8]) -> Res<String> {
    use std::io::Write;
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    child.stdin.take().expect("piped").write_all(stdin).map_err(|e| format!("git {}: {e}", args[0]))?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn write(path: &Path, text: &str) -> Res<()> {
    std::fs::create_dir_all(path.parent().expect("a folder")).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn said(what: &str) -> impl Fn(Error) -> String {
    let what = what.to_string();
    move |e| format!("{what}: {}", e.message)
}

/// The repository every mode gets a copy of: `<at>/work` and its remote `<at>/remote.git`.
fn fixture(at: &Path, size: &Size) -> Res<()> {
    let (dir, mut n) = (at.join("work"), Numbers(42));
    for i in 0..size.files {
        write(&dir.join(name(i)), &n.source(4000))?;
    }
    write(&dir.join("data/table.txt"), &n.source(1_000_000))?;
    setup::init(dir.clone(), None, Some(at.join("remote.git")), DEFAULT_CONFIG, options(false))
        .map_err(said("init"))?;
    let repo = Repo::open(&dir, options(false)).map_err(said("open"))?;
    branch::start(&repo, vec!["Bench".into()], Some("t1".into()), false, None).map_err(said("start"))?;
    // the history of the branch: two files a commit
    let mut stream = String::new();
    for c in 0..size.commits {
        let who = format!("Bench <bench@example.com> {} +0000", 1_700_000_000 + c);
        let msg = format!("Step {c}\n");
        let _ = write!(stream, "commit refs/heads/t1\ncommitter {who}\ndata {}\n{msg}", msg.len());
        if c == 0 {
            stream.push_str("from refs/heads/t1^0\n");
        }
        for f in 0..2 {
            let text = n.source(3000);
            let _ = write!(stream, "M 100644 inline {}\ndata {}\n{text}\n", name((c * 2 + f) % size.files), text.len());
        }
    }
    git(&dir, &["fast-import", "--quiet"], stream.as_bytes())?;
    git(&dir, &["reset", "-q", "--hard"], b"")?;
    Ok(())
}

/// A mode's own copy.
fn copy(from: &Path, to: &Path) -> Res<PathBuf> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let ok = Command::new("cp").arg("-Rp").arg(from.join(".")).arg(to).status().is_ok_and(|s| s.success());
    if !ok {
        return Err("cannot copy the repository".into());
    }
    let dir = to.join("work");
    git(&dir, &["remote", "set-url", "origin", &to.join("remote.git").to_string_lossy()], b"")?;
    git(&dir, &["update-index", "-q", "--refresh"], b"")?;
    Ok(dir)
}

// ---- the measuring ----------------------------------------------------------------------------------------------

/// One step of `op` in round `round`: the same change in every mode.
fn step(dir: &Path, op: &str, mode: &str, round: usize, files: usize) -> Res<Sample> {
    let mut n = Numbers(1000 + round as u64);
    let changed = match op {
        "commit" => 5,
        "snapshot" => 1,
        _ => 0,
    };
    for i in 0..changed {
        write(&dir.join(name((round * 7 + i * 3) % files)), &format!("// {op} {round}\n{}", n.source(4000)))?;
    }
    if mode == "cold" {
        let cache = dir.join(".git/spruce/safe");
        if cache.exists() {
            std::fs::remove_dir_all(&cache).map_err(|e| format!("the cache: {e}"))?;
        }
    }
    let start = Instant::now();
    let repo = Repo::open(dir, options(mode != "off")).map_err(said("open"))?;
    match op {
        "commit" => {
            work::commit_in(&repo, &[], false).map_err(said(op))?.ok_or("nothing to commit")?;
        }
        "snapshot" => {
            let s = Step {
                session: "bench".into(),
                kind: "tool".into(),
                summary: format!("step {round}"),
                data: json!({ "n": round }),
                worktree: Some(dir.to_path_buf()),
                ..Step::default()
            };
            repo.journal_record(s).map_err(said(op))?;
        }
        _ => {
            let up =
                RefUpdate { src: Some("refs/heads/t1".into()), dst: format!("refs/heads/copy-{round}"), expect: None };
            repo.push(&[up]).map_err(said(op))?;
        }
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let stats = repo.safe_stats();
    Ok(Sample { ms, bytes: stats.bytes_inspected, reused: stats.checks_reused })
}

fn measure(size: &Size) -> Res<Vec<Row>> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let root = tmp.path().canonicalize().map_err(|e| e.to_string())?;
    let made = root.join("made");
    fixture(&made, size)?;
    let dirs = MODES.iter().map(|m| copy(&made, &root.join(m))).collect::<Res<Vec<_>>>()?;
    let mut rows = vec![];
    // the history first: the commits measured later would make it longer
    for op in ["history", "commit", "snapshot"] {
        let mut samples = [const { vec![] }; MODES.len()];
        // round 0 is not counted: it fills the caches of the system and of the warm mode
        for round in 0..=size.rounds {
            for i in 0..MODES.len() {
                let m = (i + round) % MODES.len();
                let s = step(&dirs[m], op, MODES[m], round, size.files)?;
                if round > 0 {
                    samples[m].push(s);
                }
            }
        }
        rows.extend(samples.iter().zip(MODES).map(|(s, mode)| row(op, mode, s)));
        // the modes do the same work
        let trees = dirs.iter().map(|d| git(d, &["rev-parse", "HEAD^{tree}"], b"")).collect::<Res<Vec<_>>>()?;
        if trees.iter().any(|t| *t != trees[0]) {
            return Err(format!("{op}: the modes stored different files"));
        }
    }
    rows.sort_by_key(|r| OPS.iter().position(|o| *o == r.op));
    Ok(rows)
}

fn row(op: &'static str, mode: &'static str, samples: &[Sample]) -> Row {
    fn at<T: Copy>(sorted: &[T], q: f64) -> T {
        sorted[((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len()) - 1]
    }
    let mut ms: Vec<f64> = samples.iter().map(|s| s.ms).collect();
    ms.sort_by(f64::total_cmp);
    let middle = |f: fn(&Sample) -> u64| {
        let mut all: Vec<u64> = samples.iter().map(f).collect();
        all.sort_unstable();
        at(&all, 0.5)
    };
    Row {
        op,
        mode,
        rounds: samples.len(),
        median: at(&ms, 0.5),
        p95: at(&ms, 0.95),
        bytes: middle(|s| s.bytes),
        reused: middle(|s| s.reused),
    }
}

/// Every operation in every mode, with counters that say the modes were what they are called.
fn check(rows: &[Row], rounds: usize) -> Res<()> {
    let want = OPS.iter().flat_map(|o| MODES.iter().map(move |m| (*o, *m)));
    if !rows.iter().map(|r| (r.op, r.mode)).eq(want) {
        return Err("a row is missing".into());
    }
    for r in rows {
        let bad = |why: &str| Err(format!("{} {}: {why}", r.op, r.mode));
        if r.rounds != rounds || r.median <= 0.0 || r.p95 < r.median {
            return bad("the times make no sense");
        }
        match r.mode {
            "off" if (r.bytes, r.reused) != (0, 0) => return bad("something was inspected with safe mode off"),
            "cold" if r.bytes == 0 => return bad("nothing was inspected"),
            "warm" if r.reused == 0 => return bad("no check was reused"),
            _ => {}
        }
    }
    for three in rows.chunks(MODES.len()) {
        if three[2].bytes >= three[1].bytes {
            return Err(format!("{}: warm inspected as much as cold", three[0].op));
        }
    }
    Ok(())
}

// ---- the output -------------------------------------------------------------------------------------------------

fn table(size: &Size, rows: &[Row]) -> String {
    let mut out = format!("{} files, {} commits to publish, {} rounds\n\n", size.files + 1, size.commits, size.rounds);
    let _ = writeln!(
        out,
        "{:<9} {:<5} {:>10} {:>10} {:>12} {:>8}",
        "operation", "safe", "median ms", "p95 ms", "bytes", "reused"
    );
    for r in rows {
        let _ = writeln!(
            out,
            "{:<9} {:<5} {:>10.1} {:>10.1} {:>12} {:>8}",
            r.op, r.mode, r.median, r.p95, r.bytes, r.reused
        );
    }
    out
}

fn to_json(size: &Size, rows: &[Row]) -> Value {
    let rows: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({ "operation": r.op, "safe": r.mode, "rounds": r.rounds, "median_ms": r.median, "p95_ms": r.p95,
                    "bytes_inspected": r.bytes, "checks_reused": r.reused })
        })
        .collect();
    json!({ "files": size.files + 1, "commits": size.commits, "rounds": size.rounds, "rows": rows })
}

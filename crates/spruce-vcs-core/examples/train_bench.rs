//! The calls CM's merge train makes, timed: `branch_adopt` x3, `branch_ready` x3, a Batch merge through
//! `git merge-tree` with spruce's merge driver, `Repo::update_local` of main, `branch_merged` x3, `verify`.
//! Each run works in a fresh throwaway repository under the system temp directory: a clone whose main is local
//! (as CM opens it) and a bare remote at a local path; one of the three branches conflicts with another in a Rust
//! file that the structural merge resolves.
//!
//! Prints the median and p95 of the whole chain and of each step, and per step the git processes, fetches and
//! pushes, counted in one more run from `GIT_TRACE2_EVENT` (passed through `Options.git_env`).
//!
//! `cargo run --release -p spruce-vcs-core --example train_bench [-- --runs N]`
//!
//! `--cm-row`: the CM bench row "train batch" instead (see `cm_row/mod.rs`): the order of calls CM's train makes in
//! spruce mode with no remote (three enqueues, two folds, the Batch, main moved, the records marked merged), and the
//! same chain on plain git. Prints the median and p95 of both chains and their difference (spruce's overhead), and
//! per step the times and the git and spruce processes, counted from `GIT_TRACE2_EVENT`.
//!
//! The merge driver is the `spruce` binary: `$SPRUCE_BIN`, else the one in this build's target directory (built
//! with `cargo build -p spruce-vcs` of the same profile first when run through cargo).

use spruce_vcs_core::meta;
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::{Adopt, Identity, JournalPush, Main, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[path = "cm_row/mod.rs"]
mod cm_row;

const BRANCHES: [&str; 3] = ["cm/alpha-01", "cm/beta-01", "cm/gamma-01"];
const STEPS: [&str; 6] = ["adopt x3", "ready x3", "merge-tree x3", "update_local", "merged x3", "verify"];

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Git config of the machine is not read; fixed dates keep the runs alike.
fn isolated() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_AUTHOR_NAME".into(), "Bench".into()),
        ("GIT_AUTHOR_EMAIL".into(), "bench@example.com".into()),
        ("GIT_COMMITTER_NAME".into(), "Bench".into()),
        ("GIT_COMMITTER_EMAIL".into(), "bench@example.com".into()),
    ]
}

/// The options CM opens a clone with: its own identity, main local, journal metadata pushed.
fn options(extra: &[(String, String)]) -> Options {
    let mut env = isolated();
    env.extend(extra.iter().cloned());
    Options {
        identity: Some(Identity { name: "CM".into(), email: "cm@example.com".into(), signing_key: None }),
        git_env: env,
        journal_push: Some(JournalPush::Metadata),
        main: Some(Main::Local("main".into())),
        cwd: None,
        agent: None,
        local_records: false,
    }
}

fn git(dir: &Path, args: &[&str], env: &[(String, String)]) -> Res<String> {
    let out = Command::new("git").current_dir(dir).args(args).envs(isolated()).envs(env.iter().cloned()).output()?;
    if !out.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

const LIB: &str = "pub fn base() -> u32 {\n    1\n}\n";

/// A bare remote and a clone with main and three unpublished branches; alpha and beta both append a function to
/// `src/lib.rs` (a line conflict the structural merge resolves), gamma changes another file.
fn setup(dir: &Path) -> Res<PathBuf> {
    let remote = dir.join("remote.git");
    let work = dir.join("work");
    std::fs::create_dir_all(&remote)?;
    std::fs::create_dir_all(work.join("src"))?;
    git(&remote, &["init", "-q", "--bare", "-b", "main"], &[])?;
    git(&work, &["init", "-q", "-b", "main"], &[])?;
    std::fs::write(work.join(".gitattributes"), "*.rs merge=spruce-code\n")?;
    std::fs::write(work.join("src/lib.rs"), LIB)?;
    std::fs::write(work.join("README.md"), "bench\n")?;
    git(&work, &["add", "-A"], &[])?;
    git(&work, &["commit", "-q", "-m", "start"], &[])?;
    git(&work, &["remote", "add", "origin", &remote.to_string_lossy()], &[])?;
    git(&work, &["push", "-q", "origin", "main"], &[])?;
    let changes: [(&str, &str); 3] = [
        ("src/lib.rs", "pub fn alpha() -> u32 {\n    2\n}\n"),
        ("src/lib.rs", "pub fn beta() -> u32 {\n    3\n}\n"),
        ("README.md", "gamma\n"),
    ];
    for (b, (file, add)) in BRANCHES.iter().zip(changes) {
        git(&work, &["switch", "-q", "-c", b, "main"], &[])?;
        let p = work.join(file);
        let mut text = std::fs::read_to_string(&p)?;
        text.push_str(add);
        std::fs::write(&p, text)?;
        git(&work, &["commit", "-q", "-am", &format!("work on {b}")], &[])?;
    }
    git(&work, &["switch", "-q", "--detach", "main"], &[])?;
    Ok(work)
}

/// The `spruce` binary the merge driver runs.
fn spruce_bin() -> Res<PathBuf> {
    if let Some(b) = std::env::var_os("SPRUCE_BIN") {
        return Ok(PathBuf::from(b));
    }
    // target/<profile>/examples/train_bench → target/<profile>/spruce
    let exe = std::env::current_exe()?;
    let profile_dir = exe.parent().and_then(Path::parent).ok_or("no target directory")?.to_path_buf();
    if let Some(cargo) = std::env::var_os("CARGO") {
        let mut c = Command::new(cargo);
        c.args(["build", "-q", "-p", "spruce-vcs"]);
        if !cfg!(debug_assertions) {
            c.arg("--release");
        }
        if !c.status()?.success() {
            return Err("cargo build -p spruce-vcs failed".into());
        }
    }
    let bin = profile_dir.join("spruce");
    if !bin.exists() {
        return Err(format!("no {}: build it (cargo build -p spruce-vcs) or set SPRUCE_BIN", bin.display()).into());
    }
    Ok(bin)
}

/// One chain; returns the time of each step and, with `trace` (a directory given to git as `GIT_TRACE2_EVENT`:
/// one file per process), the git processes of each step.
fn chain(work: &Path, bin: &Path, trace: Option<&Path>) -> Res<(Vec<Duration>, Vec<Counts>)> {
    let extra: Vec<(String, String)> =
        trace.iter().map(|t| ("GIT_TRACE2_EVENT".to_string(), t.to_string_lossy().into_owned())).collect();
    if let Some(t) = trace {
        std::fs::create_dir_all(t)?; // before git runs: a path that is not a directory becomes one trace file
    }
    let repo = Repo::open(work, options(&extra))?;
    let (mut times, mut counted) = (vec![], vec![]);
    let mut step = |f: &mut dyn FnMut() -> Res<()>| -> Res<()> {
        if let Some(t) = trace {
            for e in std::fs::read_dir(t)? {
                std::fs::remove_file(e?.path())?;
            }
        }
        let start = Instant::now();
        f().map_err(|e| format!("{}: {e}", STEPS[times.len()]))?;
        times.push(start.elapsed());
        if let Some(t) = trace {
            counted.push(counts(t)?);
        }
        Ok(())
    };
    step(&mut || {
        for b in BRANCHES {
            let a = Adopt {
                name: b.into(),
                base: None,
                description: format!("Land {b}"),
                external_id: Some(b.replace("cm/", "")),
                push: true,
                parent: None,
            };
            repo.branch_adopt(a)?;
        }
        Ok(())
    })?;
    let heads: Vec<String> = BRANCHES.iter().map(|b| repo.local_head(b).expect("branch")).collect();
    step(&mut || {
        for (b, h) in BRANCHES.iter().zip(&heads) {
            repo.branch_ready(b, Some(h), None)?;
        }
        Ok(())
    })?;
    let old_main = repo.main_head().expect("main");
    let mut landed: Vec<String> = vec![];
    // the train's Batch: each branch merged onto the previous result in memory, a commit with the trailers
    step(&mut || {
        let driver = format!("merge.spruce-code.driver='{}' merge-driver code %O %A %B %P", bin.display());
        let attrs = format!("attr.tree={old_main}");
        let mut tip = old_main.clone();
        for (b, h) in BRANCHES.iter().zip(&heads) {
            let mut env = extra.clone();
            env.push(("SPRUCE_MERGE_OURS".into(), tip.clone()));
            env.push(("SPRUCE_MERGE_THEIRS".into(), h.clone()));
            let args = ["-c", &driver, "-c", &attrs, "merge-tree", "--write-tree", "--name-only", "--no-messages"];
            let mut args: Vec<&str> = args.to_vec();
            args.extend([tip.as_str(), h.as_str()]);
            let out = git(work, &args, &env)?;
            let tree = out.lines().next().unwrap_or_default().to_string();
            let msg = format!("Land {b}\n\n{}", meta::trailers(&repo.branch(b)?));
            let c = git(work, &["commit-tree", &tree, "-p", &tip, "-p", h, "-m", &msg], &env)?;
            landed.push(c.clone());
            tip = c;
        }
        Ok(())
    })?;
    let new_main = landed.last().cloned().expect("landed");
    step(&mut || {
        let up =
            RefUpdate { src: Some(new_main.clone()), dst: "refs/heads/main".into(), expect: Some(old_main.clone()) };
        Ok(repo.update_local(&[up])?)
    })?;
    step(&mut || {
        for (b, c) in BRANCHES.iter().zip(&landed) {
            repo.branch_merged(b, c, Some("CM <cm@example.com>".into()))?;
        }
        Ok(())
    })?;
    step(&mut || {
        let r = repo.verify()?;
        let bad: usize = r.checked.iter().map(|c| c.violations.len()).sum();
        if bad > 0 {
            return Err(format!("verify found {bad} violation(s)").into());
        }
        Ok(())
    })?;
    // the structural merge resolved the conflict
    let lib = git(work, &["show", &format!("{new_main}:src/lib.rs")], &[])?;
    if lib.contains("<<<<<<<") || !lib.contains("fn alpha") || !lib.contains("fn beta") {
        return Err(format!("the structural merge did not resolve src/lib.rs:\n{lib}").into());
    }
    Ok((times, counted))
}

/// Git processes of a traced step: started by the step itself, with their children, fetches, pushes; and the
/// commands the step started (start time, argv, seconds), in order.
#[derive(Default, Clone)]
struct Counts {
    git: usize,
    all: usize,
    fetch: usize,
    push: usize,
    cmds: Vec<(String, String, f64)>,
}

fn counts(trace: &Path) -> Res<Counts> {
    let mut c = Counts::default();
    for e in std::fs::read_dir(trace)? {
        let (mut argv, mut time, mut took) = (String::new(), String::new(), 0.0);
        let mut top = false;
        for line in std::fs::read_to_string(e?.path())?.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            // a sid of a process git started holds its parent's sid and a '/'
            let sid = v["sid"].as_str().unwrap_or_default();
            match v["event"].as_str() {
                Some("version") => {
                    c.all += 1;
                    top = !sid.contains('/');
                    c.git += usize::from(top);
                }
                Some("start") if top => {
                    let words: Vec<&str> =
                        v["argv"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect();
                    argv = words.join(" ");
                    time = v["time"].as_str().unwrap_or_default().to_string();
                }
                Some("exit") if top => took = v["t_abs"].as_f64().unwrap_or_default(),
                Some("cmd_name") if top => match v["name"].as_str() {
                    Some("fetch") => c.fetch += 1,
                    Some("push") => c.push += 1,
                    _ => {}
                },
                _ => {}
            }
        }
        if top {
            c.cmds.push((time, argv, took));
        }
    }
    c.cmds.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(c)
}

fn tempdir(tag: &str) -> Res<PathBuf> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("spruce-train-bench-{}-{tag}-{n}", std::process::id()));
    if d.exists() {
        std::fs::remove_dir_all(&d)?;
    }
    std::fs::create_dir_all(&d)?;
    Ok(d.canonicalize()?)
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn ms(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64() * 1000.0)
}

fn main() -> Res<()> {
    let (mut runs, mut verbose, mut row) = (20usize, false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--runs" => runs = args.next().and_then(|n| n.parse().ok()).filter(|n| *n > 0).ok_or("--runs N")?,
            "--verbose" | "-v" => verbose = true,
            "--cm-row" => row = true,
            _ => {
                return Err(
                    format!("unknown argument {a}; usage: train_bench [--cm-row] [--runs N] [--verbose]").into()
                );
            }
        }
    }
    let bin = spruce_bin()?;
    if row {
        return cm_row_bench(&bin, runs, verbose);
    }
    let git_version = git(Path::new("."), &["--version"], &[])?;
    println!("train_bench: {runs} runs, merge driver {}, {git_version}", bin.display());
    // one untimed run first (warm caches), then the timed ones, then one traced for the counts
    let mut per_step: Vec<Vec<Duration>> = vec![vec![]; STEPS.len()];
    let mut whole: Vec<Duration> = vec![];
    for n in 0..=runs {
        let dir = tempdir("run")?;
        let work = setup(&dir).map_err(|e| format!("setup: {e}"))?;
        let res = chain(&work, &bin, None);
        std::fs::remove_dir_all(&dir)?;
        let (times, _) = res?;
        if n == 0 {
            continue;
        }
        whole.push(times.iter().sum());
        for (i, t) in times.into_iter().enumerate() {
            per_step[i].push(t);
        }
    }
    let dir = tempdir("traced")?;
    let work = setup(&dir).map_err(|e| format!("setup: {e}"))?;
    let trace = dir.join("trace2");
    let res = chain(&work, &bin, Some(&trace));
    std::fs::remove_dir_all(&dir)?;
    let (_, counted) = res?;

    println!("{:<14} {:>9} {:>9} {:>6} {:>6} {:>6} {:>6}", "step", "median", "p95", "git", "all", "fetch", "push");
    let mut total = Counts::default();
    for (i, name) in STEPS.iter().enumerate() {
        let mut t = per_step[i].clone();
        t.sort();
        let c = &counted[i];
        total.git += c.git;
        total.all += c.all;
        total.fetch += c.fetch;
        total.push += c.push;
        println!(
            "{name:<14} {:>9} {:>9} {:>6} {:>6} {:>6} {:>6}",
            ms(percentile(&t, 0.5)),
            ms(percentile(&t, 0.95)),
            c.git,
            c.all,
            c.fetch,
            c.push
        );
    }
    whole.sort();
    println!(
        "{:<14} {:>9} {:>9} {:>6} {:>6} {:>6} {:>6}",
        "chain",
        ms(percentile(&whole, 0.5)),
        ms(percentile(&whole, 0.95)),
        total.git,
        total.all,
        total.fetch,
        total.push
    );
    println!("times in ms; git: git processes the step started, all: with their children (and the merge driver's)");
    if verbose {
        for (name, c) in STEPS.iter().zip(&counted) {
            println!("\n{name}: the git commands it started (ms, traced run)");
            for (_, argv, took) in &c.cmds {
                let argv = if argv.chars().count() > 150 {
                    format!("{}…", argv.chars().take(150).collect::<String>())
                } else {
                    argv.clone()
                };
                println!("  {:>6.1}  {argv}", took * 1000.0);
            }
        }
    }
    Ok(())
}

/// `--cm-row`: both chains `runs` times (alternating, each in a fresh repository, after one untimed pair), then
/// one traced run of each for the processes.
fn cm_row_bench(bin: &Path, runs: usize, verbose: bool) -> Res<()> {
    use cm_row::{Kind, STEPS};
    let git_version = git(Path::new("."), &["--version"], &[])?;
    println!("train_bench --cm-row: {runs} runs, merge driver {}, {git_version}", bin.display());
    let run = |kind: Kind, trace: Option<&Path>| -> Res<(Vec<Duration>, Vec<cm_row::Counts>)> {
        let dir = cm_row::tempdir("run")?;
        let w = cm_row::setup(&dir, bin).map_err(|e| format!("setup: {e}"))?;
        let res = match kind {
            Kind::Spruce => cm_row::spruce_chain(&w, trace.map(|_| dir.join("trace2")).as_deref()),
            Kind::Plain => cm_row::plain_chain(&w, trace.map(|_| dir.join("trace2")).as_deref()),
        };
        std::fs::remove_dir_all(&dir)?;
        res
    };
    let kinds = [Kind::Spruce, Kind::Plain];
    let mut per_step: Vec<Vec<Vec<Duration>>> = vec![vec![vec![]; STEPS.len()]; 2];
    let mut whole: Vec<Vec<Duration>> = vec![vec![]; 2];
    for n in 0..=runs {
        for (k, kind) in kinds.iter().enumerate() {
            let (times, _) = run(*kind, None)?;
            if n == 0 {
                continue;
            }
            whole[k].push(times.iter().sum());
            for (i, t) in times.into_iter().enumerate() {
                per_step[k][i].push(t);
            }
        }
    }
    let traced: Vec<Vec<cm_row::Counts>> =
        kinds.iter().map(|k| run(*k, Some(Path::new("trace"))).map(|r| r.1)).collect::<Res<_>>()?;
    let stat = |v: &[Duration]| {
        let mut t = v.to_vec();
        t.sort();
        (percentile(&t, 0.5), percentile(&t, 0.95))
    };
    println!(
        "{:<13} {:>8} {:>8} {:>5} {:>6} | {:>8} {:>8} {:>5} | {:>8}",
        "step", "spruce", "p95", "git", "spruce", "git", "p95", "git", "overhead"
    );
    let (mut gs, mut ss, mut gp) = (0, 0, 0);
    for (i, name) in STEPS.iter().enumerate() {
        let (sm, sp) = stat(&per_step[0][i]);
        let (pm, pp) = stat(&per_step[1][i]);
        let (cs, cp) = (&traced[0][i], &traced[1][i]);
        gs += cs.git;
        ss += cs.spruce;
        gp += cp.git;
        println!(
            "{name:<13} {:>8} {:>8} {:>5} {:>6} | {:>8} {:>8} {:>5} | {:>8}",
            ms(sm),
            ms(sp),
            cs.git,
            cs.spruce,
            ms(pm),
            ms(pp),
            cp.git,
            ms(sm.saturating_sub(pm))
        );
    }
    let (sm, sp) = stat(&whole[0]);
    let (pm, pp) = stat(&whole[1]);
    println!(
        "{:<13} {:>8} {:>8} {:>5} {:>6} | {:>8} {:>8} {:>5} | {:>8}",
        "chain",
        ms(sm),
        ms(sp),
        gs,
        ss,
        ms(pm),
        ms(pp),
        gp,
        ms(sm.saturating_sub(pm))
    );
    println!(
        "spruce overhead (spruce chain - plain git chain): median {} ms, p95 {} ms",
        ms(sm.saturating_sub(pm)),
        ms(sp.saturating_sub(pp))
    );
    println!(
        "times in ms; left: the spruce chain, right: plain git; git: git processes (with those git and the merge \
         drivers started), spruce: merge-driver processes git started"
    );
    if verbose {
        for (kind, counted) in ["spruce", "plain git"].iter().zip(&traced) {
            for (name, c) in STEPS.iter().zip(counted) {
                println!("\n{kind}, {name}: the git commands it started (ms, traced run)");
                for (_, argv, took) in &c.cmds {
                    let argv = if argv.chars().count() > 150 {
                        format!("{}…", argv.chars().take(150).collect::<String>())
                    } else {
                        argv.clone()
                    };
                    println!("  {:>6.1}  {argv}", took * 1000.0);
                }
                let nested: Vec<&String> = c.all_argv.iter().filter(|a| !c.cmds.iter().any(|x| &x.1 == *a)).collect();
                if !nested.is_empty() {
                    println!("  nested: {}", nested.iter().map(|a| a.as_str()).collect::<Vec<_>>().join(" | "));
                }
            }
        }
    }
    Ok(())
}

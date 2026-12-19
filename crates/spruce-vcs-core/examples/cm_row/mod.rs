//! The CM bench row "train batch" (three branches enqueued, then the Batch lands on main, no remote) as the order of
//! spruce calls CM's train makes in spruce mode, and the same chain on plain git. Shared by `train_bench --cm-row`
//! and the test `crates/spruce-vcs/tests/train_row_cost.rs` (included there with `#[path]`).
//!
//! The repository: main with a 624-line Rust file `src/engine.rs` (48 functions) and `src/other.rs`; branches A and B
//! each change one of two neighbouring functions (`step_20`, `step_21`) and add a helper at the same place between
//! them (a line conflict the structural merge resolves), C changes `src/other.rs`. The merges read an attribute tree
//! (`attr.tree`, the base tree with spruce's `.gitattributes` lines, as CM builds it) and run spruce's merge drivers
//! from the repository config; the plain chain has no attributes and no drivers (`-X ours` settles its conflict).
//!
//! The steps of the spruce chain, each as CM opens the repository:
//! - `enqueue x3`: per branch `Repo::open`, the record through `meta::write` + `Repo::update_local`, `Repo::open`,
//!   `branch_ready`, and the gate's `git merge-tree` of the branch on main;
//! - `fold x2`: main+A+B+C folded through `git merge-tree` + `git commit-tree`, twice (the gate and the Luau check);
//! - `batch x3`: per branch `Repo::open`, `branch` + `meta::trailers`, the Ticket's journal sessions
//!   (`journal_history::Reader::sessions`), `git merge --no-ff` in the Batch work copy (a worktree);
//! - `update_local`: main moves to the Batch;
//! - `merged x3`: `git log --first-parent` over the landings, `Repo::open`, `branch_merged` per landing.

#![allow(dead_code)]

use spruce_vcs_core::journal_history::Reader;
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::{Identity, JournalPush, Main, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

pub const STEPS: [&str; 5] = ["enqueue x3", "fold x2", "batch x3", "update_local", "merged x3"];
/// (branch, Ticket) of A, B and C.
pub const BRANCHES: [(&str, &str); 3] =
    [("cm/rowa-01", "rowa#01"), ("cm/rowb-01", "rowb#01"), ("cm/rowc-01", "rowc#01")];
pub const ENGINE: &str = "src/engine.rs";
const FUNCTIONS: usize = 48;

/// Git config of the machine is not read; fixed names keep the runs alike.
pub fn isolated() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "Bench"),
        ("GIT_AUTHOR_EMAIL", "bench@example.com"),
        ("GIT_COMMITTER_NAME", "Bench"),
        ("GIT_COMMITTER_EMAIL", "bench@example.com"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

/// The options CM opens a clone with (`cm_git::spruce::options`): its identity, main local, journal metadata.
pub fn options(extra: &[(String, String)]) -> Options {
    let mut env = isolated();
    env.extend(extra.iter().cloned());
    Options {
        identity: Some(Identity { name: "CM".into(), email: "cm@localhost".into(), signing_key: None }),
        git_env: env,
        journal_push: Some(JournalPush::Metadata),
        main: Some(Main::Local("main".into())),
        cwd: None,
        agent: None,
        local_records: false,
    }
}

/// `git args` in `dir`; its stdout. `ok_codes`: exit codes that are not a failure (besides 0).
pub fn git_codes(dir: &Path, args: &[&str], env: &[(String, String)], ok_codes: &[i32]) -> Res<String> {
    let out = Command::new("git").current_dir(dir).args(args).envs(isolated()).envs(env.iter().cloned()).output()?;
    let code = out.status.code().unwrap_or(-1);
    if code != 0 && !ok_codes.contains(&code) {
        return Err(format!(
            "git {}: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

pub fn git(dir: &Path, args: &[&str], env: &[(String, String)]) -> Res<String> {
    git_codes(dir, args, env, &[])
}

/// One function of the engine file (13 lines with the blank line after it).
fn function(i: usize) -> String {
    format!(
        "/// Step {i} of the engine.\npub fn step_{i}(input: &[u32]) -> u32 {{\n    let mut acc = {i}u32;\n    for (n, v) in \
         input.iter().enumerate() {{\n        if n % 2 == 0 {{\n            acc = acc.wrapping_add(*v);\n        }} else \
         {{\n            acc = acc.wrapping_mul(v | 1);\n        }}\n    }}\n    acc\n}}\n\n"
    )
}

/// The engine file of main: 48 functions, 624 lines.
pub fn engine() -> String {
    (0..FUNCTIONS).map(function).collect()
}

/// The engine file of A (`which` = 'a', a statement in `step_20`) or B ('b', in `step_21`), each with a helper after
/// `step_20`.
pub fn engine_of(which: char) -> String {
    let (body_of, value) = if which == 'a' { (20, 1) } else { (21, 2) };
    let mut out = String::new();
    for i in 0..FUNCTIONS {
        let mut f = function(i);
        if i == body_of {
            let open = f.find("{\n").expect("body") + 2;
            f.insert_str(open, &format!("    let _bench = \"{which}\";\n"));
        }
        out.push_str(&f);
        if i == 20 {
            out.push_str(&format!("pub fn bench_{which}() -> u32 {{\n    {value}\n}}\n\n"));
        }
    }
    out
}

/// A prepared repository: the clone, the Batch work copy, main, the branch heads, the attribute tree.
pub struct World {
    pub dir: PathBuf,
    pub work: PathBuf,
    pub batch: PathBuf,
    pub main: String,
    pub heads: Vec<String>,
    pub attr_tree: String,
    pub bin: PathBuf,
}

/// The repository of one run under `dir`: main, the three branches, spruce's drivers in the config (running `bin`),
/// one journal step per Ticket (its Run's session, as CM records them), a Batch worktree at main.
pub fn setup(dir: &Path, bin: &Path) -> Res<World> {
    let work = dir.join("work");
    std::fs::create_dir_all(work.join("src"))?;
    git(&work, &["init", "-q", "-b", "main"], &[])?;
    std::fs::write(work.join(ENGINE), engine())?;
    std::fs::write(work.join("src/other.rs"), "pub fn other() -> u32 {\n    7\n}\n")?;
    std::fs::write(work.join("README.md"), "row\n")?;
    git(&work, &["add", "-A"], &[])?;
    git(&work, &["commit", "-q", "-m", "start"], &[])?;
    let main = git(&work, &["rev-parse", "HEAD"], &[])?;
    let git_dir = PathBuf::from(git(&work, &["rev-parse", "--absolute-git-dir"], &[])?);
    spruce_vcs_core::lockmerge::configure_git_dir(&git_dir, bin)?;
    // the attribute tree CM's merges read: main's tree with spruce's lines in `.gitattributes`
    let attrs = tempdir_in(dir, "attrs")?;
    spruce_vcs_core::lockmerge::write_attributes(&attrs)?;
    let lines = std::fs::read_to_string(attrs.join(".gitattributes"))?;
    let blob = git_input(&work, &["hash-object", "-w", "--stdin"], lines.as_bytes())?;
    let mut entries = git(&work, &["ls-tree", &format!("{main}^{{tree}}")], &[])?;
    entries.push_str(&format!("\n100644 blob {blob}\t.gitattributes\n"));
    let attr_tree = git_input(&work, &["mktree"], entries.as_bytes())?;
    let edits: [(&str, String); 3] = [
        (ENGINE, engine_of('a')),
        (ENGINE, engine_of('b')),
        ("src/other.rs", "pub fn other() -> u32 {\n    7\n}\n// branch C\n".to_string()),
    ];
    let mut heads = vec![];
    for ((branch, ticket), (file, text)) in BRANCHES.iter().zip(edits) {
        git(&work, &["switch", "-q", "-c", branch, "main"], &[])?;
        std::fs::write(work.join(file), text)?;
        git(&work, &["commit", "-q", "-am", &format!("Work on {ticket}")], &[])?;
        heads.push(git(&work, &["rev-parse", "HEAD"], &[])?);
        let repo = Repo::open(&work, options(&[]))?;
        let step = Step {
            session: format!("{}-run-1", ticket.replace('#', "-")),
            kind: "turn".into(),
            summary: "work".into(),
            ..Step::default()
        };
        repo.journal_record(step)?;
    }
    git(&work, &["switch", "-q", "--detach", "main"], &[])?;
    let batch = dir.join("batch");
    git(&work, &["worktree", "add", "-q", "--detach", &batch.to_string_lossy(), "main"], &[])?;
    Ok(World { dir: dir.to_path_buf(), work, batch, main, heads, attr_tree, bin: bin.to_path_buf() })
}

fn git_input(dir: &Path, args: &[&str], input: &[u8]) -> Res<String> {
    use std::io::Write;
    let mut c = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    c.stdin.take().ok_or("stdin")?.write_all(input)?;
    let out = c.wait_with_output()?;
    if !out.status.success() {
        return Err(format!("git {}", args.join(" ")).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn tempdir_in(dir: &Path, name: &str) -> Res<PathBuf> {
    let d = dir.join(name);
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// The two sides for the lock driver under `git merge-tree` (CM's `merge_env`), and the trace.
fn merge_env(extra: &[(String, String)], ours: &str, theirs: &str) -> Vec<(String, String)> {
    let mut env = extra.to_vec();
    env.push(("SPRUCE_MERGE_OURS".into(), ours.into()));
    env.push(("SPRUCE_MERGE_THEIRS".into(), theirs.into()));
    env
}

/// What a chain merges with: spruce (the attribute tree and the drivers) or plain git.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Spruce,
    Plain,
}

/// `git merge-tree` of `theirs` onto `ours`: the tree.
fn merge_tree(w: &World, kind: Kind, ours: &str, theirs: &str, extra: &[(String, String)]) -> Res<String> {
    let attr = format!("attr.tree={}", w.attr_tree);
    let mut args: Vec<&str> = vec![];
    if kind == Kind::Spruce {
        args.extend(["-c", &attr]);
    }
    args.extend(["merge-tree", "--write-tree", "--name-only", "--no-messages"]);
    if kind == Kind::Plain {
        args.extend(["-X", "ours"]);
    }
    args.extend([ours, theirs]);
    let out = git_codes(&w.work, &args, &merge_env(extra, ours, theirs), &[1])?;
    Ok(out.lines().next().unwrap_or_default().to_string())
}

/// main+A+B+C folded in memory: the last commit.
fn fold(w: &World, kind: Kind, extra: &[(String, String)]) -> Res<String> {
    let mut tip = w.main.clone();
    for h in &w.heads {
        let tree = merge_tree(w, kind, &tip, h, extra)?;
        tip = git(&w.work, &["commit-tree", &tree, "-p", &tip, "-p", h, "-m", "fold"], extra)?;
    }
    Ok(tip)
}

/// The record CM's `write_adopt` writes for a branch with no record (cm-git `spruce.rs`).
fn adopt(r: &Repo, branch: &str, ticket: &str) -> Res<()> {
    if r.branch(branch).is_ok() {
        return Ok(());
    }
    let head = r.local_head(branch).ok_or("no branch")?;
    // CM's `write_adopt` asks `git merge-base` itself before trainrow#01; `Repo::merge_base` needs no process here
    let base = r.main_head().and_then(|mh| r.merge_base(&mh, &head)).unwrap_or_else(|| head.clone());
    let m = BranchMeta {
        format: meta::FORMAT,
        name: branch.to_string(),
        author: r.user(),
        created: spruce_vcs_core::util::now(),
        base,
        status: Status::Open,
        head: head.clone(),
        external_id: Some(ticket.to_string()),
        description: format!("Ticket {ticket}"),
        ..Default::default()
    };
    let c = meta::write(&r.git, &m, std::slice::from_ref(&head), "adopt")?;
    r.update_local(&[RefUpdate { src: Some(c), dst: meta::meta_ref(branch), expect: None }])?;
    Ok(())
}

/// One timed step: its time and, with a trace directory, its processes.
pub struct Stepper<'a> {
    pub trace: Option<&'a Path>,
    pub times: Vec<Duration>,
    pub counted: Vec<Counts>,
}

impl Stepper<'_> {
    pub fn step(&mut self, f: impl FnOnce() -> Res<()>) -> Res<()> {
        if let Some(t) = self.trace {
            for e in std::fs::read_dir(t)? {
                std::fs::remove_file(e?.path())?;
            }
        }
        let start = Instant::now();
        f().map_err(|e| format!("{}: {e}", STEPS[self.times.len()]))?;
        self.times.push(start.elapsed());
        if let Some(t) = self.trace {
            self.counted.push(counts(t)?);
        }
        Ok(())
    }
}

/// The trace variable for git (one file per process under `trace`).
pub fn trace_env(trace: Option<&Path>) -> Res<Vec<(String, String)>> {
    if let Some(t) = trace {
        std::fs::create_dir_all(t)?; // before git runs: a path that is not a directory becomes one trace file
    }
    Ok(trace.iter().map(|t| ("GIT_TRACE2_EVENT".to_string(), t.to_string_lossy().into_owned())).collect())
}

/// The spruce chain on `w`: each step's time and, with `trace`, its processes.
pub fn spruce_chain(w: &World, trace: Option<&Path>) -> Res<(Vec<Duration>, Vec<Counts>)> {
    let extra = trace_env(trace)?;
    let open = || Repo::open(&w.work, options(&extra));
    let mut s = Stepper { trace, times: vec![], counted: vec![] };
    s.step(|| {
        for ((branch, ticket), head) in BRANCHES.iter().zip(&w.heads) {
            adopt(&open()?, branch, ticket)?;
            let r = open()?;
            let m = r.branch(branch)?;
            if m.ready_head.as_deref() != Some(head.as_str()) {
                r.branch_ready(branch, Some(head), None)?;
            }
            merge_tree(w, Kind::Spruce, &w.main, head, &extra)?;
        }
        Ok(())
    })?;
    s.step(|| {
        for _ in 0..2 {
            fold(w, Kind::Spruce, &extra)?;
        }
        Ok(())
    })?;
    s.step(|| {
        for ((branch, ticket), head) in BRANCHES.iter().zip(&w.heads) {
            let r = open()?;
            let trailers = meta::trailers(&r.branch(branch)?);
            let prefix = format!("{}-run-", ticket.replace('#', "-"));
            let sessions = Reader::open(&w.work, extra.clone()).sessions(&prefix)?;
            let journal: String = sessions.iter().map(|s| format!("Spruce-Journal: {s}\n")).collect();
            let msg = format!("Merge {ticket} ({branch})\n\n{trailers}{journal}Committed-By: CM");
            let ours = git(&w.batch, &["rev-parse", "HEAD"], &extra)?;
            let attr = format!("attr.tree={}", w.attr_tree);
            let args = ["-c", &attr, "merge", "--no-ff", "--no-edit", "-m", &msg, head];
            git(&w.batch, &args, &merge_env(&extra, &ours, head))?;
        }
        Ok(())
    })?;
    let top = git(&w.batch, &["rev-parse", "HEAD"], &[])?;
    s.step(|| {
        let r = open()?;
        let up = RefUpdate { src: Some(top.clone()), dst: "refs/heads/main".into(), expect: Some(w.main.clone()) };
        Ok(r.update_local(&[up])?)
    })?;
    s.step(|| {
        let range = format!("{}..{top}", w.main);
        let format = "--format=%H%x1f%(trailers:key=Spruce-Branch,valueonly,separator=)%x1f%P";
        let out = git(&w.work, &["log", "--first-parent", "-n", "300", format, &range], &extra)?;
        let r = open()?;
        for line in out.lines().rev() {
            let mut f = line.split('\x1f');
            let (sha, branch) = (f.next().unwrap_or_default(), f.next().unwrap_or_default().trim());
            if branch.is_empty() {
                continue;
            }
            let m = r.branch(branch)?;
            if m.status == Status::Merged && m.merged_as.as_deref() == Some(sha) {
                continue;
            }
            r.branch_merged(branch, sha, Some("CM".into()))?;
        }
        Ok(())
    })?;
    check_landed(w, &top, true)?;
    Ok((s.times, s.counted))
}

/// The plain git chain on `w`: the same merges and moves, no spruce call, no attributes, no drivers.
pub fn plain_chain(w: &World, trace: Option<&Path>) -> Res<(Vec<Duration>, Vec<Counts>)> {
    let extra = trace_env(trace)?;
    let mut s = Stepper { trace, times: vec![], counted: vec![] };
    s.step(|| {
        for head in &w.heads {
            merge_tree(w, Kind::Plain, &w.main, head, &extra)?;
        }
        Ok(())
    })?;
    s.step(|| {
        for _ in 0..2 {
            fold(w, Kind::Plain, &extra)?;
        }
        Ok(())
    })?;
    s.step(|| {
        for ((branch, ticket), head) in BRANCHES.iter().zip(&w.heads) {
            let msg = format!("Merge {ticket} ({branch})\n\nCommitted-By: CM");
            git(&w.batch, &["rev-parse", "HEAD"], &extra)?; // CM's `ours`, in both modes
            let args = ["merge", "--no-ff", "--no-edit", "-X", "ours", "-m", &msg, head];
            git(&w.batch, &args, &extra)?;
        }
        Ok(())
    })?;
    let top = git(&w.batch, &["rev-parse", "HEAD"], &[])?;
    s.step(|| {
        git(&w.work, &["update-ref", "refs/heads/main", &top, &w.main], &extra)?;
        Ok(())
    })?;
    s.step(|| {
        let range = format!("{}..{top}", w.main);
        let format = "--format=%H%x1f%(trailers:key=Spruce-Branch,valueonly,separator=)%x1f%P";
        git(&w.work, &["log", "--first-parent", "-n", "300", format, &range], &extra)?;
        Ok(())
    })?;
    check_landed(w, &top, false)?;
    Ok((s.times, s.counted))
}

/// main is the Batch; with spruce the structural merge resolved the engine file and every record says merged.
fn check_landed(w: &World, top: &str, spruce: bool) -> Res<()> {
    let main = git(&w.work, &["rev-parse", "refs/heads/main"], &[])?;
    if main != top {
        return Err("main is not the Batch".into());
    }
    if !spruce {
        return Ok(());
    }
    let text = git(&w.work, &["show", &format!("{top}:{ENGINE}")], &[])?;
    if text.contains("<<<<<<<") || !text.contains("fn bench_a") || !text.contains("fn bench_b") {
        return Err(format!("the structural merge did not resolve {ENGINE}").into());
    }
    let r = Repo::open(&w.work, options(&[]))?;
    for (branch, _) in BRANCHES {
        if r.branch(branch)?.status != Status::Merged {
            return Err(format!("{branch} is not merged").into());
        }
    }
    Ok(())
}

/// The processes of a traced step: git processes (with those git and the merge driver started), the top ones (the
/// step's own), spruce processes (the merge drivers git ran), and the top commands (start time, argv, seconds).
#[derive(Default, Clone, Debug)]
pub struct Counts {
    pub git: usize,
    pub top: usize,
    pub spruce: usize,
    /// argv of every git process (nested ones too), in start order.
    pub all_argv: Vec<String>,
    pub cmds: Vec<(String, String, f64)>,
}

pub fn counts(trace: &Path) -> Res<Counts> {
    let mut c = Counts::default();
    let mut all: Vec<(String, String)> = vec![];
    for e in std::fs::read_dir(trace)? {
        let (mut argv, mut time, mut took) = (String::new(), String::new(), 0.0);
        let mut top = false;
        let mut seen = false;
        for line in std::fs::read_to_string(e?.path())?.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            // a sid of a process git (or a merge driver git ran) started holds its parent's sid and a '/'
            let sid = v["sid"].as_str().unwrap_or_default();
            let words = || -> String {
                let w: Vec<&str> = v["argv"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect();
                w.join(" ")
            };
            match v["event"].as_str() {
                Some("version") => {
                    seen = true;
                    c.git += 1;
                    top = !sid.contains('/');
                    c.top += usize::from(top);
                }
                Some("start") => {
                    argv = words();
                    time = v["time"].as_str().unwrap_or_default().to_string();
                }
                Some("child_start") if words().contains(" merge-driver ") => c.spruce += 1,
                Some("exit") => took = v["t_abs"].as_f64().unwrap_or_default(),
                _ => {}
            }
        }
        if seen {
            all.push((time.clone(), argv.clone()));
        }
        if top {
            c.cmds.push((time, argv, took));
        }
    }
    all.sort();
    c.all_argv = all.into_iter().map(|(_, a)| a).collect();
    c.cmds.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(c)
}

/// A fresh empty directory under the system temp directory.
pub fn tempdir(tag: &str) -> Res<PathBuf> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("spruce-cm-row-{}-{tag}-{n}", std::process::id()));
    if d.exists() {
        std::fs::remove_dir_all(&d)?;
    }
    std::fs::create_dir_all(&d)?;
    Ok(d.canonicalize()?)
}

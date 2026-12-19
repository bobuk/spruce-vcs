//! What reading a session's history with changed paths costs (`journal_history::Reader`, what CM's
//! `history list` / `history tools` read): the paths are those of `git diff --name-only --no-renames` between a
//! step's snapshot and the previous one (the first: its parent); a first read starts a handful of git processes
//! whatever the length of the session, a repeat starts none, one new step at most three. After `git gc` (packed
//! objects) and with `GIT_DIR` in the environment, git is asked and the answer is the same.
//!
//! Processes are counted with `GIT_TRACE2_EVENT` (one `"event":"start"` line per git process). Run under
//! `GIT_CONFIG_GLOBAL=/dev/null` (every git here gets it too).

use serde_json::{Value, json};
use spruce_vcs_core::journal_history::{HistoryStep, Reader};
use spruce_vcs_core::{Adopt, Identity, Main, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

// no fsmonitor daemon for test repositories
const ENV: [(&str, &str); 5] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(ENV)
        .env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_env(trace: &Path) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    env.push(("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into()));
    env
}

/// Every field spelled out, no `..`: a field added to, renamed in or removed from `Options` or `Identity` (structs
/// CM builds as literals) fails to compile here.
fn opts(trace: &Path) -> Options {
    Options {
        identity: Some(Identity { name: "Runner".into(), email: "runner@example.com".into(), signing_key: None }),
        git_env: git_env(trace),
        journal_push: None,
        main: Some(Main::Local("main".into())),
        cwd: None,
        agent: None,
        local_records: false,
    }
}

#[test]
fn the_structs_cm_builds_are_unchanged() {
    // as `opts`: an exhaustive literal of `Adopt`, the third struct CM builds
    let a =
        Adopt { name: "t".into(), base: None, description: "d".into(), external_id: None, push: false, parent: None };
    let o = opts(Path::new("/dev/null"));
    assert_eq!((a.name.as_str(), a.push, o.cwd.is_none()), ("t", false, true));
}

/// A repository on `main` with a few files.
fn make_repo(tmp: &Path) -> PathBuf {
    let dir = tmp.join("work");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    for i in 0..5 {
        std::fs::write(dir.join(format!("src/f{i}.rs")), format!("// {i}\n")).unwrap();
    }
    std::fs::write(dir.join("README.md"), "# r\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "start"]);
    // the user's rename detection must not change the paths
    git(&dir, &["config", "diff.renames", "copies"]);
    dir
}

/// The git processes started since `from` bytes into the trace: (next offset, argv of each).
fn started(trace: &Path, from: usize) -> (usize, Vec<String>) {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    let argv = text[from..]
        .lines()
        .filter(|l| l.contains(r#""event":"start""#))
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            v["argv"].as_array().unwrap().iter().skip(1).map(|a| a.as_str().unwrap()).collect::<Vec<_>>().join(" ")
        })
        .collect();
    (text.len(), argv)
}

fn trace_end(trace: &Path) -> usize {
    std::fs::metadata(trace).map(|m| m.len() as usize).unwrap_or(0)
}

/// `f()` and the git processes it started.
fn counted<T>(trace: &Path, f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let at = trace_end(trace);
    let r = f();
    (r, started(trace, at).1)
}

fn step(session: &str, kind: &str, n: usize, snapshot: Option<&Path>) -> Step {
    Step {
        session: session.into(),
        kind: kind.into(),
        summary: format!("{kind} {n}"),
        data: json!({ "turn": n }),
        worktree: snapshot.map(Path::to_path_buf),
        ..Step::default()
    }
}

/// Records steps into `session` until it has `steps`: prompts, tools with a snapshot (an edit, a new file, a
/// reused snapshot), turns, steps without a snapshot, restores and one file rename.
fn record_session(dir: &Path, trace: &Path, session: &str, steps: u64) {
    let repo = Repo::open(dir, opts(trace)).unwrap();
    let mut seq = 0;
    let mut i = 0usize;
    let mut renamed = false;
    while seq < steps {
        let cycle = i / 6;
        let e = match i % 6 {
            0 => repo.journal_record(step(session, "prompt", i, None)).unwrap(),
            1 => {
                let f = dir.join(format!("src/f{}.rs", cycle % 5));
                if f.exists() {
                    std::fs::write(&f, format!("// edit {i}\n")).unwrap();
                }
                repo.journal_record(step(session, "tool", i, Some(dir))).unwrap()
            }
            2 => {
                std::fs::write(dir.join(format!("notes-{}.md", cycle % 7)), format!("{i}\n")).unwrap();
                repo.journal_record(step(session, "tool", i, Some(dir))).unwrap()
            }
            // no change since the last tool: the snapshot is reused
            3 => repo.journal_record(step(session, "turn", i, Some(dir))).unwrap(),
            4 => repo.journal_record(step(session, "message", i, None)).unwrap(),
            _ if cycle % 4 == 3 && seq > 4 => {
                let r = repo.restore_step(session, seq - 4).unwrap();
                seq = r.undo_step;
                i += 1;
                continue;
            }
            _ if !renamed && cycle >= 7 && dir.join("src/f2.rs").exists() => {
                renamed = true;
                std::fs::rename(dir.join("src/f2.rs"), dir.join("src/renamed.rs")).unwrap();
                repo.journal_record(step(session, "tool", i, Some(dir))).unwrap()
            }
            _ => {
                std::fs::write(dir.join("README.md"), format!("# r {i}\n")).unwrap();
                repo.journal_record(step(session, "tool", i, Some(dir))).unwrap()
            }
        };
        seq = e.seq;
        i += 1;
    }
    assert_eq!(seq, steps);
}

/// The paths git gives for each step: `git diff --name-only --no-renames <previous snapshot> <snapshot>`, the
/// first snapshot against `<snap>^` (none when it has no parent), none without a snapshot.
fn git_paths(dir: &Path, steps: &[HistoryStep]) -> Vec<Vec<String>> {
    let mut prev: Option<String> = None;
    let mut out = vec![];
    for s in steps {
        let Some(snap) = s.event.snapshot.clone() else {
            out.push(vec![]);
            continue;
        };
        let from = prev.clone().or_else(|| {
            let parent = Command::new("git")
                .current_dir(dir)
                .envs(ENV)
                .args(["rev-parse", "--verify", "-q", &format!("{snap}^")])
                .output()
                .unwrap();
            parent.status.success().then(|| String::from_utf8_lossy(&parent.stdout).trim().to_string())
        });
        out.push(match from {
            Some(f) => git(dir, &["diff", "--name-only", "--no-renames", &f, &snap])
                .lines()
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect(),
            None => vec![],
        });
        prev = Some(snap);
    }
    out
}

/// A step as the comparison sees it: commit, event and paths.
fn norm(steps: &[HistoryStep]) -> Vec<Value> {
    steps.iter().map(|s| serde_json::to_value(s).unwrap()).collect()
}

fn assert_paths_as_git(dir: &Path, steps: &[HistoryStep]) {
    let want = git_paths(dir, steps);
    for (s, w) in steps.iter().zip(&want) {
        assert_eq!(&s.paths, w, "step {} ({}) {:?}", s.event.seq, s.event.kind, s.event.snapshot);
    }
}

/// A copy of the repository at `dir`, at `to`: another common git dir, so nothing of it is in memory.
fn copy_of(dir: &Path, to: &Path) -> PathBuf {
    assert!(Command::new("cp").arg("-a").arg(dir).arg(to).status().unwrap().success());
    to.to_path_buf()
}

#[test]
fn the_paths_are_those_of_git_also_after_gc() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "t-01-run-1", 150);
    let reader = Reader::open(&dir, git_env(&trace));
    let (steps, procs) = counted(&trace, || reader.steps("t-01-run-1").unwrap());
    assert!(procs.len() <= 5, "{procs:?}");
    assert_eq!(steps.len(), 150);
    assert_eq!(steps.iter().map(|s| s.event.seq).collect::<Vec<_>>(), (1..=150).collect::<Vec<u64>>());
    assert_paths_as_git(&dir, &steps);
    // the session has what the criteria name
    let kinds: std::collections::BTreeSet<&str> = steps.iter().map(|s| s.event.kind.as_str()).collect();
    for k in ["prompt", "tool", "turn", "message", "restore"] {
        assert!(kinds.contains(k), "{kinds:?}");
    }
    assert!(steps.iter().any(|s| s.paths == ["src/f2.rs", "src/renamed.rs"]), "a rename lists both paths");
    assert!(steps.iter().any(|s| s.event.snapshot.is_some() && s.paths.is_empty()), "a reused snapshot");
    assert!(steps[0].event.snapshot.is_none() && steps[1].event.snapshot.is_some());
    assert!(!steps[1].paths.is_empty(), "the first snapshot is compared with its parent");

    // with `GIT_DIR` set the files are not read: git gives the same answer (a copy: nothing in memory)
    let loose = copy_of(&dir, &tmp.path().join("loose"));
    let mut env = git_env(&trace);
    env.push(("GIT_DIR".into(), loose.join(".git").to_string_lossy().into()));
    let (slow, procs) = counted(&trace, || Reader::open(&loose, env).steps("t-01-run-1").unwrap());
    assert!(procs.len() <= 5, "{procs:?}");
    assert!(procs.iter().any(|p| p.starts_with("rev-list")), "{procs:?}");
    assert_eq!(norm(&steps), norm(&slow));

    // after gc the objects and refs are packed: a reader of a copy (nothing in memory) asks git, same answer
    git(&dir, &["gc", "-q", "--prune=now"]);
    assert!(!dir.join(".git/refs/spruce/journal/t-01-run-1").exists(), "gc packs the journal ref");
    let copy = copy_of(&dir, &tmp.path().join("packed"));
    let (packed, procs) = counted(&trace, || Reader::open(&copy, git_env(&trace)).steps("t-01-run-1").unwrap());
    assert!(procs.len() <= 5, "{procs:?}");
    assert!(procs.iter().any(|p| p.starts_with("cat-file")), "packed objects are read by git: {procs:?}");
    assert_eq!(norm(&steps), norm(&packed));
    assert_paths_as_git(&copy, &packed);
    // and the original reader, its journal unchanged, still answers from memory
    let (again, procs) = counted(&trace, || reader.steps("t-01-run-1").unwrap());
    assert_eq!(procs, Vec::<String>::new());
    assert_eq!(norm(&steps), norm(&again));
}

#[test]
fn a_first_read_starts_the_same_few_processes_for_10_and_150_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "long", 150);
    record_session(&dir, &trace, "short", 10);
    let reader = Reader::open(&dir, git_env(&trace));
    let (long, long_procs) = counted(&trace, || reader.steps("long").unwrap());
    let (short, short_procs) = counted(&trace, || reader.steps("short").unwrap());
    assert_eq!((long.len(), short.len()), (150, 10));
    eprintln!("first read: 150 steps {long_procs:?}, 10 steps {short_procs:?}");
    assert!(long_procs.len() <= 5, "{long_procs:?}");
    assert_eq!(long_procs.len(), short_procs.len(), "{long_procs:?} / {short_procs:?}");
    assert_paths_as_git(&dir, &short);
}

#[test]
fn a_repeat_starts_no_git_and_one_new_step_at_most_three() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "t-02-run-1", 12);
    record_session(&dir, &trace, "t-02-run-2", 8);
    record_session(&dir, &trace, "other", 3);
    // run 3 has only a metadata copy
    record_session(&dir, &trace, "scratch", 6);
    let tip = git(&dir, &["rev-parse", "refs/spruce/journal/scratch"]);
    git(&dir, &["update-ref", "refs/spruce/journal-meta/t-02-run-3", &tip]);
    git(&dir, &["update-ref", "-d", "refs/spruce/journal/scratch"]);
    // run 1's metadata copy is two steps ahead of its full journal: the copy is read
    let full = git(&dir, &["rev-parse", "refs/spruce/journal/t-02-run-1"]);
    git(&dir, &["update-ref", "refs/spruce/journal-meta/t-02-run-1", &full]);
    let behind = git(&dir, &["rev-parse", "refs/spruce/journal/t-02-run-1~2"]);
    git(&dir, &["update-ref", "refs/spruce/journal/t-02-run-1", &behind]);
    // and run 2's copy is behind: the full journal is read
    let old = git(&dir, &["rev-parse", "refs/spruce/journal/t-02-run-2~3"]);
    git(&dir, &["update-ref", "refs/spruce/journal-meta/t-02-run-2", &old]);
    git(&dir, &["pack-refs", "--all", "--no-prune"]); // some refs in packed-refs too

    let read_all = |reader: &Reader| -> Vec<(String, Vec<Value>)> {
        let sessions = reader.sessions("t-02-run-").unwrap();
        sessions.into_iter().map(|s| (s.clone(), norm(&reader.steps(&s).unwrap()))).collect()
    };
    let reader = Reader::open(&dir, git_env(&trace));
    let (first, _) = counted(&trace, || read_all(&reader));
    let names: Vec<&str> = first.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(names, ["t-02-run-1", "t-02-run-2", "t-02-run-3"]);
    assert_eq!(first.iter().map(|(_, s)| s.len()).collect::<Vec<_>>(), [12, 8, 6]);

    // nothing changed: no git process, from this reader or a new one
    let (again, procs) = counted(&trace, || read_all(&reader));
    assert_eq!(procs, Vec::<String>::new());
    assert_eq!(again, first);
    let (again, procs) = counted(&trace, || read_all(&Reader::open(&dir, git_env(&trace))));
    assert_eq!(procs, Vec::<String>::new());
    assert_eq!(again, first);

    // one new step with a snapshot (an edit) in run 2
    std::fs::write(dir.join("src/f4.rs"), "// new step\n").unwrap();
    Repo::open(&dir, opts(&trace)).unwrap().journal_record(step("t-02-run-2", "tool", 99, Some(&dir))).unwrap();
    let (grown, procs) = counted(&trace, || reader.steps("t-02-run-2").unwrap());
    eprintln!("one new step: {procs:?}");
    assert!(procs.len() <= 3, "{procs:?}");
    assert_eq!(grown.len(), 9);
    assert_eq!(grown.last().unwrap().paths, ["src/f4.rs"]);
    assert_paths_as_git(&dir, &grown);
    // and a step without a snapshot
    Repo::open(&dir, opts(&trace)).unwrap().journal_record(step("t-02-run-2", "message", 100, None)).unwrap();
    let (grown, procs) = counted(&trace, || reader.steps("t-02-run-2").unwrap());
    assert!(procs.len() <= 3, "{procs:?}");
    assert_eq!(grown.len(), 10);
    assert!(grown.last().unwrap().paths.is_empty());
    let (_, procs) = counted(&trace, || reader.steps("t-02-run-2").unwrap());
    assert_eq!(procs, Vec::<String>::new());
}

#[test]
fn a_repeat_with_a_metadata_copy_after_gc_starts_no_git() {
    // both refs of a session (`journal.push = "metadata"`, or a fetched copy) and packed objects: the ref that is
    // not read is looked at on every call too, and its tip comes from memory as well
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "t-04-run-1", 7);
    record_session(&dir, &trace, "t-04-run-2", 5);
    let behind = git(&dir, &["rev-parse", "refs/spruce/journal/t-04-run-1~2"]);
    git(&dir, &["update-ref", "refs/spruce/journal-meta/t-04-run-1", &behind]);
    git(&dir, &["gc", "-q", "--prune=now"]);
    assert!(!dir.join(".git/refs/spruce/journal-meta/t-04-run-1").exists(), "gc packs the refs");

    let read_all = |reader: &Reader| -> Vec<(String, Vec<Value>)> {
        let sessions = reader.sessions("t-04-run-").unwrap();
        sessions.into_iter().map(|s| (s.clone(), norm(&reader.steps(&s).unwrap()))).collect()
    };
    let reader = Reader::open(&dir, git_env(&trace));
    let (first, procs) = counted(&trace, || read_all(&reader));
    assert!(procs.iter().any(|p| p.starts_with("cat-file")), "packed objects are read by git: {procs:?}");
    assert_eq!(
        first.iter().map(|(s, v)| (s.as_str(), v.len())).collect::<Vec<_>>(),
        [("t-04-run-1", 7), ("t-04-run-2", 5)]
    );

    let (again, procs) = counted(&trace, || read_all(&reader));
    assert_eq!(procs, Vec::<String>::new());
    assert_eq!(again, first);
    let (again, procs) = counted(&trace, || read_all(&Reader::open(&dir, git_env(&trace))));
    assert_eq!(procs, Vec::<String>::new());
    assert_eq!(again, first);

    // the copy moves ahead of the full journal: read from the copy, then no git again
    let tip = git(&dir, &["rev-parse", "refs/spruce/journal/t-04-run-1"]);
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    repo.journal_record(step("t-04-run-1", "message", 1, None)).unwrap();
    let ahead = git(&dir, &["rev-parse", "refs/spruce/journal/t-04-run-1"]);
    git(&dir, &["update-ref", "refs/spruce/journal-meta/t-04-run-1", &ahead]);
    git(&dir, &["update-ref", "refs/spruce/journal/t-04-run-1", &tip]);
    assert_eq!(reader.steps("t-04-run-1").unwrap().len(), 8);
    let (steps, procs) = counted(&trace, || reader.steps("t-04-run-1").unwrap());
    assert_eq!(procs, Vec::<String>::new());
    assert_eq!(steps.len(), 8);
}

#[test]
fn a_rewritten_journal_is_read_again() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "s", 8);
    let reader = Reader::open(&dir, git_env(&trace));
    assert_eq!(reader.steps("s").unwrap().len(), 8);
    // back to step 5, then three other steps: seq 6..8 again, then 9, on another chain
    let at5 = git(&dir, &["rev-parse", "refs/spruce/journal/s~3"]);
    git(&dir, &["update-ref", "refs/spruce/journal/s", &at5]);
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    for n in 0..4 {
        std::fs::write(dir.join("src/f0.rs"), format!("// other {n}\n")).unwrap();
        repo.journal_record(step("s", "tool", n, Some(&dir))).unwrap();
    }
    let steps = reader.steps("s").unwrap();
    assert_eq!(steps.iter().map(|s| s.event.seq).collect::<Vec<_>>(), (1..=9).collect::<Vec<u64>>());
    let chain: Vec<String> =
        git(&dir, &["rev-list", "--first-parent", "--reverse", "--max-count=9", "refs/spruce/journal/s"])
            .lines()
            .map(String::from)
            .collect();
    assert_eq!(steps.iter().map(|s| s.commit.clone()).collect::<Vec<_>>(), chain);
    assert_paths_as_git(&dir, &steps);
}

#[test]
fn a_snapshot_of_a_bare_tree_has_no_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    let repo = Repo::open(&dir, opts(&trace)).unwrap();
    let tree = git(&dir, &["rev-parse", "HEAD^{tree}"]);
    let ready = |n: usize| Step { tree: Some(tree.clone()), ..step("bare", "tool", n, None) };
    repo.journal_record(ready(1)).unwrap();
    std::fs::write(dir.join("README.md"), "# changed\n").unwrap();
    repo.journal_record(step("bare", "tool", 2, Some(&dir))).unwrap();
    let steps = Reader::open(&dir, git_env(&trace)).steps("bare").unwrap();
    assert!(steps[0].event.snapshot.is_some());
    assert!(steps[0].paths.is_empty(), "first snapshot of the repository");
    assert_paths_as_git(&dir, &steps);
    assert!(steps[1].paths.iter().any(|p| p == "README.md"), "{:?}", steps[1].paths);
    assert!(Reader::open(&dir, git_env(&trace)).steps("none").unwrap().is_empty());
}

#[test]
fn a_repeat_on_150_steps_takes_under_5_ms() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "t-03-run-1", 150);
    record_session(&dir, &trace, "t-03-run-2", 3);
    let reader = Reader::open(&dir, git_env(&trace));
    for s in reader.sessions("t-03-run-").unwrap() {
        reader.steps(&s).unwrap();
    }
    let mut times = vec![];
    let at = trace_end(&trace);
    for _ in 0..20 {
        let t = Instant::now();
        // what a history call does: open, list the Ticket's sessions, read each
        let reader = Reader::open(&dir, git_env(&trace));
        let n: usize = reader.sessions("t-03-run-").unwrap().iter().map(|s| reader.steps(s).unwrap().len()).sum();
        times.push(t.elapsed());
        assert_eq!(n, 153);
    }
    assert_eq!(started(&trace, at).1, Vec::<String>::new());
    times.sort();
    let median = times[times.len() / 2];
    eprintln!("median of 20 repeat calls on 150 steps: {median:?}");
    assert!(median.as_millis() < 5, "median {median:?}");
}

/// A journal commit by hand: `event` as its `event.json`, `parent` the previous event.
fn event_commit(dir: &Path, event: Value, parent: Option<&str>) -> String {
    let path = dir.join("../event.json");
    std::fs::write(&path, serde_json::to_vec(&event).unwrap()).unwrap();
    let blob = git(dir, &["hash-object", "-w", path.to_str().unwrap()]);
    let entry = format!("100644 blob {blob}\tevent.json\n");
    let out = Command::new("git")
        .current_dir(dir)
        .envs(ENV)
        .args(["mktree"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            use std::io::Write;
            c.stdin.take().unwrap().write_all(entry.as_bytes())?;
            c.wait_with_output()
        })
        .unwrap();
    let tree = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let mut args = vec!["commit-tree", &tree, "-m", "event"];
    if let Some(p) = parent {
        args.extend(["-p", p]);
    }
    git(dir, &args)
}

#[test]
fn snapshots_this_clone_lacks_have_no_paths() {
    // a metadata copy fetched from a teammate: its events name snapshots whose objects are not here
    let tmp = tempfile::tempdir().unwrap();
    let dir = make_repo(tmp.path());
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "real", 4);
    let real: Vec<String> = Reader::open(&dir, git_env(&trace))
        .steps("real")
        .unwrap()
        .iter()
        .filter_map(|s| s.event.snapshot.clone())
        .collect();
    let (s1, s2) = (real[0].clone(), real.last().unwrap().clone());
    assert_ne!(s1, s2);
    let missing = "1234567890123456789012345678901234567890";
    let ev = |seq: u64, snap: &str| {
        json!({ "format": 1, "seq": seq, "time": format!("2026-12-16T10:00:0{seq}Z"), "session": "m", "agent": "a",
                "type": "tool", "summary": "s", "data": {}, "snapshot": snap, "changed": true })
    };
    let c1 = event_commit(&dir, ev(1, missing), None);
    let c2 = event_commit(&dir, ev(2, &s1), Some(&c1));
    let c3 = event_commit(&dir, ev(3, &s2), Some(&c2));
    git(&dir, &["update-ref", "refs/spruce/journal-meta/m", &c3]);
    let (steps, procs) = counted(&trace, || Reader::open(&dir, git_env(&trace)).steps("m").unwrap());
    assert!(procs.len() <= 4, "{procs:?}");
    assert_eq!(steps.len(), 3);
    assert!(steps[0].paths.is_empty() && steps[1].paths.is_empty(), "compared with a missing snapshot");
    let want: Vec<String> =
        git(&dir, &["diff", "--name-only", "--no-renames", &s1, &s2]).lines().map(String::from).collect();
    assert!(!want.is_empty());
    assert_eq!(steps[2].paths, want);
}

#[test]
fn a_sha256_repository_reads_the_same_before_and_after_pack_refs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("work");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    git(&dir, &["init", "-q", "-b", "main", "--object-format=sha256"]);
    for i in 0..5 {
        std::fs::write(dir.join(format!("src/f{i}.rs")), format!("// {i}\n")).unwrap();
    }
    std::fs::write(dir.join("README.md"), "# r\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "start"]);
    let trace = tmp.path().join("trace.json");
    record_session(&dir, &trace, "t-03-run-1", 12);
    record_session(&dir, &trace, "t-04-run-1", 3);

    // the git path, nothing read from the files (`GIT_DIR` set) and nothing in memory (a copy)
    let slow = copy_of(&dir, &tmp.path().join("slow"));
    let mut env = git_env(&trace);
    env.push(("GIT_DIR".into(), slow.join(".git").to_string_lossy().into()));
    let by_git = Reader::open(&slow, env);
    let want_sessions = by_git.sessions("t-").unwrap();
    assert_eq!(want_sessions, ["t-03-run-1", "t-04-run-1"]);
    let want = norm(&by_git.steps("t-03-run-1").unwrap());
    assert_eq!(want.len(), 12);

    let reader = Reader::open(&dir, git_env(&trace));
    assert_eq!(reader.sessions("t-").unwrap(), want_sessions);
    assert_eq!(norm(&reader.steps("t-03-run-1").unwrap()), want);

    git(&dir, &["pack-refs", "--all"]);
    assert!(!dir.join(".git/refs/spruce/journal/t-03-run-1").exists(), "the journal ref is packed");
    // the same reader (its memory kept) and a fresh one on a copy
    assert_eq!(reader.sessions("t-").unwrap(), want_sessions);
    assert_eq!(norm(&reader.steps("t-03-run-1").unwrap()), want);
    let copy = copy_of(&dir, &tmp.path().join("packed"));
    let fresh = Reader::open(&copy, git_env(&trace));
    assert_eq!(fresh.sessions("t-03").unwrap(), ["t-03-run-1"]);
    assert_eq!(norm(&fresh.steps("t-03-run-1").unwrap()), want);
    assert_eq!(fresh.steps("t-04-run-1").unwrap().len(), 3);
}

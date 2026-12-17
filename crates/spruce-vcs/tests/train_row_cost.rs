//! What the CM row "train batch" costs in processes (trainrow#01): the sequence `train_bench --cm-row` times
//! (`crates/spruce-vcs-core/examples/cm_row/mod.rs`, included here) with this build's `spruce` as the merge driver.
//! Per step, the git processes the step starts itself, the merge drivers git runs and the git processes those start
//! are counted from `GIT_TRACE2_EVENT` and pinned. Everything runs under `GIT_CONFIG_GLOBAL=/dev/null`.

#[path = "../../spruce-vcs-core/examples/cm_row/mod.rs"]
mod cm_row;

use cm_row::{Counts, STEPS};
use std::path::{Path, PathBuf};
use std::process::Command;

fn spruce() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_spruce"))
}

/// The commands a step started itself, by name (`merge-tree`, `commit-tree`, ...), sorted.
fn top_names(c: &Counts) -> Vec<String> {
    let mut v: Vec<String> = c.cmds.iter().map(|(_, argv, _)| name(argv)).collect();
    v.sort();
    v
}

/// The git command of an argv line: the word after `git` and its `-c x=y` options.
fn name(argv: &str) -> String {
    let words: Vec<&str> = argv.split_whitespace().collect();
    let mut i = 1;
    while i < words.len() && words[i] == "-c" {
        i += 2;
    }
    words.get(i).map(|w| w.to_string()).unwrap_or_default()
}

/// The git processes started by the merge drivers (and by git for itself, minus its own housekeeping: `stash
/// create` and `maintenance` of `git merge`), by name.
fn nested_names(c: &Counts) -> Vec<String> {
    let tops: Vec<&String> = c.cmds.iter().map(|(_, a, _)| a).collect();
    let mut v: Vec<String> = c
        .all_argv
        .iter()
        .filter(|a| !tops.contains(a))
        .map(|a| name(a))
        .filter(|n| n != "stash" && n != "maintenance")
        .collect();
    v.sort();
    v
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn the_cm_row_starts_the_pinned_processes() {
    let dir = cm_row::tempdir("cost").unwrap();
    let w = cm_row::setup(&dir, &spruce()).unwrap();
    let trace = dir.join("trace2");
    let (_, counted) = cm_row::spruce_chain(&w, Some(&trace)).unwrap();
    assert_eq!(counted.len(), STEPS.len());
    let report: Vec<String> = STEPS
        .iter()
        .zip(&counted)
        .map(|(s, c)| format!("{s}: top {:?}, spruce {}, nested {:?}", top_names(c), c.spruce, nested_names(c)))
        .collect();
    let report = report.join("\n");
    // enqueue: per branch only the gate's merge-tree (before trainrow#01: 12 git processes per branch)
    assert_eq!(top_names(&counted[0]), strs(&["merge-tree"; 3]), "{report}");
    assert_eq!(counted[0].spruce, 0, "{report}");
    // the two folds: merge-tree and commit-tree; A+B runs the code driver twice, the second time from its cache
    let mut fold = strs(&["commit-tree"; 6]);
    fold.extend(strs(&["merge-tree"; 6]));
    assert_eq!(top_names(&counted[1]), fold, "{report}");
    assert_eq!(counted[1].spruce, 2, "{report}");
    assert_eq!(nested_names(&counted[1]), strs(&["merge-file"]), "one line merge, no rev-parse: {report}");
    // the Batch: CM's rev-parse HEAD and the merge per branch; the code driver answers B from its cache
    let mut batch = strs(&["merge"; 3]);
    batch.extend(strs(&["rev-parse"; 3]));
    assert_eq!(top_names(&counted[2]), batch, "{report}");
    assert_eq!(counted[2].spruce, 1, "{report}");
    assert_eq!(nested_names(&counted[2]), Vec::<String>::new(), "{report}");
    // main moves with one update-ref (as on plain git); the records are marked merged with no process besides
    // CM's log
    assert_eq!(top_names(&counted[3]), strs(&["update-ref"]), "{report}");
    assert_eq!(top_names(&counted[4]), strs(&["log"]), "{report}");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn git(dir: &Path, args: &[&str], env: &[(String, String)]) -> String {
    cm_row::git(dir, args, env).unwrap()
}

/// A repository with the code driver configured and two branches that change different functions of `lib.rs`: a
/// clean line merge.
fn clean_pair(dir: &Path) -> (PathBuf, String, String) {
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"], &[]);
    let git_dir = PathBuf::from(git(&work, &["rev-parse", "--absolute-git-dir"], &[]));
    spruce_vcs_core::lockmerge::configure_git_dir(&git_dir, &spruce()).unwrap();
    std::fs::write(work.join(".gitattributes"), "*.rs merge=spruce-code\n").unwrap();
    let base = "fn a() -> u32 {\n    1\n}\n\nfn b() -> u32 {\n    2\n}\n\nfn c() -> u32 {\n    3\n}\n";
    std::fs::write(work.join("lib.rs"), base).unwrap();
    git(&work, &["add", "-A"], &[]);
    git(&work, &["commit", "-q", "-m", "base"], &[]);
    git(&work, &["switch", "-q", "-c", "x"], &[]);
    std::fs::write(work.join("lib.rs"), base.replace("    1\n", "    10\n")).unwrap();
    git(&work, &["commit", "-q", "-am", "x"], &[]);
    let x = git(&work, &["rev-parse", "HEAD"], &[]);
    git(&work, &["switch", "-q", "-c", "y", "main"], &[]);
    std::fs::write(work.join("lib.rs"), base.replace("    3\n", "    30\n")).unwrap();
    git(&work, &["commit", "-q", "-am", "y"], &[]);
    let y = git(&work, &["rev-parse", "HEAD"], &[]);
    (work, x, y)
}

/// The processes the code driver started under one `git merge-tree` (their names), and the merged tree.
fn merge_traced(work: &Path, x: &str, y: &str, trace: &Path) -> (Vec<String>, usize, String) {
    if trace.exists() {
        std::fs::remove_dir_all(trace).unwrap();
    }
    std::fs::create_dir_all(trace).unwrap();
    let env = vec![("GIT_TRACE2_EVENT".to_string(), trace.to_string_lossy().into_owned())];
    let out = Command::new("git")
        .current_dir(work)
        .args(["merge-tree", "--write-tree", "--name-only", x, y])
        .envs(cm_row::isolated())
        .envs(env)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    let tree = String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string();
    let c = cm_row::counts(trace).unwrap();
    (nested_names(&c), c.spruce, tree)
}

#[test]
fn a_clean_line_merge_in_the_code_driver_starts_no_rev_parse() {
    let dir = cm_row::tempdir("clean").unwrap();
    let (work, x, y) = clean_pair(&dir);
    let trace = dir.join("trace2");
    let (nested, drivers, tree) = merge_traced(&work, &x, &y, &trace);
    assert_eq!(drivers, 1, "the driver ran");
    // the line merge, nothing else: no `rev-parse` for the config, no `--exec-path`
    assert_eq!(nested, strs(&["merge-file"]));
    let merged = git(&work, &["cat-file", "-p", &format!("{tree}:lib.rs")], &[]);
    assert!(merged.contains("    10\n") && merged.contains("    30\n"), "{merged}");
    // the same merge again: the result is the cache's, the same tree, no line merge
    let (nested, drivers, again) = merge_traced(&work, &x, &y, &trace);
    assert_eq!((drivers, nested, again), (1, vec![], tree));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_cached_result_is_the_result_of_a_fresh_merge() {
    // the structural case of the CM row: B onto main+A, once fresh and once from the cache, the same tree; and the
    // same as with the cache emptied
    let dir = cm_row::tempdir("cached").unwrap();
    let w = cm_row::setup(&dir, &spruce()).unwrap();
    let attr = format!("attr.tree={}", w.attr_tree);
    let a_tree = git(&w.work, &["-c", &attr, "merge-tree", "--write-tree", &w.main, &w.heads[0]], &[]);
    let a = git(&w.work, &["commit-tree", &a_tree, "-p", &w.main, "-p", &w.heads[0], "-m", "a"], &[]);
    let merge = || {
        let out = git(&w.work, &["-c", &attr, "merge-tree", "--write-tree", &a, &w.heads[1]], &[]);
        out.lines().next().unwrap().to_string()
    };
    let fresh = merge();
    let cached = merge();
    let cache = PathBuf::from(git(&w.work, &["rev-parse", "--git-common-dir"], &[])).join("spruce/merge-cache");
    let cache = if cache.is_absolute() { cache } else { w.work.join(cache) };
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1, "one result kept");
    std::fs::remove_dir_all(&cache).unwrap();
    assert_eq!((&fresh, &cached), (&merge(), &fresh));
    let text = git(&w.work, &["cat-file", "-p", &format!("{fresh}:{}", cm_row::ENGINE)], &[]);
    assert!(text.contains("fn bench_a") && text.contains("fn bench_b") && !text.contains("<<<<<<<"));
    std::fs::remove_dir_all(&dir).unwrap();
}

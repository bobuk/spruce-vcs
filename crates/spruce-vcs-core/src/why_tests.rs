//! The task of a commit from the graph in memory is the one git gives when it is asked about each pair of commits
//! (what `Finder` does when the graph cannot be read): for every commit of a history with squash landings, merges,
//! stacked tasks, deleted branches and heads that are not here, in a full, a shallow and a partial clone.

use super::*;
use crate::meta::Status;
use crate::repo::{Main, Options};
use std::path::Path;
use std::process::Command;

fn env() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", "false"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    for who in ["AUTHOR", "COMMITTER"] {
        v.push((format!("GIT_{who}_NAME"), "T".into()));
        v.push((format!("GIT_{who}_EMAIL"), "t@example.com".into()));
    }
    v
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).envs(env()).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, name: &str) -> String {
    std::fs::write(dir.join(name), format!("{name}\n")).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", name]);
    git(dir, &["rev-parse", "HEAD"])
}

fn open(dir: &Path) -> Repo {
    Repo::open(dir, Options { git_env: env(), main: Some(Main::Local("main".into())), ..Options::default() }).unwrap()
}

fn record(repo: &Repo, name: &str, base: &str, head: &str, merged_as: Option<&str>) {
    let m = BranchMeta {
        name: name.into(),
        base: base.into(),
        head: head.into(),
        status: if merged_as.is_some() { Status::Merged } else { Status::Open },
        merged_as: merged_as.map(String::from),
        ..BranchMeta::default()
    };
    // a record keeps its head reachable, when the head is here
    let parents: Vec<String> = repo.git.rev(head).into_iter().collect();
    let id = crate::meta::write(&repo.git, &m, &parents, "test").unwrap();
    repo.git.run(&["update-ref", &crate::meta::meta_ref(name), &id]).unwrap();
}

/// Commits by name.
type Named = HashMap<&'static str, String>;

const GONE: &str = "00000000000000000000000000000000000abc00";

fn world(dir: &Path) -> Named {
    git(dir.parent().unwrap(), &["init", "-q", "-b", "main", &dir.to_string_lossy()]);
    let mut n = Named::new();
    n.insert("root", commit(dir, "root"));
    // a squash landing without trailers: the record names the commit
    git(dir, &["switch", "-q", "-c", "squash"]);
    n.insert("squash-work", commit(dir, "squash-work"));
    git(dir, &["switch", "-q", "main"]);
    n.insert("squash-landed", commit(dir, "squash-landed"));
    // a merge with trailers, and a merge without them that a record names by a short id
    for (name, message) in [("trailers", "Merge\n\nSpruce-Branch: trailers\n"), ("short", "Merge short")] {
        git(dir, &["switch", "-q", "-c", name]);
        let (one, two): (&str, &str) =
            if name == "short" { ("short-1", "short-2") } else { ("trailers-1", "trailers-2") };
        n.insert(one, commit(dir, one));
        n.insert(two, commit(dir, two));
        git(dir, &["switch", "-q", "main"]);
        commit(dir, &format!("beside-{name}"));
        git(dir, &["merge", "-q", "--no-ff", "-m", message, name]);
        n.insert(if name == "short" { "short-merge" } else { "trailers-merge" }, git(dir, &["rev-parse", "HEAD"]));
    }
    // two stacked tasks that landed by one merge no record names: base..head tells them apart
    git(dir, &["switch", "-q", "-c", "lower"]);
    n.insert("lower-1", commit(dir, "lower-1"));
    n.insert("lower-2", commit(dir, "lower-2"));
    git(dir, &["switch", "-q", "-c", "upper"]);
    n.insert("upper-1", commit(dir, "upper-1"));
    git(dir, &["switch", "-q", "main"]);
    n.insert("before-stack", commit(dir, "before-stack"));
    git(dir, &["merge", "-q", "--no-ff", "-m", "Merge the stack", "upper"]);
    // a task that merged main into itself, not landed; another one with no record
    git(dir, &["switch", "-q", "-c", "open"]);
    n.insert("open-1", commit(dir, "open-1"));
    git(dir, &["switch", "-q", "main"]);
    n.insert("direct", commit(dir, "direct"));
    git(dir, &["switch", "-q", "open"]);
    git(dir, &["merge", "-q", "--no-ff", "-m", "Merge main", "main"]);
    n.insert("open-2", commit(dir, "open-2"));
    git(dir, &["switch", "-q", "-c", "nobody", "main"]);
    n.insert("nobody-1", commit(dir, "nobody-1"));
    git(dir, &["switch", "-q", "main"]);
    n.insert("last", commit(dir, "last"));

    let repo = open(dir);
    let fork = |head: &str| git(dir, &["merge-base", "main^", head]);
    let unknown = "f".repeat(40);
    record(&repo, "a-gone", &n["root"], GONE, Some(&unknown));
    record(&repo, "lower", &n["short-merge"], &n["lower-2"], Some(&unknown));
    record(&repo, "open", &n["short-merge"], &n["open-2"], None);
    record(&repo, "short", &n["trailers-merge"], &n["short-2"], Some(&n["short-merge"][..12]));
    record(&repo, "squash", &fork(&n["squash-work"]), &n["squash-work"], Some(&n["squash-landed"]));
    record(&repo, "upper", &n["lower-2"], &n["upper-1"], Some(&unknown));
    // a base that is not here counts as one that does not hold the commit
    record(&repo, "z-baseless", GONE, &n["before-stack"], Some(&unknown));
    // landed branches are deleted: only the records keep their heads
    for b in ["squash", "trailers", "short", "lower", "upper"] {
        git(dir, &["branch", "-q", "-D", b]);
    }
    n
}

type Answer = (Option<String>, Option<&'static str>, Option<String>);

fn ask(finder: &Finder, commit: &str) -> Answer {
    let t = finder.task_of(commit, trailers(finder.repo, commit));
    (t.branch, t.from, t.merge)
}

/// The answers for every commit here, each checked against git's own (`by_git`).
fn answers(dir: &Path) -> HashMap<String, Answer> {
    let repo = open(dir);
    let all = git(dir, &["rev-list", "main", "--branches", "--remotes", "--glob=refs/spruce/branches/*"]);
    let chain = git(dir, &["rev-list", "--first-parent", "main"]);
    let by_git = Finder::new(&repo, "");
    assert!(by_git.graph.set(None).is_ok());
    // one graph for a whole first-parent chain, as `file` has it
    let shared = Finder::new(&repo, chain.lines().last().unwrap());
    let mut found = HashMap::new();
    for c in all.lines() {
        let own = Finder::new(&repo, c);
        let answer = ask(&own, c);
        assert!(own.graph.get().is_none_or(Option::is_some), "the graph was read");
        assert_eq!(answer, ask(&by_git, c), "{}", git(dir, &["log", "-1", "--oneline", c]));
        if chain.lines().any(|x| x == c) {
            assert_eq!(answer, ask(&shared, c), "{}", git(dir, &["log", "-1", "--oneline", c]));
        }
        found.insert(c.to_string(), answer);
    }
    found
}

#[test]
fn the_graph_gives_the_answers_of_git() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("full");
    let n = world(&dir);
    let found = answers(&dir);
    let of = |name: &str| {
        let (branch, from, merge) = &found[&n[name]];
        (branch.as_deref(), *from, merge.is_some())
    };
    assert_eq!(of("squash-landed"), (Some("squash"), Some("metadata"), false));
    assert_eq!(of("squash-work"), (Some("squash"), Some("metadata"), false));
    assert_eq!(of("trailers-1"), (Some("trailers"), Some("merge"), true));
    assert_eq!(of("short-1"), (Some("short"), Some("metadata"), true));
    assert_eq!(found[&n["short-2"]].2.as_ref(), Some(&n["short-merge"]));
    assert_eq!(of("lower-1"), (Some("lower"), Some("metadata"), true));
    assert_eq!(of("upper-1"), (Some("upper"), Some("metadata"), true));
    assert_eq!(of("before-stack"), (Some("z-baseless"), Some("metadata"), false));
    assert_eq!(of("open-1"), (Some("open"), Some("metadata"), false));
    assert_eq!(of("direct"), (None, None, false));
    assert_eq!(of("nobody-1"), (None, None, false));

    // the current branch goes first, and is the answer when no record holds the commit
    git(&dir, &["switch", "-q", "nobody"]);
    assert_eq!(answers(&dir)[&n["nobody-1"]], (Some("nobody".into()), Some("current_branch"), None));
}

#[test]
fn shallow_and_partial_clones_too() {
    let tmp = tempfile::tempdir().unwrap();
    let full = tmp.path().join("full");
    let n = world(&full);
    git(&full, &["config", "uploadpack.allowFilter", "true"]);
    let url = format!("file://{}", full.display());
    for (name, how) in [("shallow", "--depth=4"), ("partial", "--filter=blob:none")] {
        let dir = tmp.path().join(name);
        git(tmp.path(), &["clone", "-q", "--no-single-branch", how, &url, name]);
        let records = "+refs/spruce/branches/*:refs/spruce/branches/*";
        let mut fetch = vec!["fetch", "-q"];
        fetch.extend((name == "shallow").then_some(how));
        fetch.extend(["origin", records]);
        git(&dir, &fetch);
        assert_eq!(dir.join(".git/shallow").exists(), name == "shallow");
        let found = answers(&dir);
        assert_eq!(found[&n["upper-1"]].0.as_deref(), Some("upper"), "{name}");
        assert_eq!(found[&n["direct"]].0, None, "{name}");
    }
}

#[test]
fn a_history_with_a_hole_is_asked_of_git() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("full");
    let n = world(&dir);
    let root = &n["root"];
    std::fs::remove_file(dir.join(".git/objects").join(&root[..2]).join(&root[2..])).unwrap();
    let repo = open(&dir);
    let finder = Finder::new(&repo, &n["root"]);
    assert_eq!(ask(&finder, &n["short-2"]).0.as_deref(), Some("short"));
    assert!(finder.graph.get().unwrap().is_none(), "the graph cannot be read");
}

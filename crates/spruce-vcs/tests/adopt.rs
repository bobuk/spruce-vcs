//! Branches made and landed by another program: `branch adopt`, `branch trailers`, `branch merged`.

mod common;
use common::*;

const QUEUE: &str = "Merge Queue <queue@example.com>";

/// The other program: a branch with a two-line file, made with plain git.
fn external_branch(env: &Env, dir: &Path, name: &str) {
    env.git(dir, &["switch", "-q", "-c", name, "main"]);
    std::fs::write(dir.join("ext.txt"), "external line one\nexternal line two\n").unwrap();
    env.git(dir, &["add", "ext.txt"]);
    env.git(dir, &["commit", "-q", "-m", "wip"]);
}

fn adopted(env: &Env, dir: &Path, name: &str, extra: &[&str]) -> Value {
    let mut a = vec!["branch", "adopt", name, "--desc", "External task", "--external-id", "T-42"];
    a.extend_from_slice(extra);
    let v = env.ok(dir, &a);
    assert_eq!(v["branch"]["external_id"], "T-42", "{v:#}");
    let list = env.ok(dir, &["branch", "list"]);
    let b = list["branches"].as_array().unwrap().iter().find(|b| b["name"] == name).cloned().expect("listed");
    assert_eq!(b["external_id"], "T-42");
    assert_eq!(b["status"], "open");
    b
}

/// The other program lands it as a squash commit whose message ends with the spruce trailers.
fn land(env: &Env, dir: &Path, name: &str) -> String {
    let t = env.ok(dir, &["branch", "trailers", name, "--by", QUEUE]);
    let trailers = t["trailers"].as_str().unwrap().to_string();
    assert!(trailers.contains(&format!("Spruce-Branch: {name}")) && trailers.contains("Spruce-Merged-By: Merge Queue"));
    env.git(dir, &["switch", "-q", "--detach", "main"]);
    env.git(dir, &["merge", "-q", "--squash", name]);
    env.git(dir, &["commit", "-q", "-m", &format!("External task\n\n{trailers}")]);
    env.git(dir, &["rev-parse", "HEAD"])
}

fn check_merged(env: &Env, dir: &Path, name: &str, sha: &str) {
    let v = env.ok(dir, &["branch", "merged", name, "--commit", sha, "--by", QUEUE]);
    assert_eq!(v["branch"]["status"], "merged", "{v:#}");
    let all = env.ok(dir, &["branch", "list", "--all"]);
    let b = all["branches"].as_array().unwrap().iter().find(|b| b["name"] == name).cloned().unwrap();
    assert_eq!(b["merged_as"], sha);
    assert_eq!(b["merged_by"], QUEUE);
    assert_eq!(b["external_id"], "T-42");
    let why = env.ok(dir, &["why", "ext.txt:2"]);
    assert_eq!(why["branch"], name, "why reaches the branch: {why:#}");
    assert_eq!(why["commit"], sha);
}

#[test]
fn adopt_and_land_with_local_main() {
    let env = Env::new();
    let dir = env.root.join("solo");
    env.ok(&env.root, &["init", "solo", "--local-main"]);
    external_branch(&env, &dir, "ext-task");
    let refs_before = env.git(&dir, &["for-each-ref", "--format=%(refname)", "refs/heads"]);
    let b = adopted(&env, &dir, "ext-task", &[]);
    assert_eq!(b["head"], env.git(&dir, &["rev-parse", "ext-task"]));
    // adopt makes no worktree and leaves branches and HEAD as they were
    assert_eq!(env.git(&dir, &["for-each-ref", "--format=%(refname)", "refs/heads"]), refs_before);
    assert_eq!(env.git(&dir, &["symbolic-ref", "--short", "HEAD"]), "ext-task");
    assert_eq!(env.git(&dir, &["worktree", "list"]).lines().count(), 1);
    // adopting twice is refused, as is adopting a branch that does not exist
    let (code, v) = env.spruce(&dir, &["branch", "adopt", "ext-task"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("branch_exists")));
    let (code, v) = env.spruce(&dir, &["branch", "adopt", "nope"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_branch")));
    let sha = land(&env, &dir, "ext-task");
    env.git(&dir, &["update-ref", "refs/heads/main", &sha]);
    check_merged(&env, &dir, "ext-task", &sha);
    // a commit that is not on main is refused
    env.git(&dir, &["switch", "-q", "-c", "other", "main"]);
    std::fs::write(dir.join("o.txt"), "o").unwrap();
    env.git(&dir, &["add", "o.txt"]);
    env.git(&dir, &["commit", "-q", "-m", "o"]);
    env.ok(&dir, &["branch", "adopt", "other"]);
    let (code, v) = env.spruce(&dir, &["branch", "merged", "other", "--commit", "HEAD"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("not_on_main")), "{v:#}");
}

#[test]
fn adopt_with_push_and_land_on_the_remote() {
    let env = Env::new();
    let dir = env.root.join("work");
    env.ok(&env.root, &["init", "work", "--create-remote", "remote.git"]);
    let bare = env.root.join("remote.git");
    env.git(&dir, &["switch", "-q", "-c", "main", "origin/main"]);
    external_branch(&env, &dir, "ext-task");
    env.git(&dir, &["branch", "-q", "-D", "main"]);
    env.git(&dir, &["branch", "-q", "main", "origin/main"]);
    adopted(&env, &dir, "ext-task", &["--push"]);
    assert!(!env.git(&bare, &["for-each-ref", "refs/spruce/branches/ext-task"]).is_empty(), "meta pushed");
    assert!(!env.git(&bare, &["for-each-ref", "refs/heads/ext-task"]).is_empty(), "branch pushed");
    let sha = land(&env, &dir, "ext-task");
    env.git(&dir, &["push", "-q", "origin", &format!("{sha}:refs/heads/main")]);
    env.git(&dir, &["branch", "-q", "-D", "main"]);
    check_merged(&env, &dir, "ext-task", &sha);
    // the remote's metadata says merged too
    let t = env.git(&bare, &["show", "refs/spruce/branches/ext-task:branch.toml"]);
    assert!(t.contains("status = \"merged\"") && t.contains("merged_by = \"Merge Queue"), "{t}");
}

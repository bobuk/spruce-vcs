//! `main = "local"`: the full task cycle without a remote, with a file:// remote, and with a local main plus a
//! remote.

mod common;
use common::*;

/// start → commit → finish → merge, then the same branch is listed as merged and main has the squash commit.
fn cycle(env: &Env, dir: &Path, name: &str) -> String {
    env.ok(dir, &["start", "--name", name, &format!("task {name}")]);
    std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
    env.ok(dir, &["commit"]);
    let st = env.ok(dir, &["status"]);
    assert_eq!(st["branch"], name, "{st:#}");
    env.ok(dir, &["finish", "--desc", &format!("Add {name}")]);
    let list = env.ok(dir, &["branch", "list", "--ready"]);
    assert!(list.to_string().contains(name), "{list:#}");
    let m = env.ok(dir, &["merge", name]);
    let sha = m["commit"].as_str().or(m["merged_as"].as_str()).unwrap_or_default().to_string();
    let all = env.ok(dir, &["branch", "list", "--all"]);
    let b = all["branches"].as_array().unwrap().iter().find(|b| b["name"] == name).cloned().unwrap();
    assert_eq!(b["status"], "merged", "{all:#}");
    sha
}

#[test]
fn local_main_without_remote() {
    let env = Env::new();
    let dir = env.root.join("solo");
    let v = env.ok(&env.root, &["init", "solo", "--local-main"]);
    assert_eq!(v["main_mode"], "local", "{v:#}");
    assert!(v["remote"].is_null());
    let before = env.git(&dir, &["rev-parse", "refs/heads/main"]);
    cycle(&env, &dir, "first");
    cycle(&env, &dir, "second");
    let main = env.git(&dir, &["rev-parse", "refs/heads/main"]);
    assert_ne!(main, before);
    let log = env.git(&dir, &["log", "--format=%s", "main"]);
    assert_eq!(log.lines().collect::<Vec<_>>(), ["Add second", "Add first", "Initial import"]);
    assert!(env.git(&dir, &["for-each-ref", "refs/remotes"]).is_empty(), "no remote-tracking refs");
    // leave_main keeps the local main branch, the worktree sits detached on it
    assert_eq!(env.git(&dir, &["rev-parse", "HEAD"]), main);
    assert!(env.git(&dir, &["branch", "--list", "main"]).contains("main"));
    // a stale expectation is refused (compare-and-swap on local refs)
    env.ok(&dir, &["start", "--name", "third", "task three"]);
    std::fs::write(dir.join("third.txt"), "3").unwrap();
    env.ok(&dir, &["finish", "--desc", "Add third"]);
    env.git(&dir, &["update-ref", "refs/heads/main", &before]); // someone rewinds main between merges
    env.ok(&dir, &["merge", "third"]);
    let now = env.git(&dir, &["rev-parse", "refs/heads/main"]);
    assert_eq!(env.git(&dir, &["log", "--format=%s", "-1", &now]), "Add third");
    assert_eq!(env.git(&dir, &["rev-parse", &format!("{now}^")]), before, "merged onto main as it is now");
    let cfg = std::fs::read_to_string(dir.join(".spruce/config.toml")).unwrap();
    assert!(cfg.contains("main = \"local\""), "{cfg}");
}

#[test]
fn remote_main_over_file_url() {
    let env = Env::new();
    let bare = env.root.join("remote.git");
    env.git(&env.root, &["init", "--bare", "-q", "-b", "main", bare.to_str().unwrap()]);
    let url = format!("file://{}", bare.display());
    let dir = env.root.join("work");
    let v = env.ok(&env.root, &["init", "work", "--remote", &url]);
    assert_eq!(v["main_mode"], "remote", "{v:#}");
    cycle(&env, &dir, "first");
    assert!(env.git(&dir, &["branch", "--list", "main"]).is_empty(), "main lives on the remote only");
    let remote_main = env.git(&bare, &["log", "--format=%s", "-1", "main"]);
    assert_eq!(remote_main, "Add first");
}

#[test]
fn local_main_with_remote() {
    let env = Env::new();
    let bare = env.root.join("remote.git");
    env.git(&env.root, &["init", "--bare", "-q", "-b", "main", bare.to_str().unwrap()]);
    let dir = env.root.join("work");
    env.ok(&env.root, &["init", "work", "--local-main", "--remote", bare.to_str().unwrap()]);
    cycle(&env, &dir, "first");
    // main moved locally; the remote got the task branch metadata but not main
    assert_eq!(env.git(&dir, &["log", "--format=%s", "-1", "main"]), "Add first");
    assert!(env.git(&bare, &["for-each-ref", "refs/heads/main"]).is_empty(), "main is not pushed");
    assert!(!env.git(&bare, &["for-each-ref", "refs/spruce/branches/first"]).is_empty());
    // fetch leaves the local main alone
    let main = env.git(&dir, &["rev-parse", "main"]);
    env.git(&dir, &["fetch", "-q", "origin"]);
    env.ok(&dir, &["status"]);
    assert_eq!(env.git(&dir, &["rev-parse", "main"]), main);
}

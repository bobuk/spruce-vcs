mod common;
use common::*;

/// A repository with several top-level directories, its remote serving partial clones; returns (full clone, url).
fn setup(env: &Env) -> (PathBuf, String) {
    let a = env.root.join("app");
    let files = [
        ("README.md", "readme\n"),
        ("api/server.txt", "server 1\nserver 2\nserver 3\n"),
        ("api/v1/routes.txt", "routes\n"),
        ("web/page.txt", "page\n"),
        ("docs/guide.txt", "guide\n"),
        ("lib/top.txt", "lib top\n"),
        ("lib/core/core.txt", "core\n"),
        ("lib/extra/extra.txt", "extra\n"),
    ];
    for (p, text) in files {
        let f = a.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    let remote = env.root.join("remote.git");
    env.git(&remote, &["config", "uploadpack.allowFilter", "true"]);
    (a, format!("file://{}", remote.display()))
}

fn has(dir: &Path, p: &str) -> bool {
    dir.join(p).exists()
}

/// Files of a commit's tree with their blob ids.
fn tree(env: &Env, dir: &Path, rev: &str) -> Vec<(String, String)> {
    env.git(dir, &["ls-tree", "-r", rev])
        .lines()
        .map(|l| {
            let (info, path) = l.split_once('\t').unwrap();
            (path.to_string(), info.split_whitespace().nth(2).unwrap().to_string())
        })
        .collect()
}

fn blob(env: &Env, dir: &Path, rev: &str, path: &str) -> String {
    env.git(dir, &["rev-parse", &format!("{rev}:{path}")])
}

fn step(env: &Env, dir: &Path, summary: &str) -> (u64, String) {
    let v = env.ok(dir, &["journal", "record", "--type", "tool", "--session", "s1", "--summary", summary]);
    (v["event"]["seq"].as_u64().unwrap(), v["event"]["snapshot"].as_str().unwrap_or_default().to_string())
}

#[test]
fn clone_path_and_a_full_task_cycle() {
    let env = Env::new();
    let (a, url) = setup(&env);
    let sp = env.root.join("sp");

    let v = env.ok(&env.root, &["clone", &url, "sp", "--path", "api/"]);
    assert_eq!(v["sparse"], json!({ "cone": true, "paths": ["api"] }), "{v:#}");
    assert_eq!(v["partial"], true, "{v:#}");
    assert!(has(&sp, "README.md") && has(&sp, "api/server.txt") && has(&sp, "api/v1/routes.txt"));
    assert!(!has(&sp, "web") && !has(&sp, "docs") && !has(&sp, "lib"));
    // the contents outside the cone were not fetched
    let missing = env.git(&sp, &["rev-list", "--objects", "--missing=print", "HEAD"]);
    assert!(missing.lines().any(|l| l.starts_with('?')), "{missing}");

    let v = env.ok(&sp, &["status"]);
    assert_eq!(v["sparse"]["paths"], json!(["api"]), "{v:#}");
    let v = env.ok(&sp, &["sparse"]);
    assert_eq!((v["sparse"].as_bool(), v["paths"].clone()), (Some(true), json!(["api"])));

    // a task in the sparse worktree: commit, finish, merge; main keeps the files outside the cone
    env.ok(&sp, &["start", "Sparse task"]);
    std::fs::write(sp.join("api/server.txt"), "server 1\nserver two\nserver 3\n").unwrap();
    // a file written outside the cone is committed too
    std::fs::create_dir_all(sp.join("docs")).unwrap();
    std::fs::write(sp.join("docs/new.txt"), "new\n").unwrap();
    let v = env.ok(&sp, &["commit"]);
    assert_eq!(v["files"], 2, "{v:#}");
    let head = env.git(&sp, &["rev-parse", "HEAD"]);
    let main0 = env.git(&a, &["rev-parse", "HEAD"]);
    for p in ["web/page.txt", "docs/guide.txt", "lib/extra/extra.txt", "README.md"] {
        assert_eq!(blob(&env, &sp, &head, p), blob(&env, &a, &main0, p), "{p}");
    }

    // meanwhile main changes a file outside the cone; pull brings it in without checking it out
    env.ok(&a, &["start", "Web change"]);
    std::fs::write(a.join("web/page.txt"), "page 2\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Web change"]);
    env.ok(&a, &["merge", "web-change"]);
    env.ok(&sp, &["pull"]);
    assert!(!has(&sp, "web"));
    assert_eq!(env.git(&sp, &["status", "--porcelain"]), "");
    assert_eq!(env.git(&sp, &["show", "HEAD:web/page.txt"]), "page 2");
    // `why` on a file outside the cone reads the committed version
    let v = env.ok(&sp, &["why", "web/page.txt:1"]);
    assert_eq!((v["text"].as_str(), v["branch"].as_str()), (Some("page 2"), Some("web-change")), "{v:#}");

    env.ok(&sp, &["finish", "--desc", "Sparse task"]);
    env.ok(&sp, &["merge", "sparse-task"]);
    env.git(&a, &["fetch", "-q", "origin"]);
    let main: Vec<(String, String)> = tree(&env, &a, "origin/main");
    let paths: Vec<&str> = main.iter().map(|(p, _)| p.as_str()).collect();
    for p in ["README.md", "api/server.txt", "web/page.txt", "docs/guide.txt", "docs/new.txt", "lib/core/core.txt"] {
        assert!(paths.contains(&p), "{p} missing on main: {paths:?}");
    }
    assert_eq!(env.git(&a, &["show", "origin/main:web/page.txt"]), "page 2");
    assert_eq!(env.git(&a, &["show", "origin/main:api/server.txt"]), "server 1\nserver two\nserver 3");
}

#[test]
fn snapshots_restore_and_undo_in_a_sparse_worktree() {
    let env = Env::new();
    let (a, url) = setup(&env);
    let sp = env.root.join("sp");
    env.ok(&env.root, &["clone", &url, "sp", "--path", "api"]);
    env.ok(&sp, &["start", "Journal task"]);
    let f = sp.join("api/server.txt");
    let main = env.git(&a, &["rev-parse", "HEAD"]);

    env.ok(&sp, &["journal", "record", "--type", "session.start", "--session", "s1"]);
    std::fs::write(&f, "server 1\nserver 2\nserver 3\nserver 4\n").unwrap();
    let (n, snap) = step(&env, &sp, "add line 4");
    assert!(!snap.is_empty());
    // the snapshot holds the whole tree: files outside the cone unchanged, not deleted
    let t = tree(&env, &sp, &snap);
    let main_tree = tree(&env, &a, &main);
    for (p, id) in main_tree.iter().filter(|(p, _)| p != "api/server.txt") {
        assert!(t.contains(&(p.clone(), id.clone())), "{p} not in the snapshot unchanged: {t:?}");
    }
    assert_eq!(t.len(), main_tree.len());

    std::fs::write(&f, "rewritten\n").unwrap();
    std::fs::write(sp.join("api/later.txt"), "later\n").unwrap();
    let (m, _) = step(&env, &sp, "rewrite");

    // undo the rewrite step: only its files are touched
    let v = env.ok(&sp, &["undo", "--step", &m.to_string()]);
    let mut files: Vec<String> =
        v["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap().to_string()).collect();
    files.sort();
    assert_eq!(files, ["api/later.txt", "api/server.txt"], "{v:#}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "server 1\nserver 2\nserver 3\nserver 4\n");
    assert!(!has(&sp, "web") && !has(&sp, "api/later.txt"));

    // restore --step: back to the first snapshot; nothing outside the cone comes back or goes away
    std::fs::write(&f, "again\n").unwrap();
    env.ok(&sp, &["restore", "--step", &n.to_string(), "--session", "s1"]);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "server 1\nserver 2\nserver 3\nserver 4\n");
    assert!(!has(&sp, "web") && !has(&sp, "docs"));
    let status = env.git(&sp, &["status", "--porcelain"]);
    assert_eq!(status.trim(), "M  api/server.txt", "{status}");
    env.ok(&sp, &["commit"]);
    let head = env.git(&sp, &["rev-parse", "HEAD"]);
    assert_eq!(tree(&env, &sp, &head).len(), main_tree.len());
    assert_eq!(blob(&env, &sp, &head, "web/page.txt"), blob(&env, &a, &main, "web/page.txt"));
}

#[test]
fn sparse_set_add_disable_and_dirty_refusal() {
    let env = Env::new();
    let (_a, url) = setup(&env);
    let sp = env.root.join("sp");
    env.ok(&env.root, &["clone", &url, "sp", "--path", "api"]);
    env.ok(&sp, &["start", "Paths"]);

    let v = env.ok(&sp, &["sparse", "add", "web"]);
    assert_eq!(v["paths"], json!(["api", "web"]), "{v:#}");
    assert!(has(&sp, "web/page.txt") && has(&sp, "api/server.txt") && !has(&sp, "docs"));

    let v = env.ok(&sp, &["sparse", "set", "lib/core", "newdir"]);
    assert_eq!(v["paths"], json!(["lib/core", "newdir"]), "{v:#}");
    assert_eq!(v["missing"], json!(["newdir"]));
    assert!(has(&sp, "lib/core/core.txt") && has(&sp, "lib/top.txt") && !has(&sp, "lib/extra"));
    assert!(!has(&sp, "api") && !has(&sp, "web"));
    assert_eq!(env.ok(&sp, &["status"])["sparse"]["paths"], json!(["lib/core", "newdir"]));

    // a file is not a cone directory
    let (code, v) = env.spruce(&sp, &["sparse", "set", "README.md"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("not_a_directory")), "{v}");

    // uncommitted changes outside the new cone: refused, nothing changes
    std::fs::write(sp.join("lib/core/core.txt"), "core changed\n").unwrap();
    std::fs::write(sp.join("lib/core/untracked.txt"), "u\n").unwrap();
    let (code, v) = env.spruce(&sp, &["sparse", "set", "docs"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (4, Some("dirty_outside")), "{v}");
    assert_eq!(v["paths"], json!(["lib/core/core.txt", "lib/core/untracked.txt"]), "{v}");
    assert!(has(&sp, "lib/core/core.txt") && !has(&sp, "docs"));
    // widening is fine
    env.ok(&sp, &["sparse", "add", "docs"]);
    assert!(has(&sp, "docs/guide.txt"));
    env.ok(&sp, &["commit"]);
    env.ok(&sp, &["sparse", "set", "docs"]);
    assert!(!has(&sp, "lib/core"));

    let v = env.ok(&sp, &["sparse", "disable"]);
    assert_eq!(v["sparse"], false);
    for p in ["api/server.txt", "web/page.txt", "lib/extra/extra.txt", "lib/core/untracked.txt"] {
        assert!(has(&sp, p), "{p}");
    }
    assert_eq!(env.ok(&sp, &["status"])["sparse"], Value::Null);
    let (code, v) = env.spruce(&sp, &["sparse", "add", "api"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("not_sparse")), "{v}");
}

#[test]
fn new_worktrees_inherit_the_sparse_paths() {
    let env = Env::new();
    let (_a, url) = setup(&env);
    let sp = env.root.join("sp");
    env.ok(&env.root, &["clone", &url, "sp", "--path", "api"]);

    let v = env.ok(&sp, &["start", "--worktree", "Inherits"]);
    let d = PathBuf::from(v["dir"].as_str().unwrap());
    assert_eq!(v["sparse"]["paths"], json!(["api"]), "{v:#}");
    assert!(has(&d, "api/server.txt") && has(&d, "README.md") && !has(&d, "web"));
    assert_eq!(env.git(&d, &["status", "--porcelain"]), "");

    let v = env.ok(&sp, &["worktree", "add", "--full", "Everything"]);
    let d = PathBuf::from(v["dir"].as_str().unwrap());
    assert_eq!(v["sparse"], Value::Null, "{v:#}");
    assert!(has(&d, "web/page.txt") && has(&d, "lib/extra/extra.txt"));
    assert_eq!(env.git(&d, &["status", "--porcelain"]), "");
    // the worktree it was made from stays sparse
    assert!(!has(&sp, "web"));

    let v = env.ok(&sp, &["agent", "run", "--no-launch", "--path", "lib/core", "Core", "task"]);
    let d = PathBuf::from(v["dir"].as_str().unwrap());
    assert_eq!(v["sparse"]["paths"], json!(["lib/core"]), "{v:#}");
    assert!(has(&d, "lib/core/core.txt") && has(&d, "lib/top.txt") && !has(&d, "lib/extra") && !has(&d, "api"));
    assert_eq!(env.git(&d, &["status", "--porcelain"]), "");
    // a task there: the commit keeps everything outside the cone
    std::fs::write(d.join("lib/core/core.txt"), "core 2\n").unwrap();
    env.ok(&d, &["commit"]);
    let names = env.git(&d, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(names.contains("web/page.txt") && names.contains("api/v1/routes.txt"), "{names}");
    let v = env.ok(&d, &["start", "--worktree", "--full", "From core"]);
    assert!(has(Path::new(v["dir"].as_str().unwrap()), "web/page.txt"));

    let (code, v) = env.spruce(&sp, &["start", "--worktree", "--path", "README.md", "Bad"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("not_a_directory")), "{v}");
}

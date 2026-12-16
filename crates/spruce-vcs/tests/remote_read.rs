//! `spruce ls` and `spruce cat`: of this repository, and with `--remote` of a bare repository by file URL through
//! the partial-clone cache (outside any repository, a mark, a branch, a commit, a binary file, the cache reused,
//! blobs fetched on demand, concurrent calls, errors).

mod common;
use common::*;

const BINARY: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x01\x02\xff";

/// Run spruce with the cache at `cache`: (exit code, raw stdout).
fn raw(env: &Env, dir: &Path, cache: &Path, args: &[&str]) -> (i32, Vec<u8>) {
    let out = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), dir, args)
        .env("SPRUCE_CACHE_DIR", cache)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (out.status.code().unwrap_or(-1), out.stdout)
}

/// The same with `--json`: (exit code, document).
fn json(env: &Env, dir: &Path, cache: &Path, args: &[&str]) -> (i32, Value) {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    let (code, out) = raw(env, dir, cache, &a);
    (code, serde_json::from_slice(&out).unwrap_or(Value::Null))
}

fn ok(env: &Env, dir: &Path, cache: &Path, args: &[&str]) -> Value {
    let (code, v) = json(env, dir, cache, args);
    assert_eq!(code, 0, "spruce {args:?}: {v:#}");
    v
}

/// Paths of the entries, without spruce's own (`.spruce/`, `.gitattributes`).
fn paths(v: &Value) -> Vec<String> {
    let all = v["entries"].as_array().unwrap_or_else(|| panic!("{v:#}"));
    all.iter().map(|e| e["path"].as_str().unwrap().to_string()).filter(|p| !p.starts_with('.')).collect()
}

fn entry<'a>(v: &'a Value, path: &str) -> &'a Value {
    v["entries"].as_array().unwrap().iter().find(|e| e["path"] == json!(path)).unwrap_or_else(|| panic!("{v:#}"))
}

/// Cache directories (without lock files).
fn caches(cache: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(cache.join("remote")) else { return vec![] };
    rd.map(|e| e.unwrap().path()).collect()
}

/// A repository `a` on `remote.git` (serving partial fetches): main with `README.md`, `src/lib.rs`,
/// `assets/logo.png` (binary); mark `prod` at that commit; then main gains a change to `README.md`; and a pushed
/// task branch `feature` that adds `feature.txt`.
fn setup(env: &Env) -> (PathBuf, PathBuf) {
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let (a, remote) = (env.root.join("a"), env.root.join("remote.git"));
    env.git(&remote, &["config", "uploadpack.allowFilter", "true"]);
    env.ok(&a, &["start", "--name", "files", "files"]);
    std::fs::write(a.join("README.md"), "v1\n").unwrap();
    std::fs::create_dir_all(a.join("src")).unwrap();
    std::fs::write(a.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
    std::fs::create_dir_all(a.join("assets")).unwrap();
    std::fs::write(a.join("assets/logo.png"), BINARY).unwrap();
    env.ok(&a, &["finish", "--desc", "Files"]);
    env.ok(&a, &["merge", "files"]);
    env.ok(&a, &["mark", "create", "prod"]);
    env.ok(&a, &["start", "--name", "readme", "readme"]);
    std::fs::write(a.join("README.md"), "v2\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Readme v2"]);
    env.ok(&a, &["merge", "readme"]);
    env.ok(&a, &["start", "--name", "feature", "feature"]);
    std::fs::write(a.join("feature.txt"), "wip\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    (a, remote)
}

#[test]
fn remote_reads_outside_a_repository() {
    let env = Env::new();
    let (a, remote) = setup(&env);
    let url = format!("file://{}", remote.display());
    let cache = env.root.join("cache");
    let out = env.root.join("outside");
    std::fs::create_dir_all(&out).unwrap();

    // ls: the root of main, then a directory, then everything
    let v = ok(&env, &out, &cache, &["ls", "--remote", &url]);
    assert_eq!(v["rev"], json!("main"), "{v:#}");
    assert_eq!(v["ref"], json!("refs/heads/main"));
    assert_eq!(v["commit"], json!(env.git(&a, &["rev-parse", "origin/main"])));
    assert_eq!(paths(&v), ["README.md", "assets", "src"]);
    let readme = entry(&v, "README.md");
    assert_eq!(
        (readme["mode"].as_str(), readme["type"].as_str(), readme["size"].as_u64()),
        (Some("100644"), Some("blob"), Some(3))
    );
    assert_eq!((entry(&v, "assets")["type"].as_str(), &entry(&v, "assets")["size"]), (Some("tree"), &Value::Null));
    assert_eq!(caches(&cache).len(), 1, "one cache, no lock left behind");
    let dir = caches(&cache).remove(0);

    // only the blobs read so far are in the cache: the rest come on demand
    let lib_id = env.git(&a, &["rev-parse", "origin/main:src/lib.rs"]);
    let present = |id: &str| {
        env.cmd("git", &dir, &["cat-file", "-e", id])
            .env("GIT_DIR", &dir)
            .env("GIT_NO_LAZY_FETCH", "1")
            .status()
            .unwrap()
            .success()
    };
    assert!(present(&env.git(&a, &["rev-parse", "origin/main:README.md"])));
    assert!(!present(&lib_id), "src/lib.rs was fetched without being read");
    let v = ok(&env, &out, &cache, &["ls", "--remote", &url, "main", "src"]);
    assert_eq!(paths(&v), ["src/lib.rs"]);
    assert_eq!(v["entries"][0]["size"], json!(14));
    assert!(present(&lib_id));
    let v = ok(&env, &out, &cache, &["ls", "--remote", &url, "-r"]);
    assert_eq!(paths(&v), ["README.md", "assets/logo.png", "src/lib.rs"]);
    let v = ok(&env, &out, &cache, &["ls", "--remote", &url, "main:assets/logo.png"]);
    assert_eq!(v["entries"][0]["size"], json!(BINARY.len()));

    // cat: text, a mark, a branch, a commit, HEAD
    let (code, bytes) = raw(&env, &out, &cache, &["cat", "--remote", &url, "main:README.md"]);
    assert_eq!((code, bytes.as_slice()), (0, b"v2\n".as_slice()));
    let (_, bytes) = raw(&env, &out, &cache, &["cat", "--remote", &url, "README.md"]);
    assert_eq!(bytes, b"v2\n", "PATH alone is main");
    let v = ok(&env, &out, &cache, &["cat", "--remote", &url, "marks/prod:README.md"]);
    assert_eq!((v["content"].as_str(), v["encoding"].as_str()), (Some("v1\n"), Some("utf-8")), "{v:#}");
    assert_eq!(v["ref"], json!("refs/marks/prod"));
    assert_eq!(v["binary"], json!(false));
    let v = ok(&env, &out, &cache, &["cat", "--remote", &url, "feature:feature.txt"]);
    assert_eq!(v["content"], json!("wip\n"));
    assert_eq!(v["ref"], json!("refs/heads/feature"));
    let first = env.git(&a, &["rev-parse", "origin/main~1"]);
    let v = ok(&env, &out, &cache, &["cat", "--remote", &url, &format!("{first}:README.md")]);
    assert_eq!((v["content"].as_str(), &v["ref"]), (Some("v1\n"), &Value::Null));
    let v = ok(&env, &out, &cache, &["cat", "--remote", &url, &format!("{}:README.md", &first[..10])]);
    assert_eq!(v["commit"], json!(first));

    // a binary file: raw bytes, base64 in JSON
    let (code, bytes) = raw(&env, &out, &cache, &["cat", "--remote", &url, "main:assets/logo.png"]);
    assert_eq!((code, bytes.as_slice()), (0, BINARY));
    let v = ok(&env, &out, &cache, &["cat", "--remote", &url, "main:assets/logo.png"]);
    assert_eq!(v["binary"], json!(true));
    assert_eq!(v["encoding"], json!("base64"));
    assert_eq!(v["content"], json!("iVBORw0KGgoAAQL/"));
    assert_eq!(v["size"], json!(BINARY.len()));

    // errors: unknown ref and path (2), a directory (2), an unreachable remote (6)
    let (code, v) = json(&env, &out, &cache, &["cat", "--remote", &url, "nope:README.md"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_ref")), "{v:#}");
    let (code, v) = json(&env, &out, &cache, &["cat", "--remote", &url, "main:nope.txt"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_path")), "{v:#}");
    let (code, v) = json(&env, &out, &cache, &["ls", "--remote", &url, "main", "nope"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_path")), "{v:#}");
    let (code, v) = json(&env, &out, &cache, &["cat", "--remote", &url, "main:src"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("is_directory")), "{v:#}");
    let gone = format!("file://{}", env.root.join("nope.git").display());
    let (code, v) = json(&env, &out, &cache, &["ls", "--remote", &gone]);
    assert_eq!((code, v["error"]["kind"].as_str()), (6, Some("network")), "{v:#}");
    let (code, _) = raw(&env, &out, &cache, &["cat", "--remote", &gone, "main:README.md"]);
    assert_eq!(code, 6);
    assert_eq!(caches(&cache), std::slice::from_ref(&dir), "a wrong URL leaves no cache behind");

    // the cache is reused, not cloned again: what is in it survives, and a commit it has reads with the remote gone
    std::fs::write(dir.join("marker"), "x").unwrap();
    let (code, _) = raw(&env, &out, &cache, &["cat", "--remote", &url, "main:README.md"]);
    assert_eq!(code, 0);
    assert!(dir.join("marker").is_file());
    std::fs::rename(&remote, env.root.join("moved.git")).unwrap();
    let (code, bytes) = raw(&env, &out, &cache, &["cat", "--remote", &url, &format!("{first}:src/lib.rs")]);
    assert_eq!((code, bytes.as_slice()), (0, b"pub fn f() {}\n".as_slice()));
    let (code, _) = raw(&env, &out, &cache, &["cat", "--remote", &url, "main:README.md"]);
    assert_eq!(code, 6, "a ref needs the remote");
    assert_eq!(caches(&cache), [dir]);
}

#[test]
fn local_reads_and_remote_by_name() {
    let env = Env::new();
    let (a, remote) = setup(&env);
    let cache = env.root.join("cache");
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    let b = env.root.join("b");

    // this repository: main as spruce sees it, the local task branch, a mark, a commit
    let v = ok(&env, &a, &cache, &["ls"]);
    assert_eq!(paths(&v), ["README.md", "assets", "src"]);
    assert_eq!(v["ref"], json!("refs/remotes/origin/main"));
    assert_eq!(v["remote"], Value::Null);
    let (_, bytes) = raw(&env, &a, &cache, &["cat", "main:README.md"]);
    assert_eq!(bytes, b"v2\n");
    let v = ok(&env, &a, &cache, &["cat", "feature:feature.txt"]);
    assert_eq!((v["content"].as_str(), v["ref"].as_str()), (Some("wip\n"), Some("refs/heads/feature")));
    let v = ok(&env, &a, &cache, &["cat", "marks/prod:README.md"]);
    assert_eq!(v["content"], json!("v1\n"));
    let v = ok(&env, &a, &cache, &["ls", "-r", "HEAD"]);
    assert!(paths(&v).contains(&"feature.txt".to_string()));
    let (code, bytes) = raw(&env, &a, &cache, &["cat", "assets/logo.png"]);
    assert_eq!((code, bytes.as_slice()), (0, BINARY));

    // another clone has the branch only as published
    let v = ok(&env, &b, &cache, &["cat", "feature:feature.txt"]);
    assert_eq!(v["ref"], json!("refs/remotes/origin/feature"));
    let (code, v) = json(&env, &b, &cache, &["cat", "nope:README.md"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_ref")));
    assert!(caches(&cache).is_empty(), "local reads use no cache");

    // --remote NAME: a remote of this repository; then a branch it does not have yet
    env.ok(&a, &["start", "--name", "later", "later"]);
    std::fs::write(a.join("later.txt"), "later\n").unwrap();
    env.ok(&a, &["commit", "--push"]);
    assert!(json(&env, &b, &cache, &["cat", "later:later.txt"]).0 != 0);
    let v = ok(&env, &b, &cache, &["cat", "--remote", "origin", "later:later.txt"]);
    assert_eq!(v["content"], json!("later\n"));
    assert_eq!(v["remote"], json!(format!("file://{}", remote.canonicalize().unwrap().display())));
    // the same remote by path from elsewhere: the same cache
    ok(&env, &env.root, &cache, &["ls", "--remote", "remote.git"]);
    assert_eq!(caches(&cache).len(), 1);
}

#[test]
fn concurrent_remote_reads_share_one_cache() {
    let env = Env::new();
    let (_, remote) = setup(&env);
    let url = format!("file://{}", remote.display());
    let cache = env.root.join("cache");
    let children: Vec<_> = (0..6)
        .map(|i| {
            let spec = if i % 2 == 0 { "main:assets/logo.png" } else { "feature:feature.txt" };
            env.cmd(env!("CARGO_BIN_EXE_spruce"), &env.root, &["cat", "--remote", &url, spec])
                .env("SPRUCE_CACHE_DIR", &cache)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for (i, c) in children.into_iter().enumerate() {
        let out = c.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let want: &[u8] = if i % 2 == 0 { BINARY } else { b"wip\n" };
        assert_eq!(out.stdout, want);
    }
    assert_eq!(caches(&cache).len(), 1, "one cache, no temporary directories or locks left");
}

//! Both merge drivers in a bare repository under `git merge-tree --write-tree`, the way programs such as the CM
//! train merge: `spruce merge-driver install` writes only git config there, the attributes come from a tree
//! (`--attr-source` or `attr.tree`), and lock files take their sides from `SPRUCE_MERGE_OURS`/`SPRUCE_MERGE_THEIRS`.
//! Skipped (with a message) when git is older than 2.43.

mod common;
use common::*;

/// git ≥ 2.43 (`attr.tree`).
fn git_ok() -> bool {
    let out = Command::new("git").arg("--version").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let v: Vec<u32> =
        text.split_whitespace().nth(2).unwrap_or_default().split('.').take(2).map(|n| n.parse().unwrap_or(0)).collect();
    let ok = v.as_slice() >= [2, 43].as_slice();
    if !ok {
        eprintln!("{}: git < 2.43, skipped", text.trim());
    }
    ok
}

/// Tools run with the test's HOME; keep rustup and cargo homes pointing at the real ones.
fn tool_env(c: &mut Command) -> &mut Command {
    let home = std::env::var("HOME").unwrap_or_default();
    let get = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| format!("{home}/{d}"));
    c.env("RUSTUP_HOME", get("RUSTUP_HOME", ".rustup")).env("CARGO_HOME", get("CARGO_HOME", ".cargo"))
}

fn write(dir: &Path, files: &[(&str, String)]) {
    for (p, text) in files {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
}

const ATTRS: &str = "*.rs merge=spruce-code\n*.py merge=spruce-code\n*.toml merge=spruce-code\nCargo.lock \
                     merge=spruce-lock\n";

fn crate_toml(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
}

/// The manifest: x, y, z, then the branch's own dependency at the end. Both branches append at the same spot, so
/// Cargo.toml conflicts as text and only the structural driver (TOML key by key) merges it. The lock driver's inner
/// merge-tree must merge it the same way, or it refuses ("Cargo.toml conflicts") and the lock merges as text: a
/// regenerated lock proves the inner merge-tree saw the outer attributes.
fn manifest(dep: Option<&str>) -> String {
    let mut v = vec!["x", "y", "z"];
    v.extend(dep);
    let d: String = v.iter().map(|d| format!("{d} = {{ path = \"{d}\" }}\n")).collect();
    format!("{}\n[dependencies]\n{d}", crate_toml("fx"))
}

/// Rust and Python sources with three one-line functions: `one` and `two` return the given values, `three` is
/// fixed; changes to `one` and `two` touch adjacent lines, so a line merge conflicts.
fn sources(one: &str, two: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "src/lib.rs",
            format!(
                "pub fn one() -> i32 {{ {one} }}\npub fn two() -> i32 {{ {two} }}\npub fn three() -> i32 {{ 3 }}\n"
            ),
        ),
        ("tools/app.py", format!("def one(): return {one}\ndef two(): return {two}\ndef three(): return 3\n")),
    ]
}

/// A bare repository `bare.git` with the drivers installed, and branches `main` (base), `A` and `B` pushed into it
/// from a work repository. A changes `one` to `a_one`, B changes `two` to `b_two` (or, with `same`, `one` to
/// `b_one`); each adds its own path dependency to Cargo.toml and Cargo.lock.
struct Fixture {
    env: Env,
    bare: PathBuf,
    work: PathBuf,
    base: String,
}

fn fixture(same: bool) -> Fixture {
    let env = Env::new();
    let bare = env.root.join("bare.git");
    env.git(&env.root, &["init", "-q", "--bare", "bare.git"]);
    let v = env.ok(&bare, &["merge-driver", "install"]);
    assert_eq!(v["bare"], json!(true), "{v:#}");
    assert_eq!(v["attributes_added"], json!([]), "{v:#}");
    assert_eq!(v["configured"], json!(true), "{v:#}");
    assert!(!bare.join(".gitattributes").exists());
    for (d, cmd) in [("spruce-lock", "lock"), ("spruce-code", "code")] {
        let line = env.git(&bare, &["config", &format!("merge.{d}.driver")]);
        assert!(line.ends_with(&format!("' merge-driver {cmd} %O %A %B %P")), "{line}");
    }

    let w = env.root.join("w");
    env.git(&env.root, &["init", "-q", "w"]);
    let mut files: Vec<(&str, String)> =
        vec![(".gitattributes", ATTRS.into()), (".gitignore", "target/\n".into()), ("Cargo.toml", manifest(None))];
    let pkgs: Vec<(String, String)> = ["a", "b", "x", "y", "z"]
        .iter()
        .flat_map(|n| [(format!("{n}/Cargo.toml"), crate_toml(n)), (format!("{n}/src/lib.rs"), String::new())])
        .collect();
    files.extend(pkgs.iter().map(|(p, t)| (p.as_str(), t.clone())));
    files.extend(sources("1", "2"));
    write(&w, &files);
    let lock = |dep| {
        write(&w, &[("Cargo.toml", manifest(dep))]);
        let out = tool_env(&mut env.cmd("cargo", &w, &["update", "-w", "--offline"])).output().unwrap();
        assert!(out.status.success(), "cargo: {}", String::from_utf8_lossy(&out.stderr));
    };
    lock(None);
    env.git(&w, &["add", "-A"]);
    env.git(&w, &["commit", "-qm", "base"]);
    let base = env.git(&w, &["rev-parse", "HEAD"]);
    for (branch, dep, one, two) in
        [("A", "a", "a_one", "2"), ("B", "b", if same { "b_one" } else { "1" }, if same { "2" } else { "b_two" })]
    {
        env.git(&w, &["checkout", "-q", "-b", branch, &base]);
        write(&w, &sources(one, two));
        lock(Some(dep));
        let text = std::fs::read_to_string(w.join("Cargo.lock")).unwrap();
        assert!(text.contains(&format!("name = \"{dep}\"")), "{text}");
        env.git(&w, &["commit", "-qam", branch]);
    }
    env.git(&w, &["push", "-q", bare.to_str().unwrap(), &format!("{base}:refs/heads/main"), "A", "B"]);
    Fixture { env, bare, work: w, base }
}

/// `git <pre> merge-tree --write-tree A B` in the bare repository with the lock sides set: (exit code, stdout).
fn merge_tree(f: &Fixture, pre: &[&str]) -> (i32, String, String) {
    let mut args: Vec<&str> = pre.to_vec();
    args.extend(["merge-tree", "--write-tree", "--name-only", "A", "B"]);
    let out = tool_env(&mut f.env.cmd("git", &f.bare, &args))
        .env("SPRUCE_MERGE_OURS", "A")
        .env("SPRUCE_MERGE_THEIRS", "B")
        .output()
        .unwrap();
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), s(&out.stdout), s(&out.stderr))
}

fn show(f: &Fixture, tree: &str, path: &str) -> String {
    f.env.git(&f.bare, &["show", &format!("{tree}:{path}")])
}

fn both_land(pre: &[&str]) {
    if !git_ok() {
        return;
    }
    let f = fixture(false);
    // without attributes (none in a bare repository) git merges by lines: both sources and the lock conflict
    let plain = f.env.cmd("git", &f.bare, &["merge-tree", "--write-tree", "--name-only", "A", "B"]).output().unwrap();
    let listed = String::from_utf8_lossy(&plain.stdout).into_owned();
    assert_eq!(plain.status.code(), Some(1), "{listed}");
    for p in ["src/lib.rs", "tools/app.py", "Cargo.toml", "Cargo.lock"] {
        assert!(listed.lines().any(|l| l == p), "{p} conflicts as text: {listed}");
    }

    let pre: Vec<String> = pre.iter().map(|a| a.replace("<base>", &f.base)).collect();
    let pre: Vec<&str> = pre.iter().map(String::as_str).collect();
    let (code, out, err) = merge_tree(&f, &pre);
    assert_eq!(code, 0, "merge-tree: {out}\n{err}");
    let tree = out.lines().next().unwrap();
    let rs = show(&f, tree, "src/lib.rs");
    assert!(rs.contains("a_one") && rs.contains("b_two") && !rs.contains("<<<<<<<"), "{rs}");
    let py = show(&f, tree, "tools/app.py");
    assert!(py.contains("a_one") && py.contains("b_two") && !py.contains("<<<<<<<"), "{py}");
    let toml = show(&f, tree, "Cargo.toml");
    assert!(toml.contains("a = { path = \"a\" }") && toml.contains("b = { path = \"b\" }"), "{toml}");
    let lock = show(&f, tree, "Cargo.lock");
    assert!(lock.contains("name = \"a\"") && lock.contains("name = \"b\"") && !lock.contains("<<<<<<<"), "{lock}");
    assert!(err.contains("Cargo.lock: regenerated with `cargo update -w`"), "{err}");
}

#[test]
fn merge_tree_with_attr_source_lands_both_sides() {
    both_land(&["--attr-source=<base>"]);
}

#[test]
fn merge_tree_with_attr_tree_lands_both_sides() {
    both_land(&["-c", "attr.tree=<base>"]);
}

#[test]
fn a_conflict_in_one_function_gives_standard_markers() {
    if !git_ok() {
        return;
    }
    let f = fixture(true);
    let attr = format!("attr.tree={}", f.base);
    let (code, out, err) = merge_tree(&f, &["-c", &attr]);
    assert_eq!(code, 1, "merge-tree: {out}\n{err}");
    let mut lines = out.lines();
    let tree = lines.next().unwrap();
    let conflicted: Vec<&str> = lines.take_while(|l| !l.is_empty()).collect();
    for p in ["src/lib.rs", "tools/app.py"] {
        assert!(conflicted.contains(&p), "{p} not in {conflicted:?}");
        let text = show(&f, tree, p);
        let starts =
            |m: &str| text.lines().filter(|l| l.starts_with(m) && !l.starts_with(&format!("{m}{}", &m[..1]))).count();
        assert_eq!((starts("<<<<<<<"), starts("======="), starts(">>>>>>>")), (1, 1, 1), "{p}:\n{text}");
        assert!(text.contains("a_one") && text.contains("b_one"), "{text}");
    }
    // the dependencies still land: the lock is no conflict
    assert!(!conflicted.contains(&"Cargo.lock"), "{conflicted:?}");
    let lock = show(&f, tree, "Cargo.lock");
    assert!(lock.contains("name = \"a\"") && lock.contains("name = \"b\""), "{lock}");

    // without SPRUCE_MERGE_OURS/THEIRS the lock merges as text, with a note
    let out = f
        .env
        .cmd("git", &f.bare, &["-c", &attr, "merge-tree", "--write-tree", "--name-only", "A", "B"])
        .output()
        .unwrap();
    let (listed, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(1), "{listed}\n{err}");
    assert!(listed.lines().any(|l| l == "Cargo.lock"), "{listed}");
    assert!(
        err.contains("Cargo.lock: conflict merge (the two sides of the merge are unknown (no SPRUCE_MERGE_OURS"),
        "{err}"
    );
}

#[test]
fn a_second_install_changes_nothing() {
    if !git_ok() {
        return;
    }
    let env = Env::new();
    env.git(&env.root, &["init", "-q", "--bare", "bare.git"]);
    env.git(&env.root, &["init", "-q", "work"]);
    let bare = env.root.join("bare.git");
    let work = env.root.join("work");
    let snap = |config: &Path, attrs: &Path| (std::fs::read(config).unwrap(), std::fs::read(attrs).ok());

    let v = env.ok(&bare, &["merge-driver", "install"]);
    assert_eq!(v["bare"], json!(true), "{v:#}");
    let before = snap(&bare.join("config"), &bare.join(".gitattributes"));
    assert_eq!(before.1, None);
    let v = env.ok(&bare, &["merge-driver", "install"]);
    assert_eq!(v["attributes_added"], json!([]), "{v:#}");
    assert_eq!(snap(&bare.join("config"), &bare.join(".gitattributes")), before);

    let v = env.ok(&work, &["merge-driver", "install"]);
    assert_eq!(v["bare"], json!(false), "{v:#}");
    assert!(!v["attributes_added"].as_array().unwrap().is_empty(), "{v:#}");
    let before = snap(&work.join(".git/config"), &work.join(".gitattributes"));
    assert!(before.1.is_some());
    let v = env.ok(&work, &["merge-driver", "install"]);
    assert_eq!(v["attributes_added"], json!([]), "{v:#}");
    assert_eq!(snap(&work.join(".git/config"), &work.join(".gitattributes")), before);
}

/// In a repository with a work tree, `git merge` (no `GIT_ATTR_SOURCE`, no `attr.tree`) reads the work tree's
/// .gitattributes: the lock driver's inner merge-tree must see them too, or Cargo.toml (merged structurally by the
/// outer merge) conflicts there and the lock is not regenerated.
#[test]
fn git_merge_in_a_work_tree_regenerates_the_lock() {
    if !git_ok() {
        return;
    }
    let f = fixture(false);
    let w = &f.work;
    let v = f.env.ok(w, &["merge-driver", "install", "--no-attributes"]);
    assert_eq!(v["bare"], json!(false), "{v:#}");
    f.env.git(w, &["checkout", "-q", "A"]);
    let out = tool_env(&mut f.env.cmd("git", w, &["merge", "--no-edit", "B"])).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "git merge: {}\n{err}", String::from_utf8_lossy(&out.stdout));
    let toml = std::fs::read_to_string(w.join("Cargo.toml")).unwrap();
    assert!(toml.contains("a = { path = \"a\" }") && toml.contains("b = { path = \"b\" }"), "{toml}");
    let lock = std::fs::read_to_string(w.join("Cargo.lock")).unwrap();
    assert!(lock.contains("name = \"a\"") && lock.contains("name = \"b\"") && !lock.contains("<<<<<<<"), "{lock}");
    assert!(err.contains("Cargo.lock: regenerated with `cargo update -w`"), "{err}");
}

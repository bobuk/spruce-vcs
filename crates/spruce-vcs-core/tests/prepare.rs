//! `Repo::prepare_worktree`: a new worktree made ready by its language's rule, one fixture project per rule.

use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::ops::{branch, setup};
use spruce_vcs_core::prepare::{self, CloneMethod, Rule};
use spruce_vcs_core::{Identity, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn opts() -> Options {
    Options {
        identity: Some(Identity { name: "Runner".into(), email: "runner@example.com".into(), signing_key: None }),
        git_env: vec![
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            // no fsmonitor daemon for test repositories
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            ("GIT_CONFIG_KEY_0".into(), "core.fsmonitor".into()),
            ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ],
        ..Options::default()
    }
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// A local-main repository holding `files` on main, plus whatever `warm` puts in the main worktree (ignored caches);
/// then a task worktree, prepared. Returns (repo, worktree dir, report).
fn fixture(tmp: &Path, files: &[(&str, &str)], warm: impl Fn(&Path)) -> (Repo, PathBuf, prepare::Prepared) {
    let dir = tmp.join("proj");
    setup::init(
        dir.clone(),
        None,
        None,
        DEFAULT_CONFIG,
        Options { main: Some(spruce_vcs_core::Main::Local("main".into())), ..opts() },
    )
    .unwrap();
    let repo = Repo::open(&dir, opts()).unwrap();
    for (p, text) in files {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    repo.git.run(&["add", "-A"]).unwrap();
    repo.git.run(&["commit", "-q", "-m", "fixture"]).unwrap();
    // local main: HEAD is detached at main after init
    repo.git.run(&["update-ref", "refs/heads/main", "HEAD"]).unwrap();
    warm(&dir);
    let repo = Repo::open(&dir, opts()).unwrap();
    // `start --worktree` prepares the worktree: the same path a user or `agent run` takes
    let out = branch::start(&repo, vec!["task".into()], Some("task".into()), true, None).unwrap();
    let wt = PathBuf::from(out.data["dir"].as_str().expect("worktree path"));
    let report = serde_json::from_value(out.data["prepared"].clone()).unwrap();
    let wrepo = Repo::open(&wt, opts()).unwrap();
    (wrepo, wt, report)
}

fn step<'a>(p: &'a prepare::Prepared, rule: &str) -> &'a prepare::Step {
    p.steps.iter().find(|s| s.rule == rule).unwrap_or_else(|| panic!("no {rule} step in {p:#?}"))
}

fn under(p: &prepare::Prepared, limit: u64) {
    eprintln!("prepared in {} ms: {:?}", p.ms, p.steps.iter().map(|s| (&s.rule, s.ms)).collect::<Vec<_>>());
    assert!(Duration::from_millis(p.ms as u64) < Duration::from_secs(limit), "took {} ms: {p:#?}", p.ms);
}

#[test]
fn uv_project_syncs_instead_of_copying_venv() {
    if !have("uv") {
        eprintln!("uv not installed: skipped");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (_, wt, p) = fixture(
        tmp.path(),
        &[
            (".gitignore", ".venv/\n"),
            (
                "pyproject.toml",
                "[project]\nname = \"fx\"\nversion = \"0.1.0\"\ndependencies = []\n\n[tool.uv]\npackage = false\n",
            ),
        ],
        |d| {
            std::fs::create_dir_all(d.join(".venv")).unwrap();
            std::fs::write(d.join(".venv/main-only"), "absolute paths of the main worktree").unwrap();
        },
    );
    let s = step(&p, "uv");
    assert!(s.ok, "{p:#?}");
    assert_eq!(s.action, "uv sync");
    assert!(wt.join(".venv/pyvenv.cfg").is_file(), "a venv of its own");
    assert!(!wt.join(".venv/main-only").exists(), "never a copy of the main worktree's .venv");
    assert!(p.cloned.is_empty());
    under(&p, 5);
}

#[test]
fn node_project_clones_node_modules() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, wt, p) = fixture(
        tmp.path(),
        &[(".gitignore", "node_modules/\n"), ("package.json", "{\"name\":\"fx\",\"version\":\"1.0.0\"}\n")],
        |d| {
            std::fs::create_dir_all(d.join("node_modules/left-pad")).unwrap();
            std::fs::write(d.join("node_modules/left-pad/index.js"), "module.exports = 1").unwrap();
        },
    );
    let s = step(&p, "node");
    assert!(s.ok, "{p:#?}");
    assert_eq!(s.action, "cloned node_modules/");
    if cfg!(target_os = "macos") {
        assert_eq!(s.method, Some(CloneMethod::Clonefile));
    }
    assert_eq!(p.fell_back_to_copy, s.method == Some(CloneMethod::Copy));
    assert_eq!(std::fs::read_to_string(wt.join("node_modules/left-pad/index.js")).unwrap(), "module.exports = 1");
    assert_eq!(p.cloned, ["node_modules"]);
    under(&p, 5);
}

#[test]
fn node_project_without_anything_to_clone_reports_and_goes_on() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, wt, p) = fixture(tmp.path(), &[("package.json", "{\"name\":\"fx\"}\n")], |_| {});
    let s = step(&p, "node");
    assert!(!s.ok && s.note.as_deref().unwrap().contains("no node_modules"), "{p:#?}");
    assert!(wt.join("package.json").is_file(), "the worktree is there all the same");
}

#[test]
fn gemfile_project_installs_into_a_shared_bundle_path() {
    if !have("bundle") {
        eprintln!("bundler not installed: skipped");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (repo, wt, p) = fixture(tmp.path(), &[(".gitignore", ".bundle/\n"), ("Gemfile", "# no gems\n")], |_| {});
    let s = step(&p, "bundler");
    let shared = repo.common_dir.join("spruce/bundle");
    assert!(s.action.contains(&shared.display().to_string()), "{p:#?}");
    assert!(s.ok, "{p:#?}");
    let cfg = std::fs::read_to_string(wt.join(".bundle/config")).unwrap();
    assert!(cfg.contains("BUNDLE_PATH") && cfg.contains("spruce/bundle"), "{cfg}");
    under(&p, 5);
}

#[test]
fn go_project_needs_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, _, p) =
        fixture(tmp.path(), &[("go.mod", "module example.com/fx\n\ngo 1.22\n"), ("main.go", "package main\n")], |_| {});
    let s = step(&p, "go");
    assert!(s.ok && s.action.starts_with("nothing to do"), "{p:#?}");
    assert_eq!(p.steps.len(), 1);
    under(&p, 5);
}

#[test]
fn cargo_project_clones_target_from_the_warm_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, wt, p) = fixture(
        tmp.path(),
        &[
            (".gitignore", "target/\n"),
            ("Cargo.toml", "[package]\nname = \"fx\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            ("src/main.rs", "fn main() {}\n"),
        ],
        |d| {
            std::fs::create_dir_all(d.join("target/debug/deps")).unwrap();
            for i in 0..200 {
                std::fs::write(d.join(format!("target/debug/deps/lib{i}.rlib")), vec![i as u8; 4096]).unwrap();
            }
        },
    );
    let s = step(&p, "cargo");
    assert!(s.ok && s.action == "cloned target/", "{p:#?}");
    assert_eq!(std::fs::read_dir(wt.join("target/debug/deps")).unwrap().count(), 200);
    assert_eq!(p.cloned, ["target"]);
    under(&p, 30);
}

#[test]
fn other_projects_run_the_configured_command() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = DEFAULT_CONFIG.replace("prepare = \"\"", "prepare = \"echo ready > prepared.txt\"");
    assert_ne!(cfg, DEFAULT_CONFIG);
    let (_, wt, p) = fixture(tmp.path(), &[(".spruce/config.toml", &cfg), ("Makefile", "all:\n")], |_| {});
    let s = step(&p, "command");
    assert!(s.ok, "{p:#?}");
    assert_eq!(std::fs::read_to_string(wt.join("prepared.txt")).unwrap(), "ready\n");
    // a failing command is reported, not raised
    let repo = Repo::open(&wt, opts()).unwrap();
    let bad = repo.prepare_worktree(&wt, Some(&[Rule::Command("echo nope >&2; exit 3".into())]));
    assert!(!bad.steps[0].ok && bad.steps[0].note.as_deref() == Some("nope"), "{bad:#?}");
}

#[test]
fn configured_rules_replace_detection() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = DEFAULT_CONFIG.replace("rules = []", "rules = [\"go\"]");
    let (_, _, p) =
        fixture(tmp.path(), &[(".spruce/config.toml", &cfg), ("package.json", "{}\n"), ("Cargo.toml", "")], |_| {});
    assert_eq!(p.steps.iter().map(|s| s.rule.as_str()).collect::<Vec<_>>(), ["go"]);
    assert_eq!(prepare::detect(Path::new(env!("CARGO_MANIFEST_DIR"))), [Rule::Cargo]);
}

#[test]
fn plain_copy_works_when_cloning_cannot() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("a");
    std::fs::create_dir_all(src.join("x/y")).unwrap();
    std::fs::write(src.join("x/y/f"), "f").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("y/f", src.join("x/link")).unwrap();
    prepare::copy_dir(&src, &tmp.path().join("b")).unwrap();
    assert_eq!(std::fs::read_to_string(tmp.path().join("b/x/y/f")).unwrap(), "f");
    #[cfg(unix)]
    assert_eq!(std::fs::read_link(tmp.path().join("b/x/link")).unwrap(), Path::new("y/f"));
}

#[test]
fn snapshots_leave_out_caches_unless_committed() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, wt, _) = fixture(tmp.path(), &[("vendor/lib.rb", "committed"), ("app.py", "x")], |_| {});
    for f in ["node_modules/a/i.js", "web/.next/cache", "pkg/__pycache__/m.pyc", ".venv/bin/python", "vendor/new.rb"] {
        let p = wt.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }
    std::fs::write(wt.join("app.py"), "y").unwrap();
    let e = repo
        .journal_record(spruce_vcs_core::Step {
            session: "snap".into(),
            kind: "tool".into(),
            worktree: Some(wt.clone()),
            ..spruce_vcs_core::Step::default()
        })
        .unwrap();
    let files = repo.git.run(&["ls-tree", "-r", "--name-only", e.snapshot.as_deref().unwrap()]).unwrap();
    assert!(files.lines().any(|f| f == "app.py"));
    assert!(files.lines().any(|f| f == "vendor/new.rb"), "vendor is committed here: snapshotted\n{files}");
    for gone in ["node_modules", ".next", "__pycache__", ".venv"] {
        assert!(!files.contains(gone), "{gone} in the snapshot:\n{files}");
    }
}

/// The path rules (decision d-0015): a new worktree gets the main one's ignored `cache` folders cloned and its
/// ignored `local` files (`.env`) copied; `hidden` and unclassed ignored paths stay behind.
#[test]
fn path_classes_give_a_new_worktree_its_caches_and_local_files() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, wt, p) = fixture(
        tmp.path(),
        &[
            (".gitignore", ".env*\n!.env.example\ntarget/\n.venv/\nbuild/\nmodels/\n"),
            (".env.example", "TOKEN=\n"),
            ("config/app.toml", "x = 1\n"),
            (".spruce/config.toml", "[paths]\nrules = [\"cache models/\"]\n"),
        ],
        |d| {
            for (f, text) in [
                (".env", "TOKEN=main"),
                ("config/.env.local", "DB=main"),
                ("target/debug/app", "bin"),
                ("models/big.bin", "weights"),
                (".venv/bin/python", "absolute paths"),
                ("build/out.o", "o"),
                ("elsewhere/.env", "outside the tree git checks out"),
            ] {
                std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
                std::fs::write(d.join(f), text).unwrap();
            }
        },
    );
    assert_eq!(std::fs::read_to_string(wt.join(".env")).unwrap(), "TOKEN=main");
    assert_eq!(std::fs::read_to_string(wt.join("config/.env.local")).unwrap(), "DB=main");
    assert_eq!(std::fs::read_to_string(wt.join("target/debug/app")).unwrap(), "bin");
    assert_eq!(std::fs::read_to_string(wt.join("models/big.bin")).unwrap(), "weights", "the project's own rule");
    assert!(!wt.join(".venv").exists() && !wt.join("build").exists(), "hidden and unclassed paths stay");
    assert!(!wt.join("elsewhere").exists(), "no folder is made for a local file");
    let mut cloned = p.cloned.clone();
    cloned.sort();
    assert_eq!(cloned, ["models", "target"], "{p:#?}");
    let mut copied = p.copied.clone();
    copied.sort();
    assert_eq!(copied, [".env", "config/.env.local"], "{p:#?}");
    under(&p, 5);
}

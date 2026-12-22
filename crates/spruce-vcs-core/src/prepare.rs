//! Make a new worktree ready to build and test: the dependency environment and build caches of its language.
//!
//! | Project | Preparation |
//! |---|---|
//! | `pyproject.toml` / `uv.lock` | `.venv` is never copied (it holds absolute paths); `uv sync` with uv's shared cache, else a venv and `pip install -e .` |
//! | `package.json` | clone `node_modules` from the main worktree (clonefile / reflink / copy), else `pnpm install --offline` |
//! | `Gemfile` | `bundle install` into one `BUNDLE_PATH` shared by all worktrees |
//! | `go.mod` | nothing: `GOCACHE` and `GOMODCACHE` are per machine and safe to share |
//! | `Cargo.toml` | clone `target/` from the main worktree (keeps `RUSTC_WRAPPER=sccache` working: nothing is changed) |
//! | other | `worktree.prepare = "<command>"` |
//!
//! Rules come from `worktree.rules` in the config, else from the files in the tree. Nothing here fails the
//! worktree: every step reports what it did, and a clone that the filesystem cannot do falls back to a copy.

use crate::repo::Repo;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// `uv sync`
    Uv,
    /// A `.venv` and `pip install -e .` (Python without uv)
    Pip,
    /// `node_modules` cloned from the main worktree, else `pnpm install --offline`
    Node,
    /// `bundle install` with a shared `BUNDLE_PATH`
    Bundler,
    /// Nothing to do
    Go,
    /// `target/` cloned from the main worktree
    Cargo,
    /// A shell command (`worktree.prepare`)
    Command(String),
}

impl Rule {
    pub fn parse(s: &str) -> Option<Rule> {
        Some(match s.trim() {
            "uv" | "python" => Rule::Uv,
            "pip" => Rule::Pip,
            "node" | "npm" | "pnpm" => Rule::Node,
            "bundler" | "ruby" | "bundle" => Rule::Bundler,
            "go" => Rule::Go,
            "cargo" | "rust" => Rule::Cargo,
            _ => return None,
        })
    }

    pub fn name(&self) -> &str {
        match self {
            Rule::Uv => "uv",
            Rule::Pip => "pip",
            Rule::Node => "node",
            Rule::Bundler => "bundler",
            Rule::Go => "go",
            Rule::Cargo => "cargo",
            Rule::Command(_) => "command",
        }
    }
}

/// How a directory was cloned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloneMethod {
    /// `clonefile(2)`: one syscall, copy-on-write (APFS)
    Clonefile,
    /// `cp --reflink`/`cp -c`: copy-on-write per file
    Reflink,
    /// A plain copy: the filesystem has no copy-on-write
    Copy,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub rule: String,
    /// What was done, e.g. `uv sync`, `cloned node_modules`, `nothing to do`.
    pub action: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<CloneMethod>,
    pub ms: u128,
    /// Why it failed or fell back (the end of the tool's output).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Prepared {
    pub steps: Vec<Step>,
    /// Directories cloned from the main worktree.
    pub cloned: Vec<String>,
    /// Paths of class `local` (see `paths.rs`) copied from the main worktree: `.env` and the like; a folder ends
    /// with `/`.
    #[serde(default)]
    pub copied: Vec<String>,
    /// True when a clone had to fall back to a plain copy.
    pub fell_back_to_copy: bool,
    pub ms: u128,
}

/// The rules a tree asks for, from its files.
pub fn detect(dir: &Path) -> Vec<Rule> {
    let has = |f: &str| dir.join(f).is_file();
    let mut rules = vec![];
    if has("pyproject.toml") || has("uv.lock") {
        rules.push(Rule::Uv);
    }
    if has("package.json") {
        rules.push(Rule::Node);
    }
    if has("Gemfile") {
        rules.push(Rule::Bundler);
    }
    if has("go.mod") {
        rules.push(Rule::Go);
    }
    if has("Cargo.toml") {
        rules.push(Rule::Cargo);
    }
    rules
}

/// The rules for a worktree: `worktree.rules` from the config (`[]`: detect from files), then `worktree.prepare`.
pub fn rules_for(repo: &Repo, dir: &Path) -> Vec<Rule> {
    let cfg = &repo.config.worktree;
    let mut rules: Vec<Rule> =
        if cfg.rules.is_empty() { detect(dir) } else { cfg.rules.iter().filter_map(|r| Rule::parse(r)).collect() };
    if !cfg.prepare.trim().is_empty() {
        rules.push(Rule::Command(cfg.prepare.clone()));
    }
    rules
}

/// Prepare the worktree at `dir` (a worktree of `repo`) by `rules`, with `src` as the warm worktree to clone
/// caches from.
pub fn prepare_worktree(repo: &Repo, dir: &Path, src: &Path, rules: &[Rule]) -> Prepared {
    let t = Instant::now();
    let mut p = Prepared::default();
    for r in rules {
        let s = Instant::now();
        let mut step = match r {
            Rule::Uv => uv(repo, dir),
            Rule::Pip => pip(dir),
            Rule::Node => node(src, dir, &mut p),
            Rule::Bundler => bundler(repo, dir),
            Rule::Go => done("go", "nothing to do: GOCACHE and GOMODCACHE are shared", true, None),
            Rule::Cargo => clone_cache("cargo", src, dir, "target", &mut p),
            Rule::Command(c) => {
                let safe: &[_] = if repo.is_safe() { &[(crate::safe::ENV, "1")] } else { &[] };
                run("command", dir, "sh", &["-c", c], safe, c)
            }
        };
        step.ms = s.elapsed().as_millis();
        p.steps.push(step);
    }
    p.ms = t.elapsed().as_millis();
    p
}

fn done(rule: &str, action: &str, ok: bool, note: Option<String>) -> Step {
    Step { rule: rule.into(), action: action.into(), ok, method: None, ms: 0, note }
}

fn tool(name: &str) -> bool {
    Command::new(name).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Run a tool in the worktree; its output goes to the step's note when it fails.
fn run(rule: &str, dir: &Path, prog: &str, args: &[&str], env: &[(&str, &str)], action: &str) -> Step {
    let mut c = Command::new(prog);
    c.args(args).current_dir(dir).stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    match c.output() {
        Ok(o) if o.status.success() => done(rule, action, true, None),
        Ok(o) => {
            let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            let tail: Vec<&str> = text.lines().rev().take(5).collect();
            done(rule, action, false, Some(tail.into_iter().rev().collect::<Vec<_>>().join("\n")))
        }
        Err(e) => done(rule, action, false, Some(format!("cannot run {prog}: {e}"))),
    }
}

fn uv(repo: &Repo, dir: &Path) -> Step {
    if !tool("uv") {
        let mut s = pip(dir);
        s.rule = "uv".into();
        s.note = Some(format!("uv is not installed; {}", s.note.unwrap_or_else(|| "used pip".into())));
        return s;
    }
    let _ = repo; // the cache is uv's own, shared by every project on the machine
    run("uv", dir, "uv", &["sync", "--quiet"], &[], "uv sync")
}

fn pip(dir: &Path) -> Step {
    let py = if tool("python3") { "python3" } else { "python" };
    let venv = run("pip", dir, py, &["-m", "venv", ".venv"], &[], "python -m venv .venv");
    if !venv.ok {
        return venv;
    }
    let pip = dir.join(".venv/bin/pip");
    run("pip", dir, &pip.to_string_lossy(), &["install", "--quiet", "-e", "."], &[], "pip install -e .")
}

fn node(src: &Path, dir: &Path, p: &mut Prepared) -> Step {
    if src.join("node_modules").is_dir() {
        return clone_cache("node", src, dir, "node_modules", p);
    }
    if dir.join("pnpm-lock.yaml").is_file() && tool("pnpm") {
        return run("node", dir, "pnpm", &["install", "--offline", "--silent"], &[], "pnpm install --offline");
    }
    done("node", "nothing to clone", false, Some("no node_modules in the main worktree and no pnpm lock".into()))
}

/// Gems go to one directory for every worktree (`<common git dir>/spruce/bundle`), written into the worktree's
/// `.bundle/config` so that `bundle exec` there finds them.
fn bundler(repo: &Repo, dir: &Path) -> Step {
    let shared = repo.common_dir.join("spruce/bundle");
    if let Err(e) = std::fs::create_dir_all(&shared).and_then(|_| std::fs::create_dir_all(dir.join(".bundle"))) {
        return done("bundler", "bundle install", false, Some(e.to_string()));
    }
    let cfg = format!("---\nBUNDLE_PATH: \"{}\"\n", shared.display());
    if let Err(e) = std::fs::write(dir.join(".bundle/config"), cfg) {
        return done("bundler", "bundle install", false, Some(e.to_string()));
    }
    let path = shared.to_string_lossy().into_owned();
    let mut s = run("bundler", dir, "bundle", &["install", "--quiet"], &[("BUNDLE_PATH", &path)], "bundle install");
    s.action = format!("bundle install (BUNDLE_PATH {path})");
    s
}

fn clone_cache(rule: &str, src: &Path, dir: &Path, name: &str, p: &mut Prepared) -> Step {
    let (from, to) = (src.join(name), dir.join(name));
    if canonical(src) == canonical(dir) {
        return done(rule, "the main worktree itself", true, None);
    }
    if !from.is_dir() {
        return done(rule, &format!("no {name}/ to clone yet"), true, None);
    }
    if to.exists() {
        return done(rule, &format!("{name}/ is already there"), true, None);
    }
    match clone_dir(&from, &to) {
        Ok(m) => {
            p.cloned.push(name.to_string());
            if m == CloneMethod::Copy {
                p.fell_back_to_copy = true;
            }
            let note = (m == CloneMethod::Copy).then(|| "no copy-on-write here: copied".to_string());
            Step { method: Some(m), ..done(rule, &format!("cloned {name}/"), true, note) }
        }
        Err(e) => done(rule, &format!("clone {name}/"), false, Some(e)),
    }
}

pub fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(target_os = "macos")]
fn clonefile_dir(src: &Path, dst: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn clonefile(src: *const std::ffi::c_char, dst: *const std::ffi::c_char, flags: u32) -> std::ffi::c_int;
    }
    let (Ok(s), Ok(d)) = (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes())) else {
        return false;
    };
    // one syscall clones the whole directory tree copy-on-write (APFS)
    unsafe { clonefile(s.as_ptr(), d.as_ptr(), 0) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn clonefile_dir(_: &Path, _: &Path) -> bool {
    false
}

/// Clone a directory copy-on-write when the filesystem can, else copy it.
pub fn clone_dir(src: &Path, dst: &Path) -> std::result::Result<CloneMethod, String> {
    if clonefile_dir(src, dst) {
        return Ok(CloneMethod::Clonefile);
    }
    let mut c = Command::new("cp");
    c.arg(if cfg!(target_os = "macos") { "-c" } else { "--reflink=always" });
    c.arg("-R").arg(src).arg(dst).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if c.status().is_ok_and(|s| s.success()) {
        return Ok(CloneMethod::Reflink);
    }
    let _ = std::fs::remove_dir_all(dst); // a half-done reflink copy
    copy_dir(src, dst).map(|_| CloneMethod::Copy).map_err(|e| format!("copy {}: {e}", src.display()))
}

/// A plain recursive copy (symlinks kept as links).
pub fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let (from, to) = (e.path(), dst.join(e.file_name()));
        let ft = e.file_type()?;
        if ft.is_dir() {
            copy_dir(&from, &to)?;
        } else if ft.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&from)?, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Folders (at any depth) kept out of journal snapshots even when `.gitignore` does not name them, unless the
/// branch tracks files in them (a committed `vendor/` or `dist/` is snapshotted as usual).
pub const SNAPSHOT_IGNORE: &[&str] = &[
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".venv",
    "node_modules",
    "dist",
    ".next",
    "target",
    "vendor",
];

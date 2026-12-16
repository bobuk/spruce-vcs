//! `spruce merge-driver lock`: two branches add different dependencies; merging them regenerates the lock file from
//! the merged manifest, so there is no conflict and the lock has both. One test per lock file; local (path) packages,
//! so no network is needed.

mod common;
use common::*;
use spruce_vcs_core::lockmerge;
use std::process::Command;

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// Tools run with the test's HOME; keep rustup and cargo homes pointing at the real ones.
fn tool_env(c: &mut Command) -> &mut Command {
    let home = std::env::var("HOME").unwrap_or_default();
    let get = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| format!("{home}/{d}"));
    c.env("RUSTUP_HOME", get("RUSTUP_HOME", ".rustup"))
        .env("CARGO_HOME", get("CARGO_HOME", ".cargo"))
        .env("GOPROXY", "off")
}

/// Renders a manifest with the given dependencies.
type Render = dyn Fn(&[&str]) -> String;

struct Case<'a> {
    lock: &'a str,
    /// Files of the base commit (manifest without the two dependencies, the local packages a and b).
    files: Vec<(String, String)>,
    /// The manifest with the given dependencies.
    manifest: (&'a str, &'a Render),
    /// The tool that writes the lock (run in the worktree).
    tool: &'a [&'a str],
    /// How the lock names a package.
    has: &'a dyn Fn(&str, &str) -> bool,
}

/// The manifest's dependencies: `a` first and `b` last when given, with x, y and z always between them, so the two
/// branches' manifest edits are apart and merge as text.
fn order(deps: &[&str]) -> Vec<&'static str> {
    let mut v = vec![];
    if deps.contains(&"a") {
        v.push("a");
    }
    v.extend(["x", "y", "z"]);
    if deps.contains(&"b") {
        v.push("b");
    }
    v
}

/// Local packages a, b, x, y, z made by `f`.
fn packages(f: impl Fn(&str) -> Vec<(String, String)>) -> Vec<(String, String)> {
    ["a", "b", "x", "y", "z"].iter().flat_map(|n| f(n)).collect()
}

fn write(dir: &Path, files: &[(&str, String)]) {
    for (p, text) in files {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
}

fn lock_with(env: &Env, dir: &Path, c: &Case, deps: &[&str]) {
    write(dir, &[(c.manifest.0, (c.manifest.1)(deps))]);
    let out = tool_env(&mut env.cmd(c.tool[0], dir, &c.tool[1..])).output().unwrap();
    assert!(
        out.status.success(),
        "{:?}: {}{}",
        c.tool,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Run spruce with the tool environment.
fn spruce(env: &Env, dir: &Path, args: &[&str]) -> (i32, Value) {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    let out = tool_env(&mut env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a)).output().unwrap();
    (out.status.code().unwrap_or(-1), serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
}

fn ok(env: &Env, dir: &Path, args: &[&str]) -> Value {
    let (code, v) = spruce(env, dir, args);
    assert_eq!(code, 0, "spruce {args:?}: {v:#}");
    v
}

fn run_case(c: Case) {
    let env = Env::new();
    let dir = env.root.join("app");
    ok(&env, &env.root, &["init", "app", "--local-main"]);
    let attrs = std::fs::read_to_string(dir.join(".gitattributes")).unwrap();
    assert!(attrs.contains(&format!("{} merge=spruce-lock", c.lock)), "{attrs}");
    assert!(env.git(&dir, &["config", "merge.spruce-lock.driver"]).contains("merge-driver lock %O %A %B %P"));

    ok(&env, &dir, &["start", "--name", "base", "base"]);
    write(&dir, &c.files.iter().map(|(p, t)| (p.as_str(), t.clone())).collect::<Vec<_>>());
    lock_with(&env, &dir, &c, &[]);
    ok(&env, &dir, &["finish", "--desc", "Base project"]);
    ok(&env, &dir, &["merge", "base"]);

    for (name, dep) in [("add-a", "a"), ("add-b", "b")] {
        ok(&env, &dir, &["start", "--name", name, name]);
        lock_with(&env, &dir, &c, &[dep]);
        let lock = std::fs::read_to_string(dir.join(c.lock)).unwrap();
        assert!((c.has)(&lock, dep) && !(c.has)(&lock, if dep == "a" { "b" } else { "a" }), "{lock}");
        ok(&env, &dir, &["finish", "--desc", &format!("Add {dep}")]);
    }
    // the two locks conflict as text: what makes the merge clean is the driver
    let side = |r: &str| {
        let f = env.root.join(format!("lock-{}", r.replace('/', "-")));
        std::fs::write(&f, env.git(&dir, &["show", &format!("{r}:{}", c.lock)]) + "\n").unwrap();
        f.to_string_lossy().into_owned()
    };
    let (o, a, b) = (side("main"), side("add-a"), side("add-b"));
    let text = env.cmd("git", &dir, &["merge-file", "-p", &a, &o, &b]).output().unwrap();
    assert_ne!(text.status.code(), Some(0), "{} merges as text anyway", c.lock);
    ok(&env, &dir, &["merge", "add-a"]);
    let v = ok(&env, &dir, &["merge", "add-b"]);
    let lock = env.git(&dir, &["show", &format!("{}:{}", v["commit"].as_str().unwrap_or("main"), c.lock)]);
    assert!((c.has)(&lock, "a") && (c.has)(&lock, "b"), "the merged lock has both:\n{lock}");
    assert!(!lock.contains("<<<<<<<"), "{lock}");
    let manifest = env.git(&dir, &["show", &format!("main:{}", c.manifest.0)]);
    assert!(manifest.contains('a') && manifest.contains('b'), "{manifest}");
}

fn pkg(name: &str) -> String {
    format!("{{\"name\":\"{name}\",\"version\":\"1.0.0\"}}\n")
}

#[test]
fn npm_package_lock() {
    if !have("npm") {
        return eprintln!("npm not installed: skipped");
    }
    run_case(npm_case());
}

fn npm_manifest(deps: &[&str]) -> String {
    let d: Vec<String> = order(deps).iter().map(|d| format!("\n    \"{d}\": \"file:./{d}\"")).collect();
    format!("{{\n  \"name\": \"fx\",\n  \"version\": \"1.0.0\",\n  \"dependencies\": {{{}\n  }}\n}}\n", d.join(","))
}

/// package.json with local `file:./…` packages; package-lock.json from `npm install --package-lock-only`.
fn npm_case() -> Case<'static> {
    Case {
        lock: "package-lock.json",
        files: packages(|n| vec![(format!("{n}/package.json"), pkg(n))]),
        manifest: ("package.json", &npm_manifest),
        tool: &["npm", "install", "--package-lock-only", "--ignore-scripts", "--no-audit", "--no-fund", "--offline"],
        has: &|lock, d| lock.contains(&format!("\"node_modules/{d}\"")),
    }
}

#[test]
fn pnpm_lock() {
    if !have("pnpm") {
        return eprintln!("pnpm not installed: skipped");
    }
    let manifest = |deps: &[&str]| {
        let d: Vec<String> = order(deps).iter().map(|d| format!("\"{d}\": \"file:./{d}\"")).collect();
        format!("{{\"name\": \"fx\", \"version\": \"1.0.0\", \"dependencies\": {{{}}}}}\n", d.join(", "))
    };
    run_case(Case {
        lock: "pnpm-lock.yaml",
        files: packages(|n| vec![(format!("{n}/package.json"), pkg(n))]),
        manifest: ("package.json", &manifest),
        tool: &["pnpm", "install", "--lockfile-only", "--ignore-scripts", "--offline"],
        has: &|lock, d| lock.contains(&format!("file:{d}")),
    });
}

fn py(name: &str) -> String {
    format!(
        "[project]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[build-system]\nrequires = [\"hatchling\"]\nbuild-backend = \"hatchling.build\"\n"
    )
}

#[test]
fn uv_lock() {
    if !have("uv") {
        return eprintln!("uv not installed: skipped");
    }
    let manifest = |deps: &[&str]| {
        let d: Vec<String> = order(deps).iter().map(|d| format!("\n    \"{d}\",")).collect();
        format!(
            "[project]\nname = \"fx\"\nversion = \"0.1.0\"\nrequires-python = \">=3.9\"\ndependencies = [{}\n]\n\n[tool.uv]\npackage = false\n\n[tool.uv.sources]\n{}",
            d.concat(),
            ["a", "b", "x", "y", "z"].map(|n| format!("{n} = {{ path = \"{n}\" }}\n")).concat()
        )
    };
    run_case(Case {
        lock: "uv.lock",
        files: packages(|n| vec![(format!("{n}/pyproject.toml"), py(n))]),
        manifest: ("pyproject.toml", &manifest),
        tool: &["uv", "lock", "--offline"],
        has: &|lock, d| lock.contains(&format!("name = \"{d}\"")),
    });
}

#[test]
fn poetry_lock() {
    if !have("poetry") {
        return eprintln!("poetry not installed: skipped");
    }
    let manifest = |deps: &[&str]| {
        let d: Vec<String> = order(deps).iter().map(|d| format!("{d} = {{ path = \"{d}\" }}\n")).collect();
        format!(
            "[tool.poetry]\nname = \"fx\"\nversion = \"0.1.0\"\ndescription = \"\"\nauthors = []\npackage-mode = false\n\n[tool.poetry.dependencies]\npython = \">=3.9\"\n{}",
            d.concat()
        )
    };
    run_case(Case {
        lock: "poetry.lock",
        files: packages(|n| vec![(format!("{n}/pyproject.toml"), py(n))]),
        manifest: ("pyproject.toml", &manifest),
        tool: &["poetry", "lock"],
        has: &|lock, d| lock.contains(&format!("name = \"{d}\"")),
    });
}

fn gemspec(name: &str) -> String {
    format!(
        "Gem::Specification.new do |s|\n  s.name = \"{name}\"\n  s.version = \"1.0.0\"\n  s.summary = \"{name}\"\n  s.authors = [\"x\"]\n  s.files = []\nend\n"
    )
}

#[test]
fn bundler_gemfile_lock() {
    if !have("bundle") {
        return eprintln!("bundler not installed: skipped");
    }
    let manifest = |deps: &[&str]| {
        order(deps).iter().map(|d| format!("gem \"{d}\", path: \"{d}\"\n")).collect::<String>() + "# gems\n"
    };
    run_case(Case {
        lock: "Gemfile.lock",
        files: packages(|n| vec![(format!("{n}/{n}.gemspec"), gemspec(n))]),
        manifest: ("Gemfile", &manifest),
        tool: &["bundle", "lock", "--local"],
        has: &|lock, d| lock.contains(&format!("    {d} (1.0.0)")),
    });
}

fn crate_toml(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
}

#[test]
fn cargo_lock() {
    if !have("cargo") {
        return eprintln!("cargo not installed: skipped");
    }
    run_case(cargo_case());
}

fn cargo_manifest(deps: &[&str]) -> String {
    let d: Vec<String> = order(deps).iter().map(|d| format!("{d} = {{ path = \"{d}\" }}\n")).collect();
    format!("{}\n[dependencies]\n{}", crate_toml("fx"), d.concat())
}

/// Cargo.toml with local path crates; Cargo.lock from `cargo update -w`.
fn cargo_case() -> Case<'static> {
    Case {
        lock: "Cargo.lock",
        files: packages(|n| {
            vec![(format!("{n}/Cargo.toml"), crate_toml(n)), (format!("{n}/src/lib.rs"), String::new())]
        })
        .into_iter()
        .chain([("src/main.rs".to_string(), "fn main() {}\n".to_string()), (".gitignore".into(), "target/\n".into())])
        .collect(),
        manifest: ("Cargo.toml", &cargo_manifest),
        tool: &["cargo", "update", "-w", "--offline"],
        has: &|lock, d| lock.contains(&format!("name = \"{d}\"")),
    }
}

/// `spruce merge-driver code` on a lock file hands it to the lock driver at once (`lockmerge::is_lock_file` at the
/// top of `code_driver`): the result equals the lock driver's byte for byte, and it is not merged as JSON or TOML.
/// `attr` is what `git check-attr merge` gives for the lock in a fresh `spruce init` repository; the driver is called
/// directly either way, as the handoff goes by file name.
fn code_driver_hands_over(c: Case, attr: &str, tool: &str) {
    let env = Env::new();
    let dir = env.root.join("app");
    ok(&env, &env.root, &["init", "app", "--local-main"]);
    let check = env.git(&dir, &["check-attr", "merge", c.lock]);
    assert_eq!(check, format!("{}: merge: {attr}", c.lock));

    ok(&env, &dir, &["start", "--name", "base", "base"]);
    write(&dir, &c.files.iter().map(|(p, t)| (p.as_str(), t.clone())).collect::<Vec<_>>());
    lock_with(&env, &dir, &c, &[]);
    ok(&env, &dir, &["finish", "--desc", "Base project"]);
    ok(&env, &dir, &["merge", "base"]);
    for (name, dep) in [("add-a", "a"), ("add-b", "b")] {
        ok(&env, &dir, &["start", "--name", name, name]);
        lock_with(&env, &dir, &c, &[dep]);
        ok(&env, &dir, &["finish", "--desc", &format!("Add {dep}")]);
    }
    // the work tree is on main, as for a merge of the two branches into it
    env.git(&dir, &["switch", "-q", "main"]);

    // O/A/B of the lock, one set of copies per driver (each driver writes its result over A)
    let show = |r: &str| env.cmd("git", &dir, &["show", &format!("{r}:{}", c.lock)]).output().unwrap().stdout;
    let (o, a, b) = (show("main"), show("add-a"), show("add-b"));
    assert!((c.has)(&String::from_utf8_lossy(&a), "a") && !(c.has)(&String::from_utf8_lossy(&a), "b"));
    let run = |driver: &str| {
        let tmp = env.root.join(format!("in-{driver}"));
        std::fs::create_dir_all(&tmp).unwrap();
        let p = |n: &str| tmp.join(n).to_string_lossy().into_owned();
        for (n, t) in [("O", &o), ("A", &a), ("B", &b)] {
            std::fs::write(p(n), t).unwrap();
        }
        let args = ["merge-driver", driver, &p("O"), &p("A"), &p("B"), c.lock];
        let out = tool_env(&mut env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &args))
            .env(lockmerge::OURS_ENV, "add-a")
            .env(lockmerge::THEIRS_ENV, "add-b")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(0), "merge-driver {driver}: {stderr}");
        (std::fs::read(p("A")).unwrap(), stderr)
    };
    let (code, code_err) = run("code");
    let (lock, _) = run("lock");
    assert!(code == lock, "the code driver's result differs from the lock driver's");
    let text = String::from_utf8_lossy(&code);
    assert!((c.has)(&text, "a") && (c.has)(&text, "b"), "the merged lock has both:\n{text}");
    assert!(!text.contains("<<<<<<<"), "{text}");
    assert!(code_err.contains(&format!("regenerated with `{tool}")), "{code_err}");
    assert!(!code_err.contains("merged by declarations"), "{code_err}");
}

/// `*.json merge=spruce-code` comes after `package-lock.json merge=spruce-lock` in .gitattributes, so git runs the
/// code driver on the lock: it must hand the file to the lock driver.
#[test]
fn code_driver_hands_package_lock_over() {
    if !have("npm") {
        return eprintln!("npm not installed: skipped");
    }
    code_driver_hands_over(npm_case(), "spruce-code", "npm install");
}

/// No CODE_FILES pattern catches Cargo.lock (`*.toml` does not, there is no `*.lock`), so git runs the lock driver;
/// the code driver still hands the file over when called on it, by file name.
#[test]
fn code_driver_hands_cargo_lock_over() {
    if !have("cargo") {
        return eprintln!("cargo not installed: skipped");
    }
    code_driver_hands_over(cargo_case(), "spruce-lock", "cargo update -w");
}

#[test]
fn go_sum_takes_the_union_of_lines() {
    let env = Env::new();
    let dir = env.root.join("app");
    ok(&env, &env.root, &["init", "app", "--local-main"]);
    let line = |m: &str| format!("example.com/{m} v1.0.0 h1:{m}AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n");
    let gomod = |deps: &[&str]| {
        let r: String = order(deps).iter().map(|d| format!("require example.com/{d} v1.0.0\n")).collect();
        format!("module example.com/fx\n\ngo 1.22\n\n{r}")
    };
    ok(&env, &dir, &["start", "--name", "base", "base"]);
    // code that imports the modules, so `go mod tidy` needs them (and cannot fetch them: GOPROXY=off)
    let main_go = "package main\n\nimport (\n\t_ \"example.com/a\"\n\t_ \"example.com/b\"\n)\n\nfunc main() {}\n";
    write(&dir, &[("go.mod", gomod(&[])), ("go.sum", line("base")), ("main.go", main_go.into())]);
    ok(&env, &dir, &["finish", "--desc", "Base"]);
    ok(&env, &dir, &["merge", "base"]);
    for d in ["a", "b"] {
        ok(&env, &dir, &["start", "--name", d, d]);
        let sum = line("base") + &line(d);
        write(&dir, &[("go.mod", gomod(&[d])), ("go.sum", sum)]);
        ok(&env, &dir, &["finish", "--desc", &format!("Add {d}")]);
    }
    ok(&env, &dir, &["merge", "a"]);
    ok(&env, &dir, &["merge", "b"]);
    let sum = env.git(&dir, &["show", "main:go.sum"]);
    // `go mod tidy` cannot reach these made-up modules (GOPROXY=off), so the union stays
    assert_eq!(sum.trim(), (line("a") + &line("b") + &line("base")).trim(), "{sum}");
}

#[test]
fn git_merge_and_spruce_pull_use_the_driver_too() {
    if !have("npm") {
        return eprintln!("npm not installed: skipped");
    }
    let env = Env::new();
    let dir = env.root.join("app");
    ok(&env, &env.root, &["init", "app", "--local-main"]);
    let manifest = |deps: &[&str]| {
        let d: Vec<String> = order(deps).iter().map(|d| format!("\"{d}\": \"file:./{d}\"")).collect();
        format!("{{\n  \"name\": \"fx\",\n  \"dependencies\": {{\n    {}\n  }}\n}}\n", d.join(",\n    "))
    };
    let c = Case {
        lock: "package-lock.json",
        files: packages(|n| vec![(format!("{n}/package.json"), pkg(n))]),
        manifest: ("package.json", &manifest),
        tool: &["npm", "install", "--package-lock-only", "--ignore-scripts", "--no-audit", "--no-fund", "--offline"],
        has: &|lock, d| lock.contains(&format!("\"node_modules/{d}\"")),
    };
    ok(&env, &dir, &["start", "--name", "base", "base"]);
    write(&dir, &c.files.iter().map(|(p, t)| (p.as_str(), t.clone())).collect::<Vec<_>>());
    lock_with(&env, &dir, &c, &[]);
    ok(&env, &dir, &["finish", "--desc", "Base"]);
    ok(&env, &dir, &["merge", "base"]);
    ok(&env, &dir, &["start", "--name", "add-a", "add-a"]);
    lock_with(&env, &dir, &c, &["a"]);
    ok(&env, &dir, &["finish", "--desc", "Add a"]);
    ok(&env, &dir, &["start", "--name", "add-b", "add-b"]);
    lock_with(&env, &dir, &c, &["b"]);
    ok(&env, &dir, &["commit"]);
    ok(&env, &dir, &["merge", "add-a"]);
    // the open branch pulls the new main: `git merge` under spruce pull, the driver finds the sides from GITHEAD_*
    let v = ok(&env, &dir, &["pull"]);
    assert_ne!(v["conflicts"], json!(["package-lock.json"]), "{v:#}");
    let lock = std::fs::read_to_string(dir.join("package-lock.json")).unwrap();
    assert!((c.has)(&lock, "a") && (c.has)(&lock, "b") && !lock.contains("<<<<<<<"), "{lock}");
    assert!(env.git(&dir, &["status", "--porcelain"]).is_empty());
}

#[test]
fn without_the_two_sides_a_conflicting_lock_is_left_as_a_conflict() {
    let env = Env::new();
    let dir = env.root.join("x");
    std::fs::create_dir_all(&dir).unwrap();
    for (n, t) in [("O", "base\n"), ("A", "ours\n"), ("B", "theirs\n")] {
        std::fs::write(dir.join(n), t).unwrap();
    }
    let out = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["merge-driver", "lock", "O", "A", "B", "package-lock.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.is_empty());
    let a = std::fs::read_to_string(dir.join("A")).unwrap();
    assert!(a.contains("<<<<<<< ours") && a.contains("theirs"), "{a}");
    // one side unchanged: that side's lock wins without a tool
    std::fs::write(dir.join("A"), "base\n").unwrap();
    let out = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["merge-driver", "lock", "O", "A", "B", "uv.lock"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(dir.join("A")).unwrap(), "theirs\n");
}

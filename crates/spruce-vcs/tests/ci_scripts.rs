//! The scripts behind the GitHub Action (`action.yml`): `ci/verify.sh` on a shallow CI-like clone, `ci/install.sh`
//! against a release laid out on disk.

mod common;
use common::*;

/// `ci/<name>` of the repository; `None` outside the workspace (a packaged crate has no `ci/`).
fn script(name: &str) -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci").join(name);
    p.is_file().then(|| p.canonicalize().unwrap())
}

struct Run {
    code: i32,
    out: String,
    summary: String,
    outputs: String,
}

/// Run `sh ci/verify.sh` in `dir` the way the action does, with GitHub's summary and output files.
fn verify_sh(env: &Env, dir: &Path) -> Run {
    let sh = script("verify.sh").unwrap();
    let summary = env.root.join("summary.md");
    let outputs = env.root.join("outputs");
    let _ = std::fs::remove_file(&summary);
    let _ = std::fs::remove_file(&outputs);
    let o = env
        .cmd("sh", dir, &[sh.to_str().unwrap()])
        .env("SPRUCE", env!("CARGO_BIN_EXE_spruce"))
        .env("SPRUCE_VERIFY_JSON", env.root.join("verify.json"))
        .env("GITHUB_STEP_SUMMARY", &summary)
        .env("GITHUB_OUTPUT", &outputs)
        .output()
        .unwrap();
    Run {
        code: o.status.code().unwrap_or(-1),
        out: format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        summary: std::fs::read_to_string(&summary).unwrap_or_default(),
        outputs: std::fs::read_to_string(&outputs).unwrap_or_default(),
    }
}

#[test]
fn verify_script_on_a_shallow_clone() {
    if script("verify.sh").is_none() {
        return;
    }
    let env = Env::new();
    let (dev, remote, ci) = (env.root.join("dev"), env.root.join("remote.git"), env.root.join("ci"));
    std::fs::create_dir(&dev).unwrap();
    env.ok(&dev, &["init", "--create-remote", remote.to_str().unwrap()]);
    for name in ["one", "two"] {
        env.ok(&dev, &["start", "--name", name, name]);
        std::fs::write(dev.join(format!("{name}.txt")), name).unwrap();
        env.ok(&dev, &["finish", "--desc", &format!("Task {name}")]);
        env.ok(&dev, &["merge", name]);
    }

    // like actions/checkout: depth 1, no refs/spruce/*, no remote-tracking main
    let url = format!("file://{}", remote.display());
    env.git(&env.root, &["clone", "-q", "--depth", "1", &url, "ci"]);
    assert_eq!(env.git(&ci, &["rev-parse", "--is-shallow-repository"]), "true");
    assert_eq!(env.git(&ci, &["for-each-ref", "refs/spruce"]), "");

    let r = verify_sh(&env, &ci);
    assert_eq!(r.code, 0, "{}", r.out);
    assert_eq!(env.git(&ci, &["rev-parse", "--is-shallow-repository"]), "false", "the clone is deepened");
    assert!(env.git(&ci, &["for-each-ref", "refs/spruce/branches"]).contains("refs/spruce/branches/one"));
    assert!(r.out.contains("Task two") && r.out.contains("Task one"), "every landing is checked: {}", r.out);
    assert!(r.out.contains("no violations"), "{}", r.out);
    assert!(r.summary.starts_with("### spruce verify: no violations"), "{}", r.summary);
    assert!(r.summary.contains("<details><summary>Report</summary>"), "{}", r.summary);
    assert!(r.outputs.contains("violations=0\n"), "{}", r.outputs);
    let json = env.root.join("verify.json");
    assert!(r.outputs.contains(&format!("json={}\n", json.display())), "{}", r.outputs);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(v["ok"], true, "{v:#}");

    // someone pushes to main with plain git: a commit without trailers
    env.git(&dev, &["switch", "-q", "--detach", "origin/main"]);
    std::fs::write(dev.join("rogue.txt"), "rogue").unwrap();
    env.git(&dev, &["add", "rogue.txt"]);
    env.git(&dev, &["commit", "-q", "-m", "Rogue | push"]);
    env.git(&dev, &["push", "-q", "origin", "HEAD:refs/heads/main"]);

    let r = verify_sh(&env, &ci);
    assert_eq!(r.code, 1, "{}", r.out);
    assert!(r.out.contains("no_trailers"), "{}", r.out);
    assert!(r.summary.starts_with("### spruce verify: 1 violation(s)"), "{}", r.summary);
    assert!(r.summary.contains("no_trailers"), "{}", r.summary);
    assert!(r.outputs.contains("violations=1\n"), "{}", r.outputs);
    if Command::new("jq").arg("--version").output().is_ok_and(|o| o.status.success()) {
        assert!(r.summary.contains("| Rogue \\| push | `no_trailers` |"), "{}", r.summary);
        assert!(r.summary.contains("3 landing(s) on main checked, 0 mark(s)"), "{}", r.summary);
    }

    // accepted in .spruce/verify.toml on main: clean, the summary says so and lists no violation
    let rogue = env.git(&dev, &["rev-parse", "HEAD"]);
    env.ok(&dev, &["start", "--name", "accept", "accept"]);
    std::fs::create_dir_all(dev.join(".spruce")).unwrap();
    std::fs::write(dev.join(".spruce/verify.toml"), format!("[[accept]]\ncommit = \"{rogue}\"\nreason = \"r\"\n"))
        .unwrap();
    env.ok(&dev, &["finish", "--desc", "Task accept"]);
    env.ok(&dev, &["merge", "accept"]);
    let r = verify_sh(&env, &ci);
    assert_eq!(r.code, 0, "{}", r.out);
    assert!(r.summary.starts_with("### spruce verify: no violations"), "{}", r.summary);
    assert!(r.outputs.contains("violations=0\n"), "{}", r.outputs);
    if Command::new("jq").arg("--version").output().is_ok_and(|o| o.status.success()) {
        assert!(r.summary.contains("; 1 violation(s) accepted in `.spruce/verify.toml`."), "{}", r.summary);
        assert!(!r.summary.contains("| Rogue"), "{}", r.summary);
    }

    // not a repository: spruce's own error code, no count
    let plain = env.root.join("plain");
    std::fs::create_dir(&plain).unwrap();
    let r = verify_sh(&env, &plain);
    assert_eq!(r.code, 2, "{}", r.out);
    assert!(r.summary.starts_with("### spruce verify: failed (exit 2)"), "{}", r.summary);
    assert!(r.outputs.contains("violations=\n"), "{}", r.outputs);
}

#[test]
fn install_script_checks_the_release() {
    let Some(sh) = script("install.sh") else { return };
    let target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => return,
    };
    let env = Env::new();
    // a release as release.yml lays it out: download/<tag>/spruce-<tag>-<target>.tar.gz and its .sha256
    let name = format!("spruce-v9.9.9-{target}");
    let rel = env.root.join("releases/download/v9.9.9");
    std::fs::create_dir_all(rel.join(&name)).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_spruce"), rel.join(&name).join("spruce")).unwrap();
    env.git(&rel, &["--version"]); // git is here; tar and a sha256 tool are, too, wherever spruce runs
    let pack = format!(
        "tar -czf {name}.tar.gz {name} && {{ sha256sum {name}.tar.gz 2>/dev/null || shasum -a 256 {name}.tar.gz; }} > {name}.tar.gz.sha256"
    );
    assert!(env.cmd("sh", &rel, &["-c", &pack]).status().unwrap().success());

    let install = |version: &str, dest: &Path| {
        env.cmd("sh", &env.root, &[sh.to_str().unwrap(), version, dest.to_str().unwrap()])
            .env("SPRUCE_RELEASES", format!("file://{}", env.root.join("releases").display()))
            .output()
            .unwrap()
    };
    for version in ["9.9.9", "v9.9.9"] {
        let dest = env.root.join(format!("bin-{version}"));
        let o = install(version, &dest);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let v = env.cmd(dest.join("spruce").to_str().unwrap(), &env.root, &["--version"]).output().unwrap();
        assert!(String::from_utf8_lossy(&v.stdout).starts_with("spruce "));
    }

    // a release that does not exist, and an archive that does not match its checksum: nothing is installed
    let dest = env.root.join("bin-bad");
    let o = install("1.2.3", &dest);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("cannot download"), "{}", String::from_utf8_lossy(&o.stderr));
    std::fs::write(rel.join(format!("{name}.tar.gz.sha256")), format!("{}  {name}.tar.gz\n", "0".repeat(64))).unwrap();
    let o = install("9.9.9", &dest);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("checksum mismatch"), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!dest.join("spruce").exists());
}

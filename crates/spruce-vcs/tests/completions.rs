mod common;
use common::*;

fn raw(env: &Env, args: &[&str]) -> (i32, String, String) {
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &env.root, args).output().unwrap();
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), s(&out.stdout), s(&out.stderr))
}

/// `sh -n`-style syntax check with the shell itself, when it is installed.
fn syntax_ok(shell: &str, script: &str) {
    let flag = if shell == "fish" { "--no-execute" } else { "-n" };
    let Ok(mut child) = Command::new(shell).arg(flag).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn() else {
        return; // shell not installed here
    };
    use std::io::Write;
    child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{shell} rejects the script: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn completions_for_each_shell() {
    let env = Env::new();
    for (shell, marker) in [("bash", "complete -F _spruce"), ("zsh", "#compdef spruce"), ("fish", "complete -c spruce")]
    {
        let (code, script, err) = raw(&env, &["completions", shell]);
        assert_eq!(code, 0, "{shell}: {err}");
        assert!(script.contains(marker), "{shell} script lacks {marker:?}");
        // subcommands, nested subcommands and flags are all completed
        for word in ["finish", "worktree", "journal", "install", "create-remote", "completions"] {
            assert!(script.contains(word), "{shell} script does not complete {word:?}");
        }
        syntax_ok(shell, &script);
    }

    // --json wraps the script
    let (code, v) = env.spruce(&env.root, &["completions", "fish"]);
    assert_eq!(code, 0);
    assert_eq!(v["shell"], json!("fish"));
    assert!(v["script"].as_str().unwrap().contains("complete -c spruce"));

    // unknown shells are a usage error
    let (code, _, err) = raw(&env, &["completions", "tcsh"]);
    assert_eq!(code, 2);
    assert!(err.contains("possible values"), "{err}");
}

#[test]
fn version_shows_crate_version_and_commit() {
    let env = Env::new();
    for flag in ["--version", "-V"] {
        let (code, out, _) = raw(&env, &[flag]);
        assert_eq!(code, 0);
        let line = out.trim();
        let rest =
            line.strip_prefix(&format!("spruce {}", env!("CARGO_PKG_VERSION"))).unwrap_or_else(|| panic!("{line}"));
        // built from a git checkout of spruce: the commit is baked in
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let git = |args: &[&str]| {
            Command::new("git")
                .current_dir(manifest)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let own_checkout = git(&["rev-parse", "--show-toplevel"])
            .is_some_and(|t| Path::new(&t).canonicalize().ok() == manifest.canonicalize().ok());
        if own_checkout && std::env::var_os("SPRUCE_GIT_COMMIT").is_none() {
            let commit = rest.strip_prefix(" (").and_then(|r| r.strip_suffix(')')).unwrap_or_else(|| panic!("{line}"));
            assert!(commit.len() >= 7 && commit.chars().all(|c| c.is_ascii_hexdigit()), "{line}");
            assert!(git(&["rev-parse", "HEAD"]).unwrap().starts_with(commit), "{line} is not HEAD");
        } else {
            assert!(rest.is_empty() || (rest.starts_with(" (") && rest.ends_with(')')), "{line}");
        }
    }
}

#[test]
fn install_script_is_valid_sh() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    let out = Command::new("sh").arg("-n").arg(&script).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new("sh").arg(&script).arg("--bogus").output().unwrap();
    assert_eq!(out.status.code(), Some(2), "unknown arguments must fail before building anything");
}

/// The command reference must keep up with the CLI: every visible subcommand is documented.
#[test]
fn the_reference_has_every_command() {
    let env = Env::new();
    let page =
        |f: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs").join(f)).unwrap();
    let reference = page("commands.md") + &page("github.md");
    let commands = |args: &[&str]| -> Vec<String> {
        let (code, help, _) = raw(&env, args);
        assert_eq!(code, 0);
        help.lines()
            .skip_while(|l| *l != "Commands:")
            .skip(1)
            .take_while(|l| l.starts_with("  "))
            .filter_map(|l| l.split_whitespace().next().map(String::from))
            .filter(|c| c != "help")
            .collect()
    };
    let top = commands(&["--help"]);
    assert!(top.len() > 20, "{top:?}");
    let mut missing = vec![];
    for c in &top {
        let mut names = vec![format!("spruce {c}")];
        let sub = commands(&[c, "--help"]);
        names.extend(sub.iter().map(|s| format!("spruce {c} {s}")));
        missing.extend(names.into_iter().filter(|n| !reference.contains(n.as_str())));
    }
    assert!(missing.is_empty(), "docs/commands.md does not have: {missing:?}");
}

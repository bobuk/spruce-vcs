//! Human output is coloured in a terminal or with `--color always`; never in pipes by default, never in JSON.

mod common;
use common::*;

fn run(env: &Env, dir: &Path, args: &[&str], no_color: bool) -> (String, String) {
    let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args);
    c.env_remove("NO_COLOR").env_remove("CLICOLOR_FORCE");
    if no_color {
        c.env("NO_COLOR", "1");
    }
    let o = c.output().unwrap();
    (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

#[test]
fn colour_only_where_it_belongs() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["start", "--name", "t1", "t1"]);
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    env.ok(&dir, &["finish", "--desc", "Add a"]);
    env.ok(&dir, &["merge", "t1"]);

    let (out, _) = run(&env, &dir, &["branch", "list", "--all"], false);
    assert!(!out.contains('\x1b') && out.contains("merged"), "a pipe gets plain text: {out:?}");
    let (out, err) = run(&env, &dir, &["--color", "always", "log"], false);
    assert!(out.contains("\x1b[33m") && out.contains("\x1b[36m[t1]\x1b[0m"), "{out:?}");
    assert!(err.is_empty() || err.contains('\x1b'));
    let (out, _) = run(&env, &dir, &["--color", "always", "branch", "list", "--all"], false);
    assert!(out.contains("\x1b[35mmerged\x1b[0m"), "{out:?}");
    // errors and hints on stderr
    let (_, err) = run(&env, &dir, &["--color", "always", "branch", "show", "nope"], false);
    assert!(err.starts_with("\x1b[1;31merror:\x1b[0m"), "{err:?}");
    // JSON is never coloured; --color never and NO_COLOR win over a terminal
    let (out, _) = run(&env, &dir, &["--json", "--color", "always", "log"], false);
    assert!(!out.contains('\x1b'));
    serde_json::from_str::<Value>(&out).unwrap();
    let (out, _) = run(&env, &dir, &["--color", "never", "log"], false);
    assert!(!out.contains('\x1b'));
    let (out, _) = run(&env, &dir, &["log"], true);
    assert!(!out.contains('\x1b'));
}

//! `spruce explain PATH`: the class of a path and the rule behind it (decision d-0015); `spruce doctor` on tracked
//! secrets.

mod common;
use common::*;

#[test]
fn explain_names_the_class_the_rule_and_where_it_comes_from() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(a.join("src")).unwrap();
    std::fs::write(a.join(".gitignore"), ".env\ntarget/\n").unwrap();
    std::fs::write(a.join("src/main.rs"), "fn main() {}\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    let config =
        "[paths]\nrules = [\n  \"source dev.env\",\n  \"hidden scratch/\",\n]\n[worktree]\ncopy = [\"models\"]\n";
    std::fs::write(a.join(".spruce/config.toml"), config).unwrap();
    std::fs::write(a.join(".env"), "TOKEN=x").unwrap();

    let v = env.ok(&a, &["explain", ".env"]);
    assert_eq!((v["class"].as_str(), v["rule"]["pattern"].as_str()), (Some("local"), Some("secret")), "{v}");
    assert_eq!(v["rule"]["origin"]["kind"], "built_in");
    assert_eq!(
        (v["ignored"].as_bool(), v["copied"].as_bool(), v["snapshotted"].as_bool()),
        (Some(true), Some(true), Some(false))
    );

    let v = env.ok(&a, &["explain", "dev.env"]);
    assert_eq!(v["class"], "source");
    assert_eq!(v["rule"]["origin"], json!({ "kind": "config", "file": ".spruce/config.toml", "line": 3 }));

    // a folder's rule decides for what is below it; relative to the current directory
    std::fs::create_dir_all(a.join("scratch")).unwrap();
    let v = env.ok(&a.join("scratch"), &["explain", "notes/today.md"]);
    assert_eq!(
        (v["path"].as_str(), v["class"].as_str(), v["at"].as_str()),
        (Some("scratch/notes/today.md"), Some("hidden"), Some("scratch"))
    );

    let v = env.ok(&a, &["explain", "models/"]);
    assert_eq!((v["class"].as_str(), v["is_dir"].as_bool()), (Some("cache"), Some(true)));
    assert_eq!(v["rule"]["origin"], json!({ "kind": "old_key", "key": "worktree.copy" }));

    let v = env.ok(&a, &["explain", "src/main.rs"]);
    assert_eq!((v["class"].as_str(), v["tracked"].as_bool()), (Some("source"), Some(true)));
    assert!(v["rule"].is_null());

    // the human form
    let o = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["explain", "target/debug"]).output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(
        text.contains("target/debug: cache") && text.contains("rule: cache target/ on target/ (built-in)"),
        "{text}"
    );

    let (code, v) = env.spruce(&a, &["explain", "../elsewhere"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("outside_worktree")), "{v}");
    std::fs::write(a.join(".spruce/config.toml"), "[paths]\nrules = [\"secret .env\"]\n").unwrap();
    let (code, v) = env.spruce(&a, &["explain", ".env"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_path_rule")), "{v}");
}

#[test]
fn doctor_warns_about_tracked_secrets() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(a.join("certs")).unwrap();
    std::fs::write(a.join("certs/server.key"), "-----BEGIN PRIVATE KEY-----").unwrap();
    std::fs::write(a.join(".env.example"), "TOKEN=").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    let v = env.ok(&a, &["doctor"]);
    assert_eq!(v["tracked_secrets"], json!([{ "path": "certs/server.key", "rule": "local secret (built-in)" }]), "{v}");
    let v = env.ok(&a, &["explain", "certs/server.key"]);
    assert_eq!(
        (v["class"].as_str(), v["tracked"].as_bool(), v["snapshotted"].as_bool()),
        (Some("local"), Some(true), Some(true))
    );
    assert_eq!(v["recommended_next_commands"][0], "git rm --cached -- certs/server.key");
}

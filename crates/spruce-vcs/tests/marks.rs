//! Marks: `spruce mark create/move/rollback/pause/resume/log/show/list/delete`, both refs in one compare-and-swap
//! push, races between clones, `spruce verify` of marks, `spruce op undo`, local main.

mod common;
use common::*;

/// Land a one-file task on main.
fn land(env: &Env, dir: &Path, name: &str) -> String {
    env.ok(dir, &["start", "--name", name, name]);
    std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
    env.ok(dir, &["finish", "--desc", &format!("Task {name}")]);
    env.ok(dir, &["merge", name])["commit"].as_str().unwrap().to_string()
}

fn err(v: &Value) -> &str {
    v["error"]["kind"].as_str().unwrap_or("")
}

/// A ref on the remote (bare repository at `remote`), or "" when it is not there.
fn remote_ref(env: &Env, remote: &Path, r: &str) -> String {
    let out = env.cmd("git", remote, &["rev-parse", "-q", "--verify", r]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// git with stdin.
fn git_input(env: &Env, dir: &Path, args: &[&str], input: &str) -> String {
    use std::io::Write;
    let mut c = env.cmd("git", dir, args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Write a meta commit for mark `name` with plain git: `mark.toml` of the current one with another target.
fn forge(env: &Env, dir: &Path, name: &str, target: &str, msg: &str) -> String {
    let meta = env.git(dir, &["rev-parse", &format!("refs/spruce/marks/{name}")]);
    let toml = env.git(dir, &["cat-file", "-p", &format!("{meta}:mark.toml")]);
    let old = toml.lines().find_map(|l| l.strip_prefix("target = ")).unwrap().trim_matches('"').to_string();
    let blob = git_input(env, dir, &["hash-object", "-w", "--stdin"], &(toml.replace(&old, target) + "\n"));
    let tree = git_input(env, dir, &["mktree"], &format!("100644 blob {blob}\tmark.toml\n"));
    env.git(dir, &["commit-tree", &tree, "-p", &meta, "-p", target, "-m", msg])
}

#[test]
fn marks_move_forward_roll_back_pause_log_and_delete() {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let (a, b, remote) = (env.root.join("a"), env.root.join("b"), env.root.join("remote.git"));
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    let first = env.git(&a, &["rev-parse", "origin/main"]);
    let second = land(&env, &a, "one");

    // create
    let v = env.ok(&a, &["mark", "create", "prod", "--at", "main~1", "--paths", "api", "web/"]);
    assert_eq!(v["mark"]["target"], json!(first), "{v:#}");
    assert_eq!(v["mark"]["paths"], json!(["api", "web"]));
    assert_eq!(v["mark"]["behind"], json!(1));
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), first);
    let (code, v) = env.spruce(&a, &["mark", "create", "prod"]);
    assert_eq!((code, err(&v)), (2, "mark_exists"), "{v:#}");
    for bad in ["bad name", "a/b", "x..y", "-x"] {
        let (code, v) = env.spruce(&a, &["mark", "create", "--", bad]);
        assert_eq!((code, err(&v)), (2, "bad_mark_name"), "{bad}: {v:#}");
    }
    env.ok(&a, &["start", "--name", "wip", "wip"]);
    std::fs::write(a.join("wip.txt"), "wip").unwrap();
    env.ok(&a, &["commit", "--push"]);
    let (code, v) = env.spruce(&a, &["mark", "create", "staging", "--at", "wip"]);
    assert_eq!((code, err(&v)), (2, "not_on_main"), "{v:#}");
    let (code, v) = env.spruce(&a, &["mark", "create", "staging", "--at", "nosuchrev"]);
    assert_eq!((code, err(&v)), (2, "unknown_commit"), "{v:#}");

    // the other clone sees it; plain `spruce mark` and `spruce marks` list
    for args in [&["mark", "list"][..], &["mark"], &["marks"]] {
        let l = env.ok(&b, args);
        assert_eq!(l["marks"].as_array().unwrap().len(), 1, "{l:#}");
        assert_eq!(l["marks"][0]["name"], "prod");
        assert_eq!(l["marks"][0]["title"], "Initial import");
        assert_eq!(l["marks"][0]["behind"], json!(1));
    }
    assert_eq!(env.git(&b, &["rev-parse", "marks/prod"]), first, "git checkout marks/prod works");

    // move: forward only, same commit a no-op
    let v = env.ok(&b, &["mark", "move", "prod"]);
    assert_eq!(
        (v["from"].as_str(), v["to"].as_str(), v["changed"].as_bool()),
        (Some(&*first), Some(&*second), Some(true))
    );
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), second);
    let v = env.ok(&a, &["mark", "move", "prod"]);
    assert_eq!(v["changed"], json!(false));
    let (code, v) = env.spruce(&a, &["mark", "move", "prod", &first]);
    assert_eq!((code, err(&v)), (5, "not_forward"), "{v:#}");
    assert!(v["recommended_next_commands"][0].as_str().unwrap().starts_with("spruce mark rollback prod"));
    let (code, v) = env.spruce(&a, &["mark", "move", "prod", "wip"]);
    assert_eq!((code, err(&v)), (2, "not_on_main"), "{v:#}");

    // rollback: strictly back
    let v = env.ok(&a, &["mark", "rollback", "prod", "main~1", "--reason", "broke login"]);
    assert_eq!(v["to"], json!(first), "{v:#}");
    for to in ["main~1", "main"] {
        let (code, v) = env.spruce(&a, &["mark", "rollback", "prod", to]);
        assert_eq!((code, err(&v)), (5, "not_backward"), "{to}: {v:#}");
    }

    // pause / resume
    let v = env.ok(&b, &["mark", "pause", "prod", "--reason", "freeze"]);
    assert_eq!((v["mark"]["paused"].as_bool(), v["changed"].as_bool()), (Some(true), Some(true)));
    assert_eq!(env.ok(&b, &["mark", "pause", "prod"])["changed"], json!(false));
    let (code, v) = env.spruce(&a, &["mark", "move", "prod"]);
    assert_eq!((code, err(&v)), (5, "mark_paused"), "{v:#}");
    assert_eq!(v["recommended_next_commands"], json!(["spruce mark resume prod"]));
    assert_eq!(env.ok(&a, &["mark", "list"])["marks"][0]["paused_reason"], "freeze");
    env.ok(&a, &["mark", "resume", "prod"]);
    assert_eq!(env.ok(&a, &["mark", "resume", "prod"])["changed"], json!(false));
    env.ok(&a, &["mark", "move", "prod"]);

    // log and show
    let v = env.ok(&b, &["mark", "log", "prod", "deployed", "to", "eu-1"]);
    assert_eq!(v["text"], "deployed to eu-1");
    let (code, v) = env.spruce(&b, &["mark", "log", "prod", " "]);
    assert_eq!((code, err(&v)), (2, "no_text"), "{v:#}");
    let s = env.ok(&a, &["mark", "show", "prod"]);
    let kinds: Vec<&str> = s["events"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["log", "move", "resume", "pause", "rollback", "move", "create"], "{s:#}");
    let ev = &s["events"];
    assert_eq!((ev[0]["text"].as_str(), ev[0]["target"].as_str()), (Some("deployed to eu-1"), Some(&*second)));
    assert_eq!(ev[3]["text"], "freeze");
    assert_eq!(ev[4]["text"], "broke login");
    assert_eq!(ev[4]["target"], json!(first));
    assert_eq!(ev[6]["message"], json!(format!("create {first}")));
    assert_eq!(ev[0]["author"], "Tester <t@example.com>");
    assert!(env.git(&a, &["log", "-1", "--format=%P", "refs/spruce/marks/prod"]).ends_with(&second), "parents");
    let (code, v) = env.spruce(&a, &["mark", "show", "nope"]);
    assert_eq!((code, err(&v)), (2, "unknown_mark"), "{v:#}");

    // clean for verify
    let v = env.ok(&a, &["verify"]);
    assert_eq!(v["marks"][0]["violations"], json!([]), "{v:#}");

    // delete: both refs, everywhere
    let v = env.ok(&b, &["mark", "delete", "prod"]);
    assert_eq!(v["target"], json!(second));
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), "");
    assert_eq!(remote_ref(&env, &remote, "refs/spruce/marks/prod"), "");
    assert_eq!(env.ok(&a, &["mark", "list"])["marks"], json!([]));
    assert!(!env.cmd("git", &a, &["rev-parse", "-q", "--verify", "refs/marks/prod"]).status().unwrap().success());
    let (code, v) = env.spruce(&a, &["mark", "delete", "prod"]);
    assert_eq!((code, err(&v)), (2, "unknown_mark"), "{v:#}");
}

/// Start `spruce --json <args>` in `dir`, its stdout and stderr kept.
fn spawn(env: &Env, dir: &Path, args: &[&str]) -> std::process::Child {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

/// Wait for a writer: its exit code and what it printed (the JSON result or error, then stderr).
fn finish(c: std::process::Child) -> (i32, String) {
    let out = c.wait_with_output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

/// Every writer exited 0; otherwise its arguments, exit code and JSON error.
fn all_ok(kids: Vec<(String, std::process::Child)>) {
    let failed: Vec<String> = kids
        .into_iter()
        .map(|(what, k)| (what, finish(k)))
        .filter(|(_, (code, _))| *code != 0)
        .map(|(what, (code, text))| format!("{what}: exit {code}\n{text}"))
        .collect();
    assert!(failed.is_empty(), "{} writer(s) failed:\n{}", failed.len(), failed.join("\n"));
}

/// The texts of `log` events of mark `name`, sorted.
fn log_texts(env: &Env, dir: &Path, name: &str) -> Vec<String> {
    let s = env.ok(dir, &["mark", "show", name]);
    let mut texts: Vec<String> =
        s["events"].as_array().unwrap().iter().filter_map(|e| e["text"].as_str().map(String::from)).collect();
    texts.sort();
    texts
}

#[test]
fn concurrent_writers_from_two_clones_lose_nothing() {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let (a, b) = (env.root.join("a"), env.root.join("b"));
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    env.ok(&a, &["mark", "create", "prod"]);
    // creating the same name from both clones at once: exactly one wins
    let outs: Vec<(i32, String)> =
        [spawn(&env, &a, &["mark", "create", "staging"]), spawn(&env, &b, &["mark", "create", "staging"])]
            .into_iter()
            .map(finish)
            .collect();
    let mut codes: Vec<i32> = outs.iter().map(|(c, _)| *c).collect();
    codes.sort();
    assert_eq!(codes, [0, 2], "{outs:#?}");

    let mut kids = vec![];
    for i in 0..3 {
        for (dir, c) in [(&a, "a"), (&b, "b")] {
            let text = format!("{c}{i}");
            kids.push((format!("mark log prod {text} in {c}"), spawn(&env, dir, &["mark", "log", "prod", &text])));
        }
    }
    all_ok(kids);
    assert_eq!(log_texts(&env, &b, "prod"), ["a0", "a1", "a2", "b0", "b1", "b2"]);
    assert!(env.ok(&a, &["verify"])["ok"].as_bool().unwrap());
}

#[test]
fn ten_writers_from_three_clones_lose_nothing() {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let (a, b, c) = (env.root.join("a"), env.root.join("b"), env.root.join("c"));
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    env.ok(&env.root, &["clone", "remote.git", "c"]);
    for d in [&a, &b, &c] {
        env.always_fetch(d);
    }
    env.ok(&a, &["mark", "create", "prod"]);
    let mut kids = vec![];
    let mut want = vec![];
    for (dir, name, n) in [(&a, "a", 4), (&b, "b", 3), (&c, "c", 3)] {
        for i in 0..n {
            let text = format!("{name}{i}");
            kids.push((format!("mark log prod {text} in {name}"), spawn(&env, dir, &["mark", "log", "prod", &text])));
            want.push(text);
        }
    }
    assert_eq!(kids.len(), 10);
    all_ok(kids);
    want.sort();
    assert_eq!(log_texts(&env, &c, "prod"), want);
    assert!(env.ok(&a, &["verify"])["ok"].as_bool().unwrap());
}

#[test]
fn verify_catches_marks_moved_behind_spruces_back() {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let (a, b) = (env.root.join("a"), env.root.join("b"));
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    let first = env.git(&a, &["rev-parse", "origin/main"]);
    env.ok(&a, &["mark", "create", "prod"]);
    env.ok(&a, &["mark", "create", "back"]);
    env.ok(&a, &["mark", "create", "off"]);
    let second = land(&env, &a, "one");
    env.ok(&a, &["mark", "move", "back"]);
    env.ok(&a, &["mark", "move", "off"]);
    assert_eq!(env.ok(&b, &["verify"])["violations"], json!(0));

    // plain git: refs/marks/prod moved without its metadata, refs/marks/rogue without any
    env.git(&b, &["fetch", "-q", "origin"]);
    env.git(&b, &["push", "-q", "origin", &format!("+{second}:refs/marks/prod"), &format!("{first}:refs/marks/rogue")]);
    // a forged `move` that goes back
    let c = forge(&env, &b, "back", &first, &format!("move {second}..{first}"));
    env.git(
        &b,
        &["push", "-q", "origin", &format!("+{c}:refs/spruce/marks/back"), &format!("+{first}:refs/marks/back")],
    );
    // a mark on a commit that is not on main
    env.ok(&b, &["start", "--name", "side", "side"]);
    std::fs::write(b.join("side.txt"), "side").unwrap();
    env.ok(&b, &["commit", "--push"]);
    let side = env.git(&b, &["rev-parse", "HEAD"]);
    let c = forge(&env, &b, "off", &side, &format!("move {second}..{side}"));
    env.git(&b, &["push", "-q", "origin", &format!("+{c}:refs/spruce/marks/off"), &format!("+{side}:refs/marks/off")]);

    let (code, v) = env.spruce(&a, &["verify"]);
    assert_eq!((code, err(&v)), (1, "violations"), "{v:#}");
    let kinds = |name: &str| -> Vec<String> {
        let m = v["marks"].as_array().unwrap().iter().find(|m| m["name"] == name).unwrap_or_else(|| panic!("{name}"));
        m["violations"].as_array().unwrap().iter().map(|x| x["kind"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(kinds("prod"), ["ref_mismatch"], "{v:#}");
    assert_eq!(kinds("rogue"), ["no_meta"]);
    assert_eq!(kinds("back"), ["move_not_forward"]);
    assert_eq!(kinds("off"), ["target_off_main"]);
    assert_eq!(v["violations"], json!(4));
    // the human output names them too
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["verify"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("!! mark prod") && text.contains("ref_mismatch"), "{text}");
}

#[test]
fn op_undo_of_a_move_puts_both_refs_back() {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let (a, remote) = (env.root.join("a"), env.root.join("remote.git"));
    let first = env.git(&a, &["rev-parse", "origin/main"]);
    env.ok(&a, &["mark", "create", "prod"]);
    let meta = env.git(&a, &["rev-parse", "refs/spruce/marks/prod"]);
    let second = land(&env, &a, "one");
    env.ok(&a, &["mark", "move", "prod"]);
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), second);
    let ops = env.ok(&a, &["op", "log"]);
    assert_eq!(ops["ops"][0]["op"], "mark move", "{ops:#}");
    let v = env.ok(&a, &["op", "undo"]);
    assert_eq!(v["op"], "mark move", "{v:#}");
    for (r, want) in [("refs/marks/prod", &first), ("refs/spruce/marks/prod", &meta)] {
        assert_eq!(&remote_ref(&env, &remote, r), want, "{r} on the remote");
        assert_eq!(&env.git(&a, &["rev-parse", r]), want, "{r} here");
    }
    assert_eq!(env.ok(&a, &["mark", "show", "prod"])["events"].as_array().unwrap().len(), 1);
    assert_eq!(env.ok(&a, &["verify"])["violations"], json!(0));
    // undo the undo (by its number): moved again
    let n = env.ok(&a, &["op", "log"])["ops"][0]["seq"].as_u64().unwrap().to_string();
    env.ok(&a, &["op", "undo", &n]);
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), second);
    // a delete is undone too
    env.ok(&a, &["mark", "delete", "prod"]);
    assert_eq!(env.ok(&a, &["op", "log"])["ops"][0]["op"], "mark delete");
    env.ok(&a, &["op", "undo"]);
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), second);
    assert_eq!(env.ok(&a, &["mark", "list"])["marks"][0]["target"], json!(second));
}

#[test]
fn marks_with_a_local_main() {
    let env = Env::new();
    // without a remote: every ref is local
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let dir = env.root.join("app");
    let first = env.git(&dir, &["rev-parse", "main"]);
    env.ok(&dir, &["mark", "create", "prod"]);
    let second = land(&env, &dir, "one");
    let v = env.ok(&dir, &["mark", "move", "prod"]);
    assert_eq!(v["to"], json!(second), "{v:#}");
    assert_eq!(env.git(&dir, &["rev-parse", "refs/marks/prod"]), second);
    let (code, v) = env.spruce(&dir, &["mark", "move", "prod", "main~1"]);
    assert_eq!((code, err(&v)), (5, "not_forward"), "{v:#}");
    env.ok(&dir, &["mark", "rollback", "prod", "main~1"]);
    assert_eq!(env.git(&dir, &["rev-parse", "refs/marks/prod"]), first);
    env.ok(&dir, &["op", "undo"]);
    assert_eq!(env.git(&dir, &["rev-parse", "refs/marks/prod"]), second);
    env.ok(&dir, &["mark", "log", "prod", "deployed"]);
    assert_eq!(env.ok(&dir, &["mark", "show", "prod"])["events"][0]["text"], "deployed");
    assert_eq!(env.ok(&dir, &["verify"])["violations"], json!(0));
    env.ok(&dir, &["mark", "delete", "prod"]);
    assert_eq!(env.ok(&dir, &["mark", "list"])["marks"], json!([]));

    // with a remote: main stays here, the marks go there
    env.ok(&env.root, &["init", "app2", "--local-main", "--create-remote", "remote2.git"]);
    let (dir, remote) = (env.root.join("app2"), env.root.join("remote2.git"));
    land(&env, &dir, "one");
    let head = env.git(&dir, &["rev-parse", "main"]);
    env.ok(&dir, &["mark", "create", "prod"]);
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), head);
    assert!(!remote_ref(&env, &remote, "refs/spruce/marks/prod").is_empty());
    let second = land(&env, &dir, "two");
    env.ok(&dir, &["mark", "move", "prod"]);
    assert_eq!(remote_ref(&env, &remote, "refs/marks/prod"), second);
    assert_eq!(env.ok(&dir, &["mark", "list"])["marks"][0]["behind"], json!(0));
}

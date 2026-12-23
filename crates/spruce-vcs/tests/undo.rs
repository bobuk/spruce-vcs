mod common;
use common::*;
use std::io::Write as _;

fn lines(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("line {i}")).collect()
}

fn write_lines(path: &Path, l: &[String]) {
    std::fs::write(path, l.join("\n") + "\n").unwrap();
}

fn edit(path: &Path, i: usize, text: &str) {
    let mut l: Vec<String> = std::fs::read_to_string(path).unwrap().lines().map(String::from).collect();
    l[i - 1] = text.to_string();
    write_lines(path, &l);
}

fn step(env: &Env, dir: &Path, summary: &str) -> u64 {
    let v = env.ok(dir, &["journal", "record", "--type", "tool", "--session", "s1", "--summary", summary]);
    v["event"]["seq"].as_u64().unwrap()
}

#[test]
fn undo_single_steps_and_ranges() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    let f = a.join("f.txt");
    write_lines(&f, &lines(10));
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    env.ok(&a, &["start", "Undo test"]);
    let read = || std::fs::read_to_string(&f).unwrap();
    let line = |i: usize| read().lines().nth(i - 1).unwrap().to_string();

    // an agent session: three steps touching different lines of the same file, one also adds a file
    let v = env.ok(&a, &["journal", "record", "--type", "session.start", "--session", "s1"]);
    assert_eq!(v["event"]["seq"], 1);
    edit(&f, 2, "two");
    assert_eq!(step(&env, &a, "edit line 2"), 2);
    edit(&f, 5, "five");
    std::fs::write(a.join("new.txt"), "new\n").unwrap();
    assert_eq!(step(&env, &a, "edit line 5, add new.txt"), 3);
    edit(&f, 9, "nine");
    assert_eq!(step(&env, &a, "edit line 9"), 4);
    // uncommitted, unrecorded work by a human
    edit(&f, 7, "seven");

    // dry run: reports, touches nothing, records nothing
    let v = env.ok(&a, &["undo", "--step", "3", "--dry-run"]);
    let actions: Vec<(String, String)> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap().into(), f["action"].as_str().unwrap().into()))
        .collect();
    assert_eq!(actions, [("f.txt".into(), "merged".into()), ("new.txt".into(), "deleted".into())], "{v:#}");
    assert_eq!(v["dry_run"], true);
    assert_eq!(line(5), "five");
    assert!(a.join("new.txt").exists());
    let n_events = || env.ok(&a, &["journal", "--session", "s1"])["events"].as_array().unwrap().len();
    assert_eq!(n_events(), 4);

    // undo a middle step: later changes to other lines of the same file and the human's edit stay
    let v = env.ok(&a, &["undo", "--step", "3", "--session", "s1"]);
    assert_eq!((line(7).as_str(), line(2).as_str(), line(5).as_str()), ("seven", "two", "line 5"));
    assert_eq!(line(9), "nine");
    assert!(!a.join("new.txt").exists());
    // the working tree before the undo was snapshotted (the human's edit was not in the journal yet)
    assert_eq!((v["before_step"].as_u64(), v["undo_step"].as_u64()), (Some(5), Some(6)), "{v:#}");
    let ev = env.ok(&a, &["journal", "show", "6", "--session", "s1"]);
    assert_eq!(ev["event"]["type"], "undo");
    assert_eq!(ev["event"]["data"]["steps"], json!([3, 3]));
    let d = env.ok(&a, &["journal", "diff", "6", "--session", "s1"]);
    assert!(d["diff"].as_str().unwrap().contains("-five"), "the undo step's diff is the undo itself: {d:#}");
    assert!(!d["diff"].as_str().unwrap().contains("+seven"));

    // the undo can itself be undone (redo); no extra snapshot is needed this time
    let v = env.ok(&a, &["undo", "--step", "6"]);
    assert_eq!((v["before_step"].as_u64(), v["undo_step"].as_u64()), (Some(6), Some(7)), "{v:#}");
    assert_eq!(line(5), "five");
    assert_eq!(std::fs::read_to_string(a.join("new.txt")).unwrap(), "new\n");

    // nothing left to do: undoing a step that is already undone
    let v = env.ok(&a, &["undo", "--step", "6"]);
    assert_eq!(v["files"], json!([]));
    env.ok(&a, &["undo", "--step", "7"]);
    let v = env.ok(&a, &["undo", "--step", "3"]);
    assert_eq!(v["files"], json!([]), "{v:#}");
    env.ok(&a, &["undo", "--step", "8"]); // redo once more

    // a range undoes several steps together
    let v = env.ok(&a, &["undo", "--step", "2..4"]);
    assert_eq!(v["steps"], json!([2, 4]));
    assert_eq!(read(), {
        let mut l = lines(10);
        l[6] = "seven".into();
        l.join("\n") + "\n"
    });
    assert!(!a.join("new.txt").exists());

    // bad input
    let (code, v) = env.spruce(&a, &["undo", "--step", "4..2"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_step")));
    let (code, v) = env.spruce(&a, &["undo", "--step", "999"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("unknown_step")));

    // the result checkpoints like any other change
    env.ok(&a, &["commit"]);
}

#[test]
fn conflicting_undo_leaves_markers_and_can_be_backed_out() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    let f = a.join("f.txt");
    write_lines(&f, &lines(10));
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    env.ok(&a, &["start", "Undo conflict"]);
    env.ok(&a, &["journal", "record", "--type", "session.start", "--session", "s1"]);
    edit(&f, 7, "seven-A");
    let s = step(&env, &a, "edit line 7");
    // a later change rewrites the same line
    edit(&f, 7, "seven-B");
    let later = std::fs::read_to_string(&f).unwrap();

    // dry run predicts the conflict and leaves the file alone
    let (code, v) = env.spruce(&a, &["undo", "--step", &s.to_string(), "--dry-run"]);
    assert_eq!(code, 5, "{v:#}");
    assert_eq!(v["conflict_paths"], json!(["f.txt"]));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), later);

    let (code, v) = env.spruce(&a, &["undo", "--step", &s.to_string()]);
    assert_eq!((code, v["error"]["kind"].as_str()), (5, Some("conflict")), "{v:#}");
    assert_eq!(v["conflicts"][0]["path"], "f.txt");
    let body = std::fs::read_to_string(&f).unwrap();
    assert!(body.contains("<<<<<<< current\nseven-B\n"), "{body}");
    assert!(body.contains(&format!(">>>>>>> before step {s}")), "{body}");
    let next: Vec<&str> = v["recommended_next_commands"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let before = v["before_step"].as_u64().unwrap();
    assert!(next.iter().any(|n| n.starts_with(&format!("spruce restore --step {before}"))), "{next:?}");
    assert_eq!(env.ok(&a, &["journal", "show", &v["undo_step"].to_string()])["event"]["type"], "undo");

    // nothing was lost: back out of the undo
    env.ok(&a, &["restore", "--step", &before.to_string()]);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), later);

    // a file the step created and later work changed is left in place and reported
    std::fs::write(a.join("made.txt"), "x\n").unwrap();
    let s = step(&env, &a, "add made.txt");
    std::fs::write(a.join("made.txt"), "y\n").unwrap();
    let (code, v) = env.spruce(&a, &["undo", "--step", &s.to_string()]);
    assert_eq!(code, 5, "{v:#}");
    assert_eq!(v["conflicts"][0]["reason"], "created by the step and changed since");
    assert_eq!(std::fs::read_to_string(a.join("made.txt")).unwrap(), "y\n");
}

#[test]
fn step_page_shows_the_undo_command() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("f.txt"), "a\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    env.ok(&a, &["journal", "record", "--type", "session.start", "--session", "s1"]);
    std::fs::write(a.join("f.txt"), "b\n").unwrap();
    let s = step(&env, &a, "edit f");

    let mut server = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let stderr = server.stderr.take().unwrap();
    let _kill = Kill(server);
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(stderr), &mut line).unwrap();
    let addr = line.split("http://").nth(1).unwrap().split('/').next().unwrap().to_string();
    let mut sock = std::net::TcpStream::connect(&addr).unwrap();
    write!(sock, "GET /session/s1/{s} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
    let mut resp = String::new();
    std::io::Read::read_to_string(&mut sock, &mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    assert!(resp.contains(&format!("spruce undo --step {s} --session s1")), "{resp}");
}

#[test]
fn restore_step_only_some_paths() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(a.join("models/lid")).unwrap();
    std::fs::create_dir_all(a.join("models/jar")).unwrap();
    std::fs::write(a.join("models/lid/model.py"), "lid = 1\n").unwrap();
    std::fs::write(a.join("models/jar/model.py"), "jar = 1\n").unwrap();
    env.ok(&a, &["init", "--local-main"]);
    env.ok(&a, &["start", "Models"]);
    let v1 = step(&env, &a, "v1");

    // later: both models change, the lid gets a new file, an ignored build output appears
    std::fs::write(a.join("models/lid/model.py"), "lid = 2\n").unwrap();
    std::fs::write(a.join("models/lid/thread.py"), "pitch = 2\n").unwrap();
    std::fs::write(a.join("models/jar/model.py"), "jar = 2\n").unwrap();
    std::fs::write(a.join(".gitignore"), "out/\n").unwrap();
    std::fs::create_dir_all(a.join("models/lid/out")).unwrap();
    std::fs::write(a.join("models/lid/out/model.stl"), "mesh").unwrap();
    step(&env, &a, "v2");

    // only the lid goes back, exactly: its new file is removed, its ignored output and the jar stay
    let v = env.ok(&a.join("models"), &["restore", "--step", &v1.to_string(), "lid"]);
    assert_eq!(v["paths"], json!(["models/lid"]), "{v:#}");
    assert_eq!(std::fs::read_to_string(a.join("models/lid/model.py")).unwrap(), "lid = 1\n");
    assert!(!a.join("models/lid/thread.py").exists());
    assert!(a.join("models/lid/out/model.stl").exists());
    assert_eq!(std::fs::read_to_string(a.join("models/jar/model.py")).unwrap(), "jar = 2\n");
    let undo = v["undo_step"].as_u64().unwrap();
    assert_eq!(env.ok(&a, &["journal", "show", &undo.to_string()])["event"]["data"]["paths"], json!(["models/lid"]));

    // and back: the undo step has the state from before the restore
    env.ok(&a, &["restore", "--step", &undo.to_string(), "models/lid"]);
    assert_eq!(std::fs::read_to_string(a.join("models/lid/thread.py")).unwrap(), "pitch = 2\n");
    assert_eq!(std::fs::read_to_string(a.join("models/lid/model.py")).unwrap(), "lid = 2\n");

    let (code, _) = env.spruce(&a, &["restore", "--step", "1", "--source", "HEAD", "models"]);
    assert_eq!(code, 2);
    let (code, v) = env.spruce(&a, &["restore", "--step", "1", "../elsewhere"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("outside_worktree")), "{v:#}");
}

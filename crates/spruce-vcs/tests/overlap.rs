mod common;
use common::*;
use std::io::Write;

const README: &str = "1\n2\n3\n4\n5\n6\n7\n8\n";

/// A repository `app` with README.md on main.
fn setup(env: &Env) -> PathBuf {
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), README).unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    a
}

/// Start a task in its own worktree; returns its directory.
fn task(env: &Env, a: &Path, name: &str) -> PathBuf {
    let v = env.ok(a, &["start", "--worktree", "--name", name, name]);
    PathBuf::from(v["dir"].as_str().unwrap())
}

/// README.md with line `n` (1-based) replaced.
fn readme_with(n: usize, text: &str) -> String {
    README.lines().enumerate().map(|(i, l)| if i + 1 == n { format!("{text}\n") } else { format!("{l}\n") }).collect()
}

fn human(env: &Env, dir: &Path, args: &[&str]) -> String {
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args).output().unwrap();
    assert!(out.status.success(), "spruce {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn overlaps_between_parallel_branches() {
    let env = Env::new();
    let a = setup(&env);
    let x = task(&env, &a, "x");
    let y = task(&env, &a, "y");
    let z = task(&env, &a, "z");
    let w = task(&env, &a, "w");

    // x and y edit the same line (conflict); z edits another line of the same file (clean); w is elsewhere
    std::fs::write(x.join("README.md"), readme_with(1, "one from x")).unwrap();
    env.ok(&x, &["finish", "--desc", "x"]);
    std::fs::write(y.join("README.md"), readme_with(1, "one from y")).unwrap();
    env.ok(&y, &["commit", "--push"]);
    std::fs::write(z.join("README.md"), readme_with(8, "eight from z")).unwrap();
    env.ok(&z, &["commit", "--push"]);
    std::fs::write(w.join("other.txt"), "w\n").unwrap();
    env.ok(&w, &["commit", "--push"]);

    let v = env.ok(&y, &["status"]);
    let o = v["overlaps"].as_array().unwrap();
    assert_eq!(o.len(), 2, "{v:#}");
    assert_eq!(o[0]["branch"], "x");
    assert_eq!(o[0]["conflict"], true);
    assert_eq!(o[0]["files"], json!(["README.md"]));
    assert_eq!(o[1]["branch"], "z");
    assert_eq!(o[1]["conflict"], false);
    let next: Vec<&str> =
        v["recommended_next_commands"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
    assert!(next.iter().any(|n| n.starts_with("spruce branch show x")), "{next:?}");
    let h = human(&env, &y, &["status"]);
    assert!(h.contains("! x: conflicts in README.md"), "{h}");
    assert!(h.contains("~ z: also changes README.md"), "{h}");

    // unpushed checkpoints of the current branch count too
    std::fs::write(w.join("README.md"), readme_with(4, "four from w")).unwrap();
    env.ok(&w, &["commit"]);
    let v = env.ok(&w, &["status"]);
    let names: Vec<&str> = v["overlaps"].as_array().unwrap().iter().map(|o| o["branch"].as_str().unwrap()).collect();
    assert_eq!(names, ["x", "y", "z"], "{v:#}");
    assert!(v["overlaps"].as_array().unwrap().iter().all(|o| o["conflict"] == false));
    env.ok(&w, &["restore", "--source", "HEAD~1", "README.md"]);
    env.ok(&w, &["commit"]);
    assert_eq!(env.ok(&w, &["status"])["overlaps"], json!([]));

    // branch list marks every overlapping branch
    let v = env.ok(&a, &["branch", "list"]);
    let rows = v["branches"].as_array().unwrap();
    let row = |n: &str| rows.iter().find(|r| r["name"] == n).unwrap().clone();
    assert_eq!(row("x")["overlaps"][0]["branch"], "y");
    assert_eq!(row("x")["overlaps"][0]["conflict"], true);
    assert_eq!(row("z")["overlaps"].as_array().unwrap().len(), 2);
    assert_eq!(row("w")["overlaps"], json!([]));
    let h = human(&env, &a, &["branch", "list"]);
    let line = |n: &str| h.lines().find(|l| l.split_whitespace().next() == Some(n)).unwrap_or("").to_string();
    assert!(line("y").contains("! conflicts with x; ~ overlaps z"), "{h}");
    assert!(line("z").contains("~ overlaps x, y"), "{h}");
    assert!(!line("w").contains('['), "{h}");

    // once x is merged it no longer counts; z gets main pulled in, and y's clash with x is now one with main,
    // not with z
    env.ok(&a, &["merge", "x"]);
    let v = env.ok(&y, &["status"]);
    assert_eq!(
        v["overlaps"],
        json!([{ "branch": "z", "files": ["README.md"], "conflict": false, "conflict_files": [] }])
    );

    // the viewer shows it on the branch page and marks the rows
    let get = serve(&env, &a);
    let page = get("/branch/z");
    assert!(page.contains("Overlaps with other branches") && page.contains("href=\"/branch/y\""), "{page}");
    assert!(!get("/branch/w").contains("Overlaps with other branches"));
    let home = get("/");
    assert!(home.contains("pill plain overlap"), "{home}");
    assert!(get("/branches").contains("pill plain overlap"));
}

/// Start the viewer in `dir`; returns a GET helper. The server is killed when the test process ends.
fn serve(env: &Env, dir: &Path) -> impl Fn(&str) -> String {
    let mut server = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), dir, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(server.stderr.take().unwrap()), &mut line).unwrap();
    let addr = line.split("http://").nth(1).unwrap().split('/').next().unwrap().to_string();
    let guard = Kill(server);
    move |path: &str| {
        let _ = &guard;
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut resp = String::new();
        std::io::Read::read_to_string(&mut s, &mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200"), "{path}: {resp}");
        resp
    }
}

struct Kill(std::process::Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn merge_pulls_main_into_clean_worktrees() {
    let env = Env::new();
    let a = setup(&env);
    let m = task(&env, &a, "merged");
    let clean = task(&env, &a, "clean");
    let dirty = task(&env, &a, "dirty");
    let conflicting = task(&env, &a, "conflicting");
    let unpushed = task(&env, &a, "unpushed");

    std::fs::write(m.join("README.md"), readme_with(1, "one from merged")).unwrap();
    env.ok(&m, &["finish", "--desc", "Merged task"]);
    std::fs::write(clean.join("clean.txt"), "c\n").unwrap();
    env.ok(&clean, &["finish", "--desc", "Clean task"]);
    std::fs::write(dirty.join("dirty.txt"), "d\n").unwrap();
    env.ok(&dirty, &["commit", "--push"]);
    std::fs::write(dirty.join("dirty.txt"), "still editing\n").unwrap();
    std::fs::write(conflicting.join("README.md"), readme_with(1, "one from conflicting")).unwrap();
    env.ok(&conflicting, &["commit", "--push"]);
    std::fs::write(unpushed.join("u.txt"), "u\n").unwrap();
    env.ok(&unpushed, &["commit"]);
    let heads = |d: &Path| env.git(d, &["rev-parse", "HEAD"]);
    let (dirty_head, conflicting_head, unpushed_head) = (heads(&dirty), heads(&conflicting), heads(&unpushed));

    let v = env.ok(&a, &["merge", "merged"]);
    let ap = &v["auto_pull"];
    let updated: Vec<&str> = ap["updated"].as_array().unwrap().iter().map(|u| u["branch"].as_str().unwrap()).collect();
    assert_eq!(updated, ["clean", "unpushed"], "{v:#}");
    let skipped = ap["skipped"].as_array().unwrap();
    let skip = |b: &str| skipped.iter().find(|s| s["branch"] == b).unwrap_or_else(|| panic!("{b}: {v:#}")).clone();
    assert_eq!(skip("dirty")["reason"], "dirty");
    assert_eq!(skip("conflicting")["reason"], "conflict");
    assert_eq!(skip("conflicting")["conflict_paths"], json!(["README.md"]));
    assert_eq!(skipped.len(), 2, "{v:#}");

    // the clean worktree has main's change, is pushed and is still ready
    let u = ap["updated"].as_array().unwrap().iter().find(|u| u["branch"] == "clean").unwrap().clone();
    assert_eq!(u["pushed"], true);
    assert_eq!(std::fs::read_to_string(clean.join("README.md")).unwrap(), readme_with(1, "one from merged"));
    assert_eq!(heads(&clean), env.git(&a, &["rev-parse", "refs/remotes/origin/clean"]));
    assert!(env.git(&a, &["merge-base", "--is-ancestor", "origin/main", "origin/clean"]).is_empty());
    let ready = env.ok(&a, &["branch", "list", "--ready"]);
    assert_eq!(ready["branches"][0]["name"], "clean", "{ready:#}");

    // the never-pushed branch got main locally but was not published
    let u = ap["updated"].as_array().unwrap().iter().find(|u| u["branch"] == "unpushed").unwrap().clone();
    assert_eq!(u["pushed"], false);
    assert_ne!(heads(&unpushed), unpushed_head);
    assert_eq!(u["note"], "not pushed: the branch had unpushed or unpulled commits");
    assert_ne!(env.git(&a, &["rev-parse", "refs/remotes/origin/unpushed"]), heads(&unpushed));

    // the dirty and the conflicting worktrees were left exactly as they were
    assert_eq!(heads(&dirty), dirty_head);
    assert_eq!(std::fs::read_to_string(dirty.join("dirty.txt")).unwrap(), "still editing\n");
    assert_eq!(heads(&conflicting), conflicting_head);
    assert!(!conflicting.join(".git").is_dir());
    assert_eq!(env.ok(&conflicting, &["status"])["merge_in_progress"], false);

    // the human output reports both
    std::fs::write(clean.join("more.txt"), "m\n").unwrap();
    env.ok(&clean, &["finish", "--desc", "Clean task"]);
    let next = task(&env, &a, "next");
    let h = human(&env, &a, &["merge", "clean"]);
    assert!(h.contains("pulled main into next"), "{h}");
    assert!(h.contains("skipped dirty") && h.contains("uncommitted changes"), "{h}");
    assert!(next.join("clean.txt").exists());

    // [worktree] auto_pull = false turns it off
    std::fs::create_dir_all(a.join(".git/spruce")).unwrap();
    std::fs::write(a.join(".git/spruce/config.toml"), "[worktree]\nauto_pull = false\n").unwrap();
    std::fs::write(dirty.join("dirty.txt"), "done\n").unwrap();
    env.ok(&dirty, &["finish", "--desc", "Dirty task"]);
    let before = heads(&next);
    let v = env.ok(&a, &["merge", "dirty"]);
    assert_eq!(v["auto_pull"], json!({ "updated": [], "skipped": [] }));
    assert_eq!(heads(&next), before);
}

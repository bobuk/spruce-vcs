//! Worktrees of finished tasks go away by themselves (d-0017). Time comes in through `--now`, never sleeps.
mod common;
use common::*;

const DAY: i64 = 86_400;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// A repository with a remote; `*.log` is ignored.
fn app(env: &Env) -> PathBuf {
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join(".gitignore"), "*.log\ntarget/\n").unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    a
}

/// A task in its own worktree with one landed change; returns its folder.
fn merged(env: &Env, a: &Path, name: &str) -> PathBuf {
    let v = env.ok(a, &["start", "--worktree", "--name", name, name]);
    let d = PathBuf::from(v["dir"].as_str().unwrap());
    std::fs::write(d.join(format!("{name}.txt")), "x\n").unwrap();
    env.ok(&d, &["commit"]);
    env.ok(&d, &["finish", "--desc", name]);
    env.ok(a, &["merge", name]);
    d
}

fn prune(env: &Env, a: &Path, at: i64, dry: bool) -> Value {
    let t = at.to_string();
    let mut args = vec!["worktree", "prune", "--auto", "--now", &t];
    if dry {
        args.push("--dry-run");
    }
    env.ok(a, &args)
}

fn kinds(v: &Value) -> Vec<(String, String)> {
    let mut k: Vec<(String, String)> = v["kept"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| {
            let p = PathBuf::from(k["path"].as_str().unwrap());
            (p.file_name().unwrap().to_string_lossy().into_owned(), k["kind"].as_str().unwrap().to_string())
        })
        .collect();
    k.sort();
    k
}

fn set_mtime(p: &Path, secs: i64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
    std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
}

#[test]
fn old_merged_and_closed_worktrees_go_the_journal_stays() {
    let env = Env::new();
    let a = app(&env);
    let one = merged(&env, &a, "one");
    let v = env.ok(&a, &["start", "--worktree", "--name", "two", "Two"]);
    let two = PathBuf::from(v["dir"].as_str().unwrap());
    env.ok(&a, &["close", "two"]);
    // merged from inside: `spruce merge` leaves it detached on main, the task's name is in its git dir
    let v = env.ok(&a, &["start", "--worktree", "--name", "three", "Three"]);
    let three = PathBuf::from(v["dir"].as_str().unwrap());
    std::fs::write(three.join("three.txt"), "3\n").unwrap();
    env.ok(&three, &["commit"]);
    env.ok(&three, &["finish", "--desc", "three"]);
    env.ok(&three, &["merge", "three"]);
    assert_eq!(env.git(&three, &["branch", "--show-current"]), "");
    // build caches do not keep a worktree, and go with it
    std::fs::create_dir_all(one.join("target/debug")).unwrap();
    std::fs::write(one.join("target/debug/app"), "bin").unwrap();
    set_mtime(&one.join("target/debug/app"), now() + 3600);

    // an hour later both are too fresh
    let v = prune(&env, &a, now() + 3600, false);
    let fresh = |n: &str| (n.to_string(), "fresh".to_string());
    assert_eq!(kinds(&v), vec![fresh("app-one"), fresh("app-three"), fresh("app-two")], "{v:#}");
    assert!(one.exists() && two.exists() && three.exists());

    // two days later both go; the task records stay
    let v = prune(&env, &a, now() + 2 * DAY, false);
    let mut gone: Vec<&str> = v["removed"].as_array().unwrap().iter().map(|r| r["task"].as_str().unwrap()).collect();
    gone.sort();
    assert_eq!(gone, ["one", "three", "two"], "{v:#}");
    assert!(!one.exists() && !two.exists() && !three.exists());
    assert!(env.git(&a, &["for-each-ref", "refs/spruce/branches/"]).contains("refs/spruce/branches/one"));
    assert!(env.git(&a, &["branch", "--list", "two"]).is_empty(), "the local branch at its last head goes");
    let log = std::fs::read_to_string(a.join(".git/spruce/worktree-prune.log")).unwrap();
    assert!(log.contains("app-one") && log.contains("task two, closed"), "{log}");
}

#[test]
fn what_keeps_a_worktree() {
    let env = Env::new();
    let a = app(&env);
    let dirty = merged(&env, &a, "dirty");
    std::fs::write(dirty.join("README.md"), "changed\n").unwrap();
    let unsaved = merged(&env, &a, "unsaved");
    std::fs::write(unsaved.join("more.txt"), "more\n").unwrap();
    env.git(&unsaved, &["add", "more.txt"]);
    env.git(&unsaved, &["commit", "-qm", "after the merge"]);
    let touched = merged(&env, &a, "touched");
    std::fs::write(touched.join("agent.log"), "still working\n").unwrap();
    set_mtime(&touched.join("agent.log"), now() + 600);
    let _open = env.ok(&a, &["start", "--worktree", "--name", "open", "Open"]);
    // another program's worktree, even of a finished task: never spruce's to remove
    env.git(&a, &["worktree", "add", "-q", "-b", "theirs", "../elsewhere/theirs"]);

    let at = now() + 2 * DAY;
    let v = prune(&env, &a, at, true);
    assert_eq!(v["removed"], json!([]), "{v:#}");
    assert_eq!(
        kinds(&v),
        vec![
            ("app-dirty".into(), "dirty".into()),
            ("app-open".into(), "open".into()),
            ("app-touched".into(), "touched".into()),
            ("app-unsaved".into(), "unsaved".into()),
            ("theirs".into(), "not_spruce".into()),
        ]
    );
    let touched_why = v["kept"].as_array().unwrap().iter().find(|k| k["kind"] == "touched").unwrap();
    assert!(touched_why["reason"].as_str().unwrap().starts_with("agent.log changed"), "{touched_why}");

    // the person's prune does not wait for the age, and keeps the same ones
    let v = env.ok(&a, &["worktree", "prune"]);
    assert_eq!(v["removed"], json!([]), "{v:#}");
    assert!(dirty.exists() && unsaved.exists() && touched.exists() && env.root.join("elsewhere/theirs").exists());

    // the current directory stays too
    std::fs::write(dirty.join("README.md"), "hi\n").unwrap();
    let t = at.to_string();
    let v = env.ok(&dirty, &["worktree", "prune", "--auto", "--now", &t, "--dry-run"]);
    let k = kinds(&v);
    assert!(k.contains(&("app-dirty".into(), "current".into())), "{k:?}");
}

#[test]
fn dry_run_lists_what_goes_and_why_the_rest_stays() {
    let env = Env::new();
    let a = app(&env);
    merged(&env, &a, "done");
    env.ok(&a, &["start", "--worktree", "--name", "busy", "Busy"]);
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["worktree", "prune", "--dry-run"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("would remove ") && lines[0].contains("app-done (done merged; by itself after "),
        "{text}"
    );
    assert!(lines[1].starts_with("kept ") && lines[1].ends_with("app-busy (the task is open)"), "{text}");
    assert!(env.root.join("app-done").exists());
}

#[test]
fn looks_at_most_once_an_hour() {
    let env = Env::new();
    let a = app(&env);
    let stamp = a.join(".git/spruce/worktree-prune");
    // no other worktree: nothing to look at
    env.ok(&a, &["status"]);
    assert!(!stamp.exists());
    env.ok(&a, &["start", "--worktree", "--name", "w", "W"]);
    let first: i64 = std::fs::read_to_string(&stamp).unwrap().trim().parse().unwrap();
    assert!((first - now()).abs() < 60);
    // within the hour the stamp stays as it is
    let recent = (now() - 60).to_string();
    std::fs::write(&stamp, format!("{recent}\n")).unwrap();
    env.ok(&a, &["status"]);
    assert_eq!(std::fs::read_to_string(&stamp).unwrap().trim(), recent);
    // an hour later the next command looks again
    std::fs::write(&stamp, format!("{}\n", now() - 2 * 3600)).unwrap();
    env.ok(&a, &["status"]);
    let again: i64 = std::fs::read_to_string(&stamp).unwrap().trim().parse().unwrap();
    assert!((again - now()).abs() < 60);
    // off: never looks
    std::fs::write(a.join(".git/spruce/config.toml"), "[worktree]\nprune_after = \"0\"\n").unwrap();
    std::fs::remove_file(&stamp).unwrap();
    env.ok(&a, &["status"]);
    assert!(!stamp.exists());
}

#[test]
fn remove_if_untouched_and_at_head() {
    let env = Env::new();
    let a = app(&env);
    let v = env.ok(&a, &["start", "--worktree", "--name", "t", "T"]);
    let d = PathBuf::from(v["dir"].as_str().unwrap());
    std::fs::write(d.join("t.txt"), "t\n").unwrap();
    env.ok(&d, &["commit", "--push"]);
    let head = env.git(&d, &["rev-parse", "HEAD"]);
    let main = env.git(&a, &["rev-parse", "HEAD"]);

    let (code, v) = env.spruce(&a, &["worktree", "remove", "t", "--if-head", &main]);
    assert_eq!((code, v["error"]["kind"].as_str()), (4, Some("head_moved")), "{v}");
    // a file changed after the time given: refused, --force or not
    let (code, v) = env.spruce(&a, &["worktree", "remove", "t", "--force", "--if-touched", "2001-01-01T00:00:00Z"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (4, Some("touched")), "{v}");
    let (code, _) = env.spruce(&a, &["worktree", "remove", "t", "--if-touched", "nonsense"]);
    assert_eq!(code, 2);
    assert!(d.exists());

    let later = (now() + 600).to_string();
    env.ok(&a, &["worktree", "remove", "t", "--if-head", &head[..12], "--if-touched", &later]);
    assert!(!d.exists());
}

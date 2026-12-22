//! How often the commands connect to the remote, counted from `GIT_TRACE2_EVENT` (fetches and pushes; the git
//! processes those start themselves do not count), and that putting all of it into one push keeps its guarantees.

mod common;
use common::*;

struct World {
    env: Env,
    app: PathBuf,
    remote: PathBuf,
}

const META: &str = "refs/spruce/branches/task";

/// A project with its remote; its journals go with it (`push`) and task `task` is checked out.
fn world(push: &str, init: &[&str]) -> World {
    let env = Env::new();
    let app = env.root.join("app");
    let remote = env.root.join("remote.git");
    let mut args = vec!["init", "app", "--create-remote", "remote.git"];
    args.extend(init);
    env.ok(&env.root, &args);
    let w = World { env, app, remote };
    w.config(&format!("[journal]\npush = \"{push}\"\n"));
    w.env.ok(&w.app, &["start", "--name", "task", "Do the task"]);
    w
}

impl World {
    fn config(&self, text: &str) {
        let dir = self.app.join(".git/spruce");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), text).unwrap();
    }

    fn write(&self, name: &str) {
        std::fs::write(self.app.join(name), name).unwrap();
    }

    /// Run spruce: (fetches, pushes), exit code, output.
    fn run(&self, args: &[&str], stdin: &str) -> ((usize, usize), i32, Value) {
        let dir = self.env.root.join("trace");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap(); // a directory: one file per git process
        let mut a = vec!["--json"];
        a.extend(args);
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.app, &a);
        c.env("GIT_TRACE2_EVENT", &dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let (mut fetches, mut pushes) = (0, 0);
        for f in std::fs::read_dir(&dir).unwrap() {
            for line in std::fs::read_to_string(f.unwrap().path()).unwrap().lines() {
                let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
                // a process git started itself has a '/' in its sid
                if v["event"] == "cmd_name" && !v["sid"].as_str().unwrap().contains('/') {
                    fetches += usize::from(v["name"] == "fetch");
                    pushes += usize::from(v["name"] == "push");
                }
            }
        }
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        ((fetches, pushes), out.status.code().unwrap_or(-1), v)
    }

    /// The round trips of a command that succeeds.
    fn trips(&self, args: &[&str]) -> (usize, usize) {
        let (trips, code, v) = self.run(args, "");
        assert_eq!(code, 0, "{args:?}: {v:#}");
        trips
    }

    fn hook(&self, event: Value) -> (usize, usize) {
        let mut p = json!({ "session_id": "s1", "cwd": self.app });
        p.as_object_mut().unwrap().extend(event.as_object().unwrap().clone());
        let (trips, code, _) = self.run(&["agent", "hook", "claude"], &p.to_string());
        assert_eq!(code, 0);
        trips
    }

    fn stop(&self) -> (usize, usize) {
        self.hook(json!({ "hook_event_name": "Stop" }))
    }

    fn here(&self, rev: &str) -> String {
        self.env.git(&self.app, &["rev-parse", rev])
    }

    /// A ref of the remote; empty when it has none.
    fn there(&self, name: &str) -> String {
        self.env.git(&self.remote, &["for-each-ref", "--format=%(objectname)", name])
    }

    fn record(&self) -> String {
        self.env.git(&self.remote, &["show", &format!("{META}:branch.toml")])
    }

    /// The branch, its record as ready and the journal are on the remote as they are here.
    fn all_there(&self) {
        let head = self.here("HEAD");
        assert_eq!(self.there("refs/heads/task"), head);
        assert_eq!(self.there(META), self.here(META));
        assert!(self.record().contains(&format!("ready_head = \"{head}\"")), "{}", self.record());
        self.journal_there();
    }

    fn journal_there(&self) {
        let j = self.here("refs/spruce/journal/s1");
        assert_eq!(self.there("refs/spruce/journal/s1"), j);
        assert_eq!(self.here("refs/spruce/remotes/origin/journal/s1"), j, "known as sent");
    }

    /// A clone of a teammate.
    fn mate(&self) -> PathBuf {
        let dir = self.env.root.join("mate");
        self.env.ok(&self.env.root, &["clone", &self.remote.to_string_lossy(), "mate"]);
        dir
    }

    /// Lands `file` on main from the teammate's clone.
    fn land(&self, mate: &Path, file: &str) {
        self.env.ok(mate, &["start", "--name", file, file]);
        std::fs::write(mate.join(file), file).unwrap();
        self.env.ok(mate, &["finish", "--desc", file]);
        self.env.ok(mate, &["merge", file]);
    }
}

fn finish(init: &[&str]) {
    let w = world("all", init);
    w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "do it" }));
    w.write("a.txt");
    assert_eq!(w.trips(&["finish", "--desc", "Done"]), (1, 1));
    w.all_there();
    // nothing new
    assert_eq!(w.trips(&["finish"]), (1, 1));
    w.all_there();
    assert_eq!(w.trips(&["desc", "Other", "text"]), (1, 1));
    assert_eq!(w.env.git(&w.remote, &["show", &format!("{META}:description.md")]), "Other text");
    assert_eq!(w.trips(&["ready"]), (1, 1));
    w.write("b.txt");
    assert_eq!(w.trips(&["commit", "--push"]), (1, 1));
    assert_eq!(w.trips(&["push"]), (1, 0));
    assert_eq!(w.trips(&["start", "--name", "next", "next"]), (1, 1));
}

#[test]
fn finish_fetches_once_and_pushes_once() {
    finish(&[]);
}

#[test]
fn finish_with_a_local_main_too() {
    finish(&["--local-main"]);
}

#[test]
fn an_unpublished_branch_is_finished_with_every_event_in_one_push() {
    let w = world("all", &[]);
    w.env.git(&w.app, &["switch", "-q", "-c", "plain"]);
    w.write("a.txt");
    // refused: nothing is sent, not the branch either
    let (trips, _, v) = w.run(&["finish"], "");
    assert_eq!((trips.1, v["error"]["kind"].as_str()), (0, Some("no_description")), "{v:#}");
    assert_eq!(w.there("refs/heads/plain"), "");
    assert_eq!(w.trips(&["finish", "--desc", "Done"]), (1, 1));
    let events = w.env.ok(&w.app, &["branch", "show"])["events"].clone();
    let events: Vec<&str> = events.as_array().unwrap().iter().map(|e| e["event"].as_str().unwrap()).collect();
    assert_eq!(events, ["start", "ready"]);
}

#[test]
fn the_stop_hook_fetches_once_and_pushes_once() {
    let w = world("all", &[]);
    w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "do it" }));
    w.write("a.txt");
    assert_eq!(w.stop(), (1, 1));
    assert_eq!(w.there("refs/heads/task"), w.here("HEAD"));
    w.journal_there();
    // a turn that changed no file: its journal
    assert_eq!(w.stop(), (1, 1));
    w.journal_there();

    // main has moved: it comes in before the push, and a task that was ready stays so
    let mate = w.mate();
    w.land(&mate, "one.txt");
    w.write("b.txt");
    assert_eq!(w.stop(), (1, 1));
    assert!(w.app.join("one.txt").exists());
    assert_eq!(w.there("refs/heads/task"), w.here("HEAD"));
    assert!(!w.record().contains("ready_head"));
    w.env.ok(&w.app, &["finish"]);
    w.land(&mate, "two.txt");
    assert_eq!(w.stop(), (1, 1));
    assert!(w.app.join("two.txt").exists());
    w.all_there();
}

#[test]
fn the_stop_hook_pushes_nothing_when_nothing_changed() {
    let w = world("none", &[]);
    w.write("a.txt");
    assert_eq!(w.stop(), (1, 1));
    assert_eq!(w.stop(), (1, 0));
}

/// The remote refuses what `refs` (a shell pattern) matches.
fn refuse(w: &World, refs: &str) {
    use std::os::unix::fs::PermissionsExt;
    let hook = w.remote.join("hooks/update");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\ncase \"$1\" in {refs}) exit 1;; esac\n")).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_refused_ref_leaves_nothing_half_done() {
    for refs in ["refs/heads/*", "refs/spruce/branches/*"] {
        let w = world("all", &[]);
        w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "do it" }));
        let before = w.env.git(&w.remote, &["for-each-ref"]);
        let known = (w.here("origin/task"), w.here(META));
        refuse(&w, refs);
        w.write("a.txt");
        let (_, code, v) = w.run(&["finish", "--desc", "Done"], "");
        assert_ne!(code, 0, "{v:#}");
        assert_eq!(w.env.git(&w.remote, &["for-each-ref"]), before, "{refs}");
        assert_eq!((w.here("origin/task"), w.here(META)), known, "{refs}");
        // and all of it goes once the remote takes it
        std::fs::remove_file(w.remote.join("hooks/update")).unwrap();
        assert_eq!(w.trips(&["finish", "--desc", "Done"]), (1, 1));
        w.all_there();
    }
}

#[test]
fn a_journal_the_remote_refuses_does_not_hold_up_the_task() {
    let w = world("all", &[]);
    w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "do it" }));
    refuse(&w, "refs/spruce/journal/*");
    w.write("a.txt");
    // together, the task alone, the journal alone
    assert_eq!(w.trips(&["finish", "--desc", "Done"]), (1, 3));
    assert_eq!(w.there("refs/heads/task"), w.here("HEAD"));
    assert_eq!(w.there(META), w.here(META));
    assert_eq!(w.there("refs/spruce/journal/s1"), "");
    // from then on they are not tried together
    assert_eq!(w.trips(&["finish"]), (1, 2));
    // until the journal goes
    std::fs::remove_file(w.remote.join("hooks/update")).unwrap();
    assert_eq!(w.trips(&["finish"]), (1, 2));
    w.all_there();
    w.write("b.txt");
    assert_eq!(w.stop(), (1, 1));
}

#[test]
fn a_remote_without_atomic_pushes_gets_nothing_as_before() {
    let w = world("all", &[]);
    w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "do it" }));
    w.env.git(&w.remote, &["config", "receive.advertiseAtomic", "false"]);
    let before = w.env.git(&w.remote, &["for-each-ref"]);
    w.write("a.txt");
    let (_, code, v) = w.run(&["finish", "--desc", "Done"], "");
    assert_ne!(code, 0);
    assert!(v["error"]["message"].as_str().unwrap().contains("atomic"), "{v:#}");
    assert_eq!(w.env.git(&w.remote, &["for-each-ref"]), before);
}

#[test]
fn a_journal_repository_is_not_mixed_with_the_projects() {
    let w = world("all", &[]);
    let journals = w.env.root.join("journals.git");
    w.env.git(&w.env.root, &["init", "-q", "--bare", "journals.git"]);
    w.config(&format!("[journal]\nmode = \"remote\"\nremote = \"{}\"\npush = \"all\"\n", journals.display()));
    w.hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "do it" }));
    w.write("a.txt");
    // one fetch and one push for each of the two repositories
    assert_eq!(w.trips(&["finish", "--desc", "Done"]), (2, 2));
    w.write("b.txt");
    assert_eq!(w.stop(), (2, 2));
    assert!(!w.env.git(&w.remote, &["for-each-ref"]).contains("journal"));
    let there = w.env.git(&journals, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(there, "refs/spruce/journal/s1");
}

#[test]
fn safe_mode_refuses_before_any_push() {
    let w = world("all", &[]);
    let mate = w.mate();
    w.land(&mate, "one.txt");
    let secret = format!("gh{}_{}", 'p', "Zt8Qw2".repeat(6));
    // from before safe mode was on
    w.write("a.txt");
    std::fs::write(w.app.join("bad.txt"), &secret).unwrap();
    w.env.ok(&w.app, &["commit"]);
    w.config("safe = true\n[journal]\npush = \"all\"\n");
    let before = w.env.git(&w.remote, &["for-each-ref"]);
    let head = w.here("HEAD");
    let (trips, code, v) = w.run(&["finish", "--desc", "Done"], "");
    assert_eq!((trips.1, code), (0, 1), "{v:#}");
    assert_eq!(v["error"]["kind"], "safe_blocked");
    let p = json!({ "session_id": "s1", "cwd": w.app, "hook_event_name": "Stop" });
    let (trips, ..) = w.run(&["agent", "hook", "claude"], &p.to_string());
    assert_eq!(trips.1, 0);
    assert_eq!(w.env.git(&w.remote, &["for-each-ref"]), before);
    assert_eq!(w.here("HEAD"), head, "main was not merged in either");
}

#[test]
fn a_record_changed_meanwhile_is_not_overwritten() {
    let w = world("all", &[]);
    let mate = w.mate();
    w.write("a.txt");
    // a review lands between the fetch and the push of `finish`
    let hook = w.app.join(".git/hooks/pre-push");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\nrm -f \"$0\"\nunset GIT_DIR GIT_TRACE2_EVENT\ncd '{}' && exec '{}' review task --comment 'look here' >&2\n",
            mate.display(),
            env!("CARGO_BIN_EXE_spruce")
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (trips, code, v) = w.run(&["finish", "--desc", "Done"], "");
    assert_eq!(code, 0, "{v:#}");
    assert!(!hook.exists() && trips.0 == 2, "tried again after another fetch: {trips:?}");
    let review = w.env.ok(&w.app, &["review", "task"]);
    assert_eq!(review["comments"][0]["text"], "look here", "{review:#}");
    assert!(w.record().contains(&format!("ready_head = \"{}\"", w.here("HEAD"))));
}

#[test]
fn reading_commands_do_not_fetch_again_at_once_and_say_how_old_it_is() {
    let w = world("none", &[]);
    let stamp = w.app.join(".git/spruce/fetched.json");
    let forget = || std::fs::remove_file(&stamp).unwrap();
    let reads: [&[&str]; 8] = [
        &["status"],
        &["branch", "list"],
        &["branch", "show"],
        &["branch", "revisions"],
        &["review"],
        &["log"],
        &["locks"],
        &["mark", "list"],
    ];
    for args in reads {
        forget();
        let (trips, _, v) = w.run(args, "");
        assert_eq!(trips, (1, 0), "{args:?}");
        assert!(v["fetched_secs_ago"].as_u64().unwrap() < 5, "{v:#}");
        let (trips, _, v) = w.run(args, "");
        assert_eq!(trips, (0, 0), "{args:?}");
        assert!(v["fetched_secs_ago"].is_u64(), "{v:#}");
    }
    // what decides by the state of the remote always asks it
    w.write("a.txt");
    for args in [&["finish"][..], &["pull"], &["verify"], &["merge", "task", "--dry-run"], &["merge", "task"]] {
        assert!(w.trips(args).0 >= 1, "{args:?}");
    }
    // another remote was not fetched yet
    w.env.git(&w.app, &["remote", "set-url", "origin", &format!("{}/", w.remote.display())]);
    assert_eq!(w.trips(&["log"]).0, 1);
    // an old fetch does not count, and `0` turns it off
    let old: Value = serde_json::from_slice(&std::fs::read(&stamp).unwrap()).unwrap();
    let mut old = old.clone();
    old["all"] = json!(old["all"].as_u64().unwrap() - 60_000);
    std::fs::write(&stamp, old.to_string()).unwrap();
    assert_eq!(w.trips(&["log"]).0, 1);
    assert_eq!(w.trips(&["log"]).0, 0);
    w.config("[git]\nfetch_fresh_secs = 0\n");
    assert_eq!(w.trips(&["log"]).0, 1);
    // offline: how old what is shown is
    std::fs::write(&stamp, old.to_string()).unwrap();
    std::fs::rename(&w.remote, w.env.root.join("away.git")).unwrap();
    let (_, code, v) = w.run(&["branch", "list"], "");
    assert_eq!((code, &v["online"]), (0, &json!(false)));
    assert!(v["fetched_secs_ago"].as_u64().unwrap() >= 60, "{v:#}");
}

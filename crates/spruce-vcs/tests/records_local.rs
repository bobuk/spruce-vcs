//! `records = "local"`: spruce's records stay in the clone, only code goes to the remote; and a remote that lost its
//! records does not take them away from a clone.

mod common;
use common::*;

struct World {
    env: Env,
    app: PathBuf,
    remote: PathBuf,
}

/// A project with a bare remote and no journals.
fn world() -> World {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let w = World { app: env.root.join("app"), remote: env.root.join("remote.git"), env };
    w.personal(&w.app, "");
    w
}

fn refs_of(env: &Env, dir: &Path) -> String {
    let format = "--format=%(objectname) %(refname)";
    env.git(
        dir,
        &["for-each-ref", format, "refs/spruce/branches", "refs/spruce/marks", "refs/spruce/locks", "refs/marks"],
    )
}

impl World {
    /// The personal config of a clone.
    fn personal(&self, dir: &Path, first: &str) {
        std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
        let text = format!("{first}\n[journal]\npush = \"none\"\n[git]\nfetch_fresh_secs = 0\n");
        std::fs::write(dir.join(".git/spruce/config.toml"), text).unwrap();
    }

    fn local(&self) {
        self.personal(&self.app, "records = \"local\"");
    }

    fn here(&self) -> String {
        refs_of(&self.env, &self.app)
    }

    fn there(&self) -> String {
        refs_of(&self.env, &self.remote)
    }

    fn everything_there(&self) -> String {
        self.env.git(&self.remote, &["for-each-ref", "--format=%(refname)"])
    }

    fn ok(&self, args: &[&str]) -> Value {
        self.env.ok(&self.app, args)
    }

    /// A task up to `finish`.
    fn task(&self, name: &str) {
        self.ok(&["start", "--name", name, "Do it"]);
        std::fs::write(self.app.join(format!("{name}.txt")), name).unwrap();
        self.ok(&["finish", "--desc", &format!("Task {name}")]);
    }

    fn land(&self, name: &str) {
        self.task(name);
        self.ok(&["merge", name]);
    }

    /// What the owner did: every ref of spruce is gone from the remote.
    fn empty_remote(&self) {
        for r in self.everything_there().lines().filter(|r| r.contains("/spruce/") || r.contains("refs/marks/")) {
            self.env.git(&self.remote, &["update-ref", "-d", r]);
        }
        assert_eq!(self.there(), "");
    }

    /// Standard output and standard error for a person.
    fn text(&self, args: &[&str]) -> (String, String) {
        let out = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.app, args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        (String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
    }

    fn fetch_refspecs(&self) -> String {
        self.env.git(&self.app, &["config", "--get-all", "remote.origin.fetch"])
    }
}

#[test]
fn every_command_sends_code_only() {
    let w = world();
    w.local();
    // each command that pushes; after each the remote has heads and nothing else
    let check = |what: &str| {
        let all = w.everything_there();
        assert!(all.lines().all(|r| r.starts_with("refs/heads/")), "after {what}: {all}");
    };
    let run = |args: &[&str]| {
        let v = w.ok(args);
        check(&args.join(" "));
        v
    };
    let write = |f: &str| std::fs::write(w.app.join(f), f).unwrap();
    run(&["start", "--name", "one", "First"]);
    write("a.png");
    run(&["commit", "--push"]);
    assert!(w.everything_there().contains("refs/heads/one"), "code goes as before");
    run(&["desc", "Task one"]);
    let v = run(&["lock", "a.png"]);
    assert_eq!(v["records"]["mode"], "local");
    run(&["locks"]);
    write("b.txt");
    run(&["push"]); // nothing new
    let v = run(&["review", "one", "-m", "Change it", "--request-changes"]);
    assert_eq!(v["records"]["mode"], "local");
    run(&["finish"]);
    run(&["ready", "--off"]);
    run(&["ready"]);
    run(&["split", "one", "--paths", "b.txt", "--name", "two", "Second"]);
    run(&["pull"]);
    run(&["ready"]);
    run(&["merge", "one"]);
    run(&["mark", "create", "prod"]);
    run(&["mark", "log", "prod", "hello"]);
    run(&["close", "two"]);
    run(&["branch", "reopen", "two"]);
    run(&["close", "two"]);
    w.task("three");
    run(&["merge", "three"]);
    run(&["mark", "move", "prod"]);
    run(&["op", "undo"]);
    run(&["mark", "delete", "prod"]);
    // an agent's turn: the hooks checkpoint and push
    let hook = |v: Value| {
        let mut p = json!({ "session_id": "s1", "cwd": w.app });
        p.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        w.env.hook(&w.app, p);
        check("a hook");
    };
    run(&["start", "--name", "four", "Fourth"]);
    hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "go" }));
    write("four.txt");
    hook(json!({ "hook_event_name": "Stop" }));
    let head = w.env.git(&w.app, &["rev-parse", "four"]);
    assert_eq!(w.env.git(&w.remote, &["rev-parse", "refs/heads/four"]), head, "the turn's code was pushed");
    // the records are all here, and complete
    let list = run(&["branch", "list", "--all"]);
    assert_eq!(list["branches"].as_array().unwrap().len(), 4, "{list:#}");
    run(&["verify"]);
    // a trailer or message says nothing of it
    let message = w.env.git(&w.remote, &["log", "--format=%B", "main"]);
    assert!(!message.to_lowercase().contains("records"), "{message}");
}

#[test]
fn a_fetch_leaves_local_records_alone() {
    let w = world();
    w.land("one");
    w.task("two");
    let other = w.env.root.join("other");
    w.env.ok(&w.env.root, &["clone", w.remote.to_str().unwrap(), "other"]);
    let before = w.here();
    w.local();
    // changed there, then all deleted there
    w.env.ok(&other, &["review", "two", "-m", "hm"]);
    w.ok(&["branch", "list"]);
    assert_eq!(w.here(), before);
    assert!(!w.fetch_refspecs().contains("refs/spruce"), "a plain `git fetch` neither: {}", w.fetch_refspecs());
    w.empty_remote();
    for args in [&["pull"][..], &["log"], &["verify"], &["mark", "list"], &["status"], &["op", "log"]] {
        w.ok(args);
    }
    w.env.git(&w.app, &["fetch", "--prune"]);
    assert_eq!(w.here(), before);
    assert_eq!(w.there(), "", "nothing was put back");
}

/// The order of docs/privacy.md: the setting, one look at it (`command`: the only one after the switch), the refs deleted on the
/// remote; then git's own fetch.
fn the_first_command_stops_a_plain_fetch(command: &str) {
    let w = world();
    w.land("one");
    w.task("two");
    let before = w.here();
    // as spruce up to 0.9.2 set it up
    for kind in ["spruce/branches", "spruce/marks", "marks"] {
        let spec = format!("+refs/{kind}/*:refs/{kind}/*");
        w.env.git(&w.app, &["config", "--add", "remote.origin.fetch", &spec]);
    }
    w.local();
    w.ok(&[command]);
    assert_eq!(w.fetch_refspecs(), "+refs/heads/*:refs/remotes/origin/*");
    w.empty_remote();
    w.env.git(&w.app, &["fetch", "--prune"]);
    assert_eq!(w.here(), before);
}

#[test]
fn records_as_the_first_command_stops_a_plain_fetch() {
    the_first_command_stops_a_plain_fetch("records");
}

#[test]
fn doctor_as_the_first_command_stops_a_plain_fetch() {
    the_first_command_stops_a_plain_fetch("doctor");
}

/// Refspecs that come back (an init by an older spruce) go with the next command, those of journals too; others stay.
#[test]
fn every_command_takes_the_refspecs_out_and_no_others() {
    let w = world();
    w.ok(&["start", "--name", "one", "First"]);
    let add = |spec: &str| w.env.git(&w.app, &["config", "--add", "remote.origin.fetch", spec]);
    add("+refs/notes/*:refs/notes/*");
    let own = "+refs/heads/*:refs/remotes/origin/*\n+refs/notes/*:refs/notes/*";
    w.local();
    for args in [&["status"][..], &["commit"]] {
        // as an init of a project whose journals are fetched leaves it
        for kind in ["branches", "marks"] {
            let spec = format!("+refs/spruce/{kind}/*:refs/spruce/{kind}/*");
            if !w.fetch_refspecs().contains(&spec) {
                add(&spec);
            }
        }
        for kind in ["journal", "journal-meta"] {
            add(&format!("+refs/spruce/{kind}/*:refs/spruce/remotes/origin/{kind}/*"));
        }
        std::fs::write(w.app.join("more.txt"), "more").unwrap();
        w.ok(args);
        assert_eq!(w.fetch_refspecs(), own, "{args:?}");
    }
}

#[test]
fn status_and_doctor_say_it_in_one_line() {
    let w = world();
    let quiet = |args: &[&str]| assert!(!w.text(args).0.contains("records are"), "{args:?}");
    quiet(&["status"]);
    let nothing_left = |mode: &str, reason: Value| json!({ "mode": mode, "reason": reason, "pending": 0, "conflicts": 0, "held": 0, "conflicted": [] });
    assert_eq!(w.ok(&["status"])["records"], nothing_left("remote", Value::Null));
    w.local();
    let says = |args: &[&str]| w.text(args).0.lines().filter(|l| l.contains("records are local")).count();
    assert_eq!((says(&["status"]), says(&["doctor"])), (1, 1));
    w.ok(&["start", "--name", "one", "First"]);
    assert_eq!((says(&["status"]), says(&["locks"]), says(&["review"])), (1, 1, 1));
    assert_eq!(w.ok(&["status"])["records"], nothing_left("local", json!("config")));
}

#[test]
fn the_personal_config_wins_and_a_bad_value_is_refused() {
    let w = world();
    std::fs::write(w.app.join(".spruce/config.toml"), "records = \"local\"\n").unwrap();
    w.personal(&w.app, "records = \"remote\"");
    assert_eq!(w.ok(&["status"])["records"]["mode"], "remote");
    w.personal(&w.app, "");
    assert_eq!(w.ok(&["status"])["records"]["mode"], "local");
    w.personal(&w.app, "records = \"here\"");
    let (code, v) = w.env.spruce(&w.app, &["status"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_config")), "{v:#}");
}

#[test]
fn the_switch_back_publishes_only_when_told_to() {
    let w = world();
    w.land("one");
    let shared = w.there();
    w.local();
    w.land("two");
    w.ok(&["mark", "create", "prod"]);
    w.task("three");
    let kept = w.here();
    assert_eq!(w.there(), shared, "nothing was deleted there or sent");
    let (code, v) = w.env.spruce(&w.app, &["records", "publish", "--yes"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("records_local")));

    w.personal(&w.app, "records = \"remote\"");
    // every command goes on as before
    w.ok(&["pull"]);
    w.ok(&["status"]);
    w.ok(&["desc", "Task three, said again"]);
    assert_eq!(w.there(), shared);
    assert_eq!(w.ok(&["status"])["records"]["reason"], "not_published");
    let kept_then = w.here();
    assert_eq!(kept_then.lines().count(), kept.lines().count());
    // shown first
    let v = w.ok(&["records", "publish"]);
    let names: Vec<&str> = v["publish"].as_array().unwrap().iter().map(|r| r["ref"].as_str().unwrap()).collect();
    assert_eq!(names, ["refs/spruce/branches/three", "refs/spruce/branches/two", "refs/spruce/marks/prod"]);
    assert!(v["commits"].as_u64().unwrap() > 3 && v["published"] == false, "{v:#}");
    assert_eq!(w.there(), shared);
    let v = w.ok(&["records", "publish", "--yes"]);
    assert_eq!(v["published"], true);
    assert_eq!((w.there(), w.here()), (kept_then.clone(), kept_then));
    assert_eq!(w.ok(&["status"])["records"]["mode"], "remote");
    assert!(!w.fetch_refspecs().contains("refs/spruce/branches/"), "a plain fetch still leaves them alone");
    // shared from now on
    w.ok(&["desc", "Task three, shared"]);
    assert_eq!(w.there(), w.here());
}

#[test]
fn records_changed_on_both_sides_are_not_overwritten_unasked() {
    for (side, comments) in [("ours", ["mine"]), ("theirs", ["theirs"])] {
        let w = world();
        w.task("one");
        w.task("two");
        let other = w.env.root.join("other");
        w.env.ok(&w.env.root, &["clone", w.remote.to_str().unwrap(), "other"]);
        w.local();
        w.ok(&["review", "one", "-m", "mine"]);
        w.env.ok(&other, &["review", "one", "-m", "theirs"]);
        w.env.ok(&other, &["review", "two", "-m", "only there"]);
        w.personal(&w.app, "");
        let there = w.there();
        let v = w.ok(&["records", "publish"]);
        assert_eq!(v["diverged"].as_array().unwrap().len(), 1, "{v:#}");
        let (code, v) = w.env.spruce(&w.app, &["records", "publish", "--yes"]);
        assert_eq!((code, v["error"]["kind"].as_str()), (5, Some("records_diverged")));
        assert_eq!(w.there(), there);
        w.ok(&["records", "publish", "--yes", "--diverged", side]);
        assert_eq!(w.there(), w.here());
        let of = |name: &str| -> Vec<String> {
            let v = w.ok(&["review", name]);
            v["comments"].as_array().unwrap().iter().map(|c| c["text"].as_str().unwrap().to_string()).collect()
        };
        assert_eq!(of("one"), comments);
        assert_eq!(of("two"), ["only there"], "what is newer there comes with the fetch");
    }
}

#[test]
fn a_remote_that_lost_all_records_takes_none_from_the_clone() {
    let w = world();
    for n in ["one", "two", "three"] {
        w.land(n);
    }
    w.ok(&["mark", "create", "prod"]);
    let before = w.here();
    w.empty_remote();
    let (_, err) = w.text(&["log"]);
    for part in ["no longer has 4 of the 4 records", "records = \"local\"", "records publish", "records discard"] {
        assert!(err.contains(part), "{part}: {err}");
    }
    assert_eq!(w.here(), before);
    // said in `status` until a person decides; nothing is put back by itself
    assert_eq!(w.ok(&["status"])["records"]["reason"], "remote_emptied");
    w.ok(&["verify"]);
    w.land("four");
    assert_eq!(w.there(), "");
    assert!(w.here().contains("branches/four"));
    assert!(!w.app.join(".git/spruce/records-fetching").exists());

    // the deletion is taken over only when asked twice
    let v = w.ok(&["records", "discard"]);
    assert_eq!(v["discard"].as_array().unwrap().len(), 5, "{v:#}");
    assert!(w.here().contains("branches/four"));
    w.ok(&["records", "discard", "--yes"]);
    assert_eq!(w.here(), "");
    assert_eq!(w.ok(&["status"])["records"]["mode"], "remote");
    w.task("five");
    assert_eq!(w.there(), w.here());
    assert!(w.there().contains("branches/five"));
}

#[test]
fn a_change_of_a_task_after_the_remote_was_emptied_works_on() {
    let w = world();
    w.land("one");
    w.task("two");
    let before = w.here();
    w.empty_remote();
    w.ok(&["ready", "--off"]);
    assert_eq!(w.there(), "");
    assert_eq!(w.here().lines().count(), before.lines().count());
    assert_eq!(w.ok(&["status"])["records"]["reason"], "remote_emptied");
}

#[test]
fn an_interrupted_fetch_does_not_lose_them() {
    let w = world();
    w.land("one");
    w.land("two");
    let before = w.here();
    w.empty_remote();
    // killed after git pruned: the refs are gone, the note of the fetch is there
    let note: String = before.clone() + "\n";
    std::fs::write(w.app.join(".git/spruce/records-fetching"), note).unwrap();
    for l in before.lines() {
        w.env.git(&w.app, &["update-ref", "-d", l.split_once(' ').unwrap().1]);
    }
    w.ok(&["log"]);
    assert_eq!(w.here(), before);
}

#[test]
fn one_record_deleted_elsewhere_still_goes() {
    let w = world();
    w.land("one");
    let other = w.env.root.join("other");
    w.env.ok(&w.env.root, &["clone", w.remote.to_str().unwrap(), "other"]);
    w.env.ok(&other, &["mark", "create", "prod"]);
    w.ok(&["log"]);
    assert!(w.here().contains("refs/marks/prod"));
    w.env.ok(&other, &["mark", "delete", "prod"]);
    let (_, err) = w.text(&["log"]);
    assert!(err.is_empty(), "{err}");
    assert!(!w.here().contains("prod"));
    // the last one of all goes too
    w.env.git(&w.remote, &["update-ref", "-d", "refs/spruce/branches/one"]);
    w.ok(&["log"]);
    assert_eq!(w.here(), "");
    assert_eq!(w.ok(&["status"])["records"]["mode"], "remote");
}

#[test]
fn linked_worktrees_follow_whatever_their_branch_says() {
    let w = world();
    // a worktree from before the setting
    w.ok(&["start", "--name", "old", "--worktree", "--dir", "../old", "Old"]);
    let old = w.env.root.join("old");
    let there = w.there();
    // the project's config, in one worktree only
    let config = w.app.join(".spruce/config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, text.replace("records = \"remote\"", "records = \"local\" ")).unwrap();
    w.ok(&["status"]);
    std::fs::write(old.join("f.txt"), "f").unwrap();
    w.env.ok(&old, &["finish", "--desc", "Old task"]);
    assert_eq!(w.there(), there, "the other worktree sends no record either");
    assert!(w.everything_there().contains("refs/heads/old"));
    assert_eq!(w.env.ok(&old, &["status"])["records"]["mode"], "local");
    // the personal one covers all of them
    w.local();
    assert_eq!(w.env.ok(&old, &["status"])["records"]["reason"], "config");
}

#[test]
fn a_clone_of_a_project_with_local_records_is_local_from_the_start() {
    let w = world();
    w.land("one");
    w.ok(&["start", "--name", "conf", "Local records"]);
    std::fs::write(w.app.join(".spruce/config.toml"), "records = \"local\"\n").unwrap();
    w.ok(&["finish", "--desc", "Keep records local"]);
    w.ok(&["merge", "conf"]);
    let other = w.env.root.join("other");
    w.env.ok(&w.env.root, &["clone", w.remote.to_str().unwrap(), "other"]);
    assert_eq!(refs_of(&w.env, &other), "", "records do not travel");
    let specs = w.env.git(&other, &["config", "--get-all", "remote.origin.fetch"]);
    assert_eq!(specs, "+refs/heads/*:refs/remotes/origin/*");
}

/// Journals have their own setting: the project's remote gets none, a journal repository of one's own does.
#[test]
fn journals_follow_their_own_mode() {
    let w = world();
    let journals = w.env.root.join("journals.git");
    w.env.git(&w.env.root, &["init", "-q", "--bare", "journals.git"]);
    let set = |journal: &str| {
        let text = format!("records = \"local\"\n[journal]\npush = \"all\"\n{journal}\n");
        std::fs::write(w.app.join(".git/spruce/config.toml"), text).unwrap();
    };
    let turn = |session: &str| {
        for e in ["UserPromptSubmit", "Stop"] {
            let p = json!({ "session_id": session, "cwd": w.app, "hook_event_name": e, "prompt": "go" });
            w.env.hook(&w.app, p);
        }
        w.ok(&["push"]);
    };
    set("");
    w.ok(&["start", "--name", "one", "First"]);
    turn("normal-1");
    assert!(w.env.git(&w.app, &["for-each-ref", "refs/spruce/journal"]).contains("normal-1"));
    set("mode = \"local\"");
    turn("local-1");
    set(&format!("mode = \"remote\"\nremote = \"{}\"", journals.display()));
    turn("remote-1");
    assert!(w.env.git(&journals, &["for-each-ref"]).contains("remote-1"));
    let all = w.everything_there();
    assert!(all.lines().all(|r| r.starts_with("refs/heads/")), "{all}");
}

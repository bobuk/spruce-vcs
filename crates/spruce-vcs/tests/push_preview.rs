//! `push --dry-run`, `finish --dry-run`, `merge --dry-run`: what they say would be sent is what the server has after the
//! real command, in every mode of the journal, and they leave nothing behind, here or there.

mod common;
use common::*;
use spruce_vcs_core::meta;
use spruce_vcs_core::repo::{Options, RefUpdate, Repo};
use std::collections::BTreeMap;

const PROMPT: &str = "PROMPT-MARK";
const REPLY: &str = "REPLY-MARK";
const OUTPUT: &str = "OUTPUT-MARK";
/// In a file nobody commits: only snapshots have it.
const SNAPSHOT: &str = "SNAPSHOT-MARK";

type Refs = BTreeMap<String, String>;

struct World {
    env: Env,
    app: PathBuf,
    origin: PathBuf,
    journal: PathBuf,
}

/// Task `t1` with one commit that was not pushed, and journals by `config` (the personal `[journal]`).
fn world(config: &str) -> World {
    let env = Env::new();
    let (app, origin) = (env.root.join("app"), env.root.join("origin.git"));
    let journal = env.root.join("journal.git");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("README.md"), "hi\n").unwrap();
    env.ok(&app, &["init", "--create-remote", origin.to_str().unwrap()]);
    env.git(&env.root, &["init", "-q", "--bare", journal.to_str().unwrap()]);
    let w = World { env, app, origin, journal };
    w.config(config);
    w.env.ok(&w.app, &["start", "--name", "t1", "The task"]);
    w.commit("a.txt");
    w
}

impl World {
    fn config(&self, text: &str) {
        let f = self.app.join(".git/spruce/config.toml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text.replace("JOURNAL", self.journal.to_str().unwrap())).unwrap();
    }

    fn commit(&self, file: &str) {
        std::fs::write(self.app.join(file), file).unwrap();
        self.env.ok(&self.app, &["commit"]);
    }

    fn record(&self, kind: &str, data: Value) {
        let data = data.to_string();
        self.env
            .ok(&self.app, &["journal", "record", "--type", kind, "--session", "s1", "--no-snapshot", "--data", &data]);
    }

    /// A prompt, a command with output, a reply, and a snapshot with a file that is gone again after it.
    fn work(&self, n: u32) {
        let scratch = self.app.join("scratch.txt");
        std::fs::write(&scratch, format!("{SNAPSHOT} {n}")).unwrap();
        self.env.hook(
            &self.app,
            json!({ "session_id": "s1", "cwd": self.app, "hook_event_name": "UserPromptSubmit", "prompt": PROMPT }),
        );
        std::fs::remove_file(scratch).unwrap();
        self.record("tool", json!({ "tool": "Bash", "input": { "command": "ls" }, "output": OUTPUT }));
        self.record("message", json!({ "text": REPLY }));
    }

    fn refs(&self, dir: &Path) -> Refs {
        let all = self.env.git(dir, &["for-each-ref", "--format=%(refname) %(objectname)"]);
        all.lines().filter_map(|l| l.split_once(' ')).map(|(r, c)| (r.into(), c.into())).collect()
    }

    fn servers(&self) -> [Refs; 2] {
        [self.refs(&self.origin), self.refs(&self.journal)]
    }

    /// The ids of every object of a repository.
    fn objects(&self, dir: &Path) -> String {
        self.env.git(dir, &["cat-file", "--batch-all-objects", "--batch-check=%(objectname)"])
    }

    /// What objects of `dir` hold, as text.
    fn texts(&self, dir: &Path, ids: &[&str]) -> String {
        let list = self.env.root.join("ids");
        std::fs::write(&list, ids.join("\n") + "\n").unwrap();
        let mut c = self.env.cmd("git", dir, &["cat-file", "--batch"]);
        let out = c.stdin(std::fs::File::open(list).unwrap()).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Everything a dry run must leave as it is.
    fn all_of_it(&self) -> (Refs, String, String, [Refs; 2]) {
        let status = self.env.git(&self.app, &["status", "--porcelain=v2", "--branch"]);
        (self.refs(&self.app), self.objects(&self.app), status, self.servers())
    }

    /// Run `args` with `--dry-run`, then for real: what the first said is what the servers got. Returns what it said.
    fn check(&self, args: &[&str]) -> Value {
        self.env.git(&self.app, &["fetch", "-q"]);
        let before = self.all_of_it();
        let v = self.env.ok(&self.app, &[args, &["--dry-run"]].concat());
        assert!(before == self.all_of_it(), "{args:?} --dry-run changed something");
        let stored: [String; 2] = [&self.origin, &self.journal].map(|d| self.objects(d));
        let sent = &v["would_send"];
        self.env.ok(&self.app, args);

        let after = self.servers();
        for (i, role) in ["project", "journal"].into_iter().enumerate() {
            let (was, now) = (&before.3[i], &after[i]);
            let to = sent["destinations"].as_array().unwrap().iter().find(|d| d["role"] == role);
            let mut said: BTreeMap<String, (Value, Value)> = BTreeMap::new();
            let mut exact = vec![];
            if let Some(to) = to {
                let sessions = to["journals"]["sessions"].as_array().cloned().unwrap_or_default();
                exact.extend(sessions.iter().map(|s| s["ref"].as_str().unwrap().to_string()));
                let list = |k: &str| to[k].as_array().unwrap().clone();
                for r in [list("branches"), list("records"), sessions].concat() {
                    said.insert(r["ref"].as_str().unwrap().into(), (r["from"].clone(), r["to"].clone()));
                }
            }
            let mut got: BTreeMap<String, (Value, Value)> = BTreeMap::new();
            for r in was.keys().chain(now.keys()) {
                if was.get(r) != now.get(r) {
                    got.insert(r.clone(), (json!(was.get(r)), json!(now.get(r))));
                }
            }
            assert_eq!(said.keys().collect::<Vec<_>>(), got.keys().collect::<Vec<_>>(), "{args:?} {role}: {sent:#}");
            for (r, (from, id)) in &said {
                assert_eq!(*from, got[r].0, "{r}");
                assert_eq!(id.is_null(), got[r].1.is_null(), "{r}");
                // (commits made by the command have its time)
                if exact.contains(r) || args == ["push"] && r.starts_with("refs/heads/") {
                    assert_eq!(*id, got[r].1, "{r}");
                }
            }
            // what the journals are said to have is in what arrived
            let dir = [&self.origin, &self.journal][i];
            let ids = self.objects(dir);
            let new: Vec<&str> = ids.lines().filter(|l| !stored[i].contains(l)).collect();
            let text = self.texts(dir, &new);
            for (what, mark) in [("prompts", PROMPT), ("replies", REPLY), ("output", OUTPUT), ("snapshots", SNAPSHOT)] {
                let says = to.is_some_and(|t| t["journals"]["contains"][what] == true);
                assert_eq!(says, text.contains(mark), "{args:?} {role} {what}: {sent:#}");
            }
        }
        v
    }

    /// The whole life of a task.
    fn life(&self) -> [Value; 4] {
        self.work(1);
        let first = self.check(&["push"]);
        // nothing is left of it
        let again = self.check(&["push"]);
        assert_eq!(again["would_send"]["destinations"], json!([]), "{again:#}");
        self.record("message", json!({ "text": format!("more {REPLY}") }));
        self.env.ok(&self.app, &["lock", "a.txt"]);
        std::fs::write(self.app.join("b.txt"), "b").unwrap();
        let finish = self.check(&["finish", "--desc", "Done"]);
        assert_eq!(finish["would_commit"], true);
        self.work(2);
        let merge = self.check(&["merge", "t1"]);
        [first, again, finish, merge]
    }
}

fn project(v: &Value) -> &Value {
    let all = v["would_send"]["destinations"].as_array().unwrap();
    all.iter().find(|d| d["role"] == "project").unwrap_or(&Value::Null)
}

fn asked(contains: &Value) -> [bool; 4] {
    ["prompts", "replies", "output", "snapshots"].map(|k| contains[k].as_bool().unwrap())
}

#[test]
fn full_journals() {
    let w = world("[journal]\npush = \"all\"\n");
    let [first, _, finish, merge] = w.life();
    let p = project(&first);
    assert_eq!((&p["remote"], &p["visibility"]), (&json!("origin"), &json!("unknown")), "{p:#}");
    assert_eq!(p["push_urls"], json!([w.origin]));
    assert_eq!((&p["branches"][0]["commit_count"], &p["branches"][0]["first"]), (&json!(1), &json!(false)), "{p:#}");
    assert_eq!(p["journals"]["kind"], "full");
    assert_eq!(asked(&p["journals"]["contains"]), [true; 4]);
    assert_eq!(p["journals"]["contains"]["counts"]["steps"], 3);
    assert!(p["bytes"]["journals"].as_u64().unwrap() > 0, "{p:#}");
    // who can read a folder is not known: it counts as public
    let kinds = p["first_public"]["new_kinds"].as_array().unwrap();
    assert!(kinds.contains(&json!("journals_full")), "{p:#}");
    assert!(p["first_public"]["refs"].as_array().unwrap().contains(&json!("refs/spruce/journal/s1")));
    // later, only what is new counts
    let p = project(&finish);
    assert_eq!(p["journals"]["contains"]["counts"]["steps"], 1);
    assert_eq!(asked(&p["journals"]["contains"]), [false, true, false, false], "{p:#}");
    assert_eq!(p["first_public"]["new_kinds"], json!([]), "{p:#}");
    let p = project(&merge);
    let gone = p["branches"].as_array().unwrap().iter().find(|b| b["name"] == "t1").unwrap();
    assert_eq!(gone["change"], "delete");
    assert!(p["records"].as_array().unwrap().iter().any(|r| r["kind"] == "locks"), "the lock is released: {p:#}");
}

#[test]
fn metadata_journals() {
    let w = world("[journal]\npush = \"metadata\"\n");
    let [first, ..] = w.life();
    let j = &project(&first)["journals"];
    assert_eq!(j["kind"], "metadata");
    assert_eq!((&j["contains"]["output"], &j["contains"]["snapshots"]), (&json!(false), &json!(false)), "{j:#}");
}

#[test]
fn journals_that_stay() {
    for config in [
        "[journal]\npush = \"none\"\n",
        "[journal]\npush = \"all\"\nmode = \"local\"\n",
        "records = \"local\"\n[journal]\npush = \"all\"\n",
    ] {
        let w = world(config);
        let [first, ..] = w.life();
        assert!(first["would_send"]["journals_stay"].is_string(), "{config}: {first:#}");
        assert!(project(&first)["journals"].is_null(), "{config}: {first:#}");
        if config.starts_with("records") {
            assert_eq!(project(&first)["records"], json!([]), "{first:#}");
        }
    }
}

#[test]
fn journals_of_another_repository() {
    for push in ["all", "metadata"] {
        let w = world(&format!("[journal]\npush = \"{push}\"\nmode = \"remote\"\nremote = \"JOURNAL\"\n"));
        let [first, ..] = w.life();
        assert!(project(&first)["journals"].is_null(), "{first:#}");
        let to = &first["would_send"]["destinations"][1];
        assert_eq!((&to["role"], &to["push_urls"]), (&json!("journal"), &json!([w.journal])), "{to:#}");
        assert_eq!(to["journals"]["kind"], if push == "all" { "full" } else { "metadata" });
    }
}

#[test]
fn journals_that_are_not_fetched_are_asked_for() {
    let w = world("[journal]\npush = \"all\"\nfetch = \"none\"\n");
    w.work(1);
    w.check(&["push"]);
    // as in a clone that never saw what the remote has
    for r in w.refs(&w.app).keys().filter(|r| r.starts_with("refs/spruce/remotes/origin/journal")) {
        w.env.git(&w.app, &["update-ref", "-d", r]);
    }
    w.record("message", json!({ "text": format!("more {REPLY}") }));
    let v = w.env.ok(&w.app, &["push", "--dry-run"]);
    let s = &project(&v)["journals"]["sessions"][0];
    assert_eq!((&s["first"], &s["contains"]["counts"]["steps"]), (&json!(false), &json!(1)), "{v:#}");
    assert_eq!(project(&v)["first_public"]["new_kinds"], json!([]));
}

#[test]
fn records_that_wait_go_along() {
    let w = world("[journal]\npush = \"none\"\n");
    w.check(&["push"]);
    // the record of another task, changed here and not sent yet
    w.env.ok(&w.app, &["start", "--name", "t2", "Another"]);
    w.commit("b.txt");
    w.env.ok(&w.app, &["push"]);
    w.env.ok(&w.app, &["switch", "t1"]);
    let config = ("GIT_CONFIG_GLOBAL".to_string(), w.env.gitconfig.to_str().unwrap().to_string());
    let repo = Repo::open(&w.app, Options { git_env: vec![config], ..Options::from_config() }).unwrap();
    let (mut m, old) = meta::read(&repo.git, "t2").unwrap().unwrap();
    m.description = "changed here".into();
    let new = meta::write(&repo.git, &m, &[old.clone(), m.head.clone()], "desc").unwrap();
    let dst = "refs/spruce/branches/t2".to_string();
    repo.update_local(&[RefUpdate { src: Some(new.clone()), dst: dst.clone(), expect: Some(old) }]).unwrap();
    w.commit("c.txt");
    let v = w.check(&["push"]);
    let records = project(&v)["records"].as_array().unwrap();
    assert!(records.iter().any(|r| r["ref"] == json!(dst) && r["to"] == json!(new)), "{v:#}");
}

#[test]
fn what_the_real_command_would_refuse() {
    let w = world("[journal]\npush = \"none\"\n");
    w.env.ok(&w.app, &["finish", "--desc", "Done"]);
    std::fs::write(w.app.join("left.txt"), "left").unwrap();
    let v = w.env.ok(&w.app, &["merge", "t1", "--dry-run"]);
    assert_eq!((&v["mergeable"], &v["would_send"]), (&json!(true), &Value::Null), "{v:#}");
    assert_eq!(v["would_refuse"]["kind"], "dirty", "{v:#}");
    std::fs::remove_file(w.app.join("left.txt")).unwrap();
    // offline nobody is asked
    let v = w.env.ok(&w.app, &["merge", "t1", "--dry-run", "--offline"]);
    assert_eq!((&v["would_send"], &v["would_refuse"]), (&Value::Null, &Value::Null), "{v:#}");
    // rewritten: refused without --force, shown with it
    w.env.git(&w.app, &["commit", "-q", "--amend", "-m", "other"]);
    for more in [&[][..], &["--dry-run"]] {
        let (code, v) = w.env.spruce(&w.app, &[&["push"], more].concat());
        assert_eq!((code, &v["error"]["kind"]), (5, &json!("diverged")), "{v:#}");
    }
    let v = w.check(&["push", "--force"]);
    assert_eq!(project(&v)["branches"][0]["change"], "replace", "{v:#}");
}

#[test]
fn people_read_it_in_words() {
    let w = world("[journal]\npush = \"all\"\n");
    w.work(1);
    let out = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.app, &["push", "--dry-run"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    for part in [
        "nothing was sent",
        "take it for public",
        "texts of prompts: YES, in 1 step(s)",
        "replies of the agent: YES",
        "output of commands: YES",
        "snapshots of files: YES",
        "PUBLISHED FOR THE FIRST TIME",
        "full journals",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

/// `gh` says who can read a repository on github.com; what is new in a private one is not pointed out.
#[cfg(unix)]
#[test]
fn a_private_repository() {
    use std::os::unix::fs::PermissionsExt;
    let w = world("[journal]\npush = \"all\"\n");
    w.work(1);
    let bin = w.env.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    w.env.git(&w.app, &["config", "remote.origin.pushurl", "https://user:secret@github.com/o/n.git"]);
    for (visibility, first) in [("PRIVATE", false), ("PUBLIC", true)] {
        let gh = bin.join("gh");
        let answer = json!({ "nameWithOwner": "o/n", "visibility": visibility });
        std::fs::write(&gh, format!("#!/bin/sh\necho '{answer}'\n")).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut c = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.app, &["--json", "push", "--dry-run"]);
        let out = c.env("PATH", &path).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let v: Value = serde_json::from_str(&text).unwrap();
        let p = project(&v);
        assert_eq!(p["visibility"], visibility.to_lowercase(), "{v:#}");
        assert_eq!((&p["repository"], p["first_public"].is_object()), (&json!("o/n"), first), "{v:#}");
        assert!(!text.contains("secret"), "{text}");
    }
}

/// The branch of a PR on a fork gets the code too, whatever the project's own remote has.
#[test]
fn the_fork_of_a_pr() {
    let w = world("[journal]\npush = \"none\"\n");
    let fork = w.env.root.join("fork.git");
    w.env.git(&w.env.root, &["init", "-q", "--bare", fork.to_str().unwrap()]);
    w.env.git(&w.app, &["remote", "add", "fork", fork.to_str().unwrap()]);
    w.env.ok(&w.app, &["push"]);
    let config = ("GIT_CONFIG_GLOBAL".to_string(), w.env.gitconfig.to_str().unwrap().to_string());
    let repo = Repo::open(&w.app, Options { git_env: vec![config], ..Options::from_config() }).unwrap();
    let pr = json!({ "host": "github.com", "repo": "o/n", "number": 1, "author": "a", "url": "https://github.com/o/n/pull/1", "remote": "fork",
                     "head_branch": "theirs" });
    meta::mutate(&repo, "t1", "pr", |m| {
        m.pr = Some(serde_json::from_value(pr.clone()).unwrap());
        Ok(())
    })
    .unwrap();
    for first in [true, false] {
        w.commit(if first { "b.txt" } else { "c.txt" });
        let v = w.env.ok(&w.app, &["push", "--dry-run"]);
        let all = v["would_send"]["destinations"].as_array().unwrap();
        let to = all.iter().find(|d| d["role"] == "pr").unwrap();
        let b = &to["branches"][0];
        assert_eq!(
            (&to["remote"], &b["ref"], &b["first"]),
            (&json!("fork"), &json!("refs/heads/theirs"), &json!(first))
        );
        assert_eq!(b["commit_count"], if first { 2 } else { 1 }, "{v:#}");
        let done = w.env.ok(&w.app, &["push"]);
        assert_eq!(done["pr_push"]["pushed"], true, "{done:#}");
        assert_eq!(json!(w.refs(&fork)["refs/heads/theirs"]), b["to"]);
    }
    let v = w.env.ok(&w.app, &["push", "--dry-run"]);
    assert_eq!(v["would_send"]["destinations"], json!([]), "{v:#}");
}

/// Safe mode refuses in the dry run what it refuses in the push.
#[test]
fn safe_mode_refuses_the_same() {
    let w = world("[journal]\npush = \"none\"\n");
    let secret = format!("ghp_{}", "aB3dE6gH9jK2mN5pQ8rS1tU4vW7xY0zA2bC4");
    std::fs::write(w.app.join("k.txt"), format!("token = \"{secret}\"\n")).unwrap();
    w.env.git(&w.app, &["add", "k.txt"]);
    w.env.git(&w.app, &["commit", "-q", "-m", "x"]);
    let before = w.all_of_it();
    let dry = w.env.spruce(&w.app, &["--safe", "push", "--dry-run"]);
    assert!(before == w.all_of_it());
    let real = w.env.spruce(&w.app, &["--safe", "push"]);
    assert_eq!((dry.0, &dry.1["error"]["kind"]), (real.0, &real.1["error"]["kind"]), "{:#}", dry.1);
    assert_eq!(dry.1["error"]["kind"], "safe_blocked", "{:#}", dry.1);
    assert!(!dry.1.to_string().contains(&secret));
}

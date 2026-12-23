//! What a repository that others can read gets of agents' work: short metadata of journals and anonymous copies of task
//! and mark records, whoever publishes them and however; and what `spruce doctor` says of what is there already.
//!
//! GitHub is a folder here (`common/github.rs`): `remote.git` is `github.com/fixture/remote`, and `gh` is a script that
//! answers what a test tells it. Nothing leaves the machine.

mod common;
use common::*;
use spruce_vcs_core::journal::{self, Rec};
use spruce_vcs_core::meta::{self, BranchMeta, Conflict, ForkedFrom, Reverted, Revision, Status};
use spruce_vcs_core::ops::{branch, work};
use spruce_vcs_core::policy::PolicyOverride;
use spruce_vcs_core::repo::RefUpdate;
use spruce_vcs_core::review::{self, Verdict};
use spruce_vcs_core::{Identity, JournalPush, Options, Repo, Step, marks};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

const QUESTION: &str = "repo view github.com/fixture/remote --json nameWithOwner,visibility";

/// The line `spruce init` wrote into `.spruce/config.toml` up to 0.9.2.
const OLD_LINE: &str = "push = \"all\"                # all | metadata (events without tool output, thinking, transcript, snapshots) | none";
const OLD_HEAD: &str = "# spruce configuration. Personal overrides go to .git/spruce/config.toml (not committed).";

/// Seeded where people and agents write, one for each kind of place. None of them may be published.
const CANARIES: [&str; 8] = [
    "PROMPT-CANARY",
    "OUTPUT-CANARY",
    "/home/canary-user",
    "canary-host.example",
    "ACCOUNT-CANARY",
    "NAME-CANARY",
    "TALK-CANARY",
    "FIELD-CANARY",
];
const MAIL: &str = "ACCOUNT-CANARY@canary-host.example";

struct World {
    env: Env,
    app: PathBuf,
    remote: PathBuf,
}

struct Ran {
    code: i32,
    v: Value,
    /// Lines on stderr.
    said: Vec<String>,
}

impl Ran {
    /// The lines about who can read the remote.
    fn notices(&self) -> Vec<&String> {
        self.said.iter().filter(|l| l.contains("origin is ")).collect()
    }
}

/// A repository whose remote `gh` says is `answer` (see `common/bin/gh`).
fn world(answer: &str) -> World {
    let w = bare_world(answer);
    let r = w.run(&w.env.root, &["init", "app", "--create-remote", "remote.git"]);
    assert_eq!(r.code, 0, "{:?} {:#}", r.said, r.v);
    w.asked();
    w
}

fn bare_world(answer: &str) -> World {
    let env = Env::new();
    let w = World { app: env.root.join("app"), remote: env.root.join("remote.git"), env };
    w.say("remote", answer);
    w
}

fn add(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn hook_script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl World {
    /// What `gh` says of github.com/fixture/<name> from now on.
    fn say(&self, name: &str, answer: &str) {
        let f = self.env.root.join(".gh/fixture").join(name);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, answer).unwrap();
    }

    /// What `gh` was asked since the last call.
    fn asked(&self) -> Vec<String> {
        let log = self.env.root.join(".gh/log");
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        text.lines().map(String::from).collect()
    }

    fn run(&self, dir: &Path, args: &[&str]) -> Ran {
        self.run_with(dir, &[], args)
    }

    /// `--json`: stdout is one JSON document, whatever is said besides.
    fn run_with(&self, dir: &Path, envs: &[(&str, &str)], args: &[&str]) -> Ran {
        let args = [&["--json"], args].concat();
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &args);
        let out = c.envs(envs.iter().copied()).stdin(Stdio::null()).output().unwrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let v = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{args:?}: {e}: {stdout:?} {stderr}"));
        Ran { code: out.status.code().unwrap_or(-1), v, said: stderr.lines().map(String::from).collect() }
    }

    fn ok(&self, dir: &Path, args: &[&str]) -> Ran {
        let r = self.run(dir, args);
        assert_eq!(r.code, 0, "spruce {args:?}: {:#} {:?}", r.v, r.said);
        r
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        self.env.git(dir, args)
    }

    /// The personal config: `text` alone, and commands that read fetch every time.
    fn personal(&self, dir: &Path, text: &str) {
        let f = dir.join(".git/spruce/config.toml");
        let _ = std::fs::remove_file(&f);
        add(&f, &format!("{text}\n[git]\nfetch_fresh_secs = 0\n"));
    }

    fn open(&self, dir: &Path) -> Repo {
        self.open_with(dir, None, "ACCOUNT-CANARY", MAIL)
    }

    fn open_with(&self, dir: &Path, journal_push: Option<JournalPush>, name: &str, email: &str) -> Repo {
        let identity = Identity { name: name.into(), email: email.into(), signing_key: None };
        let o =
            Options { identity: Some(identity), git_env: self.env.git_env(), journal_push, ..Options::from_config() };
        Repo::open(dir, o).unwrap()
    }

    fn mate(&self, name: &str) -> PathBuf {
        self.env.ok(&self.env.root, &["clone", self.remote.to_str().unwrap(), name]);
        let dir = self.env.root.join(name);
        self.personal(&dir, "");
        dir
    }

    /// (ref, commit) of a repository under `prefixes`.
    fn refs(&self, dir: &Path, prefixes: &[&str]) -> BTreeMap<String, String> {
        let out = self.git(dir, &[&["for-each-ref", "--format=%(refname) %(objectname)"], prefixes].concat());
        out.lines().filter_map(|l| l.split_once(' ')).map(|(r, i)| (r.into(), i.into())).collect()
    }

    /// The refs of spruce on a server.
    fn service(&self, bare: &Path) -> BTreeMap<String, String> {
        self.refs(bare, &["refs/spruce", "refs/marks"])
    }

    fn under(&self, bare: &Path, prefix: &str) -> Vec<String> {
        self.refs(bare, &[prefix]).into_keys().collect()
    }

    /// Every object of a server that is not the history of its branches, reachable or not, and the names of the refs of
    /// spruce there.
    fn raw(&self, bare: &Path) -> String {
        let set = |args: &[&str]| -> BTreeSet<String> {
            self.git(bare, args).lines().filter_map(|l| l.split(' ').next()).map(String::from).collect()
        };
        let all = set(&["cat-file", "--batch-all-objects", "--batch-check"]);
        let code = set(&["rev-list", "--objects", "--branches"]);
        let mut text = format!("{:?}", self.service(bare));
        for id in all.difference(&code) {
            let kind = self.git(bare, &["cat-file", "-t", id]);
            let args = if kind == "tree" { ["ls-tree", id] } else { ["cat-file", "-p"] };
            let args = if kind == "tree" { args.to_vec() } else { vec![args[0], args[1], id] };
            text.push_str(&format!("\n{kind} {id}\n{}", self.git(bare, &args)));
        }
        text
    }

    /// Nothing seeded is on the server beside the code.
    fn assert_no_canary(&self, bare: &Path) {
        let raw = self.raw(bare);
        for c in CANARIES.iter().copied().chain([self.env.root.to_str().unwrap()]) {
            let at = raw.lines().find(|l| l.contains(c));
            assert!(at.is_none(), "{c} is published: {at:?}");
        }
    }

    /// Publish a step, a task and a mark from the command line.
    fn some_work(&self, dir: &Path) {
        self.ok(dir, &["start", "--name", "NAME-CANARY-task", "TALK-CANARY do it"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        self.record(dir, "NAME-CANARY-s", "PROMPT-CANARY one");
        self.ok(dir, &["commit", "--push"]);
        self.ok(dir, &["mark", "create", "NAME-CANARY-mark"]);
    }

    fn record(&self, dir: &Path, session: &str, text: &str) {
        let data = json!({ "output": "OUTPUT-CANARY" }).to_string();
        let args = ["journal", "record", "--type", "prompt", "--session", session, "--agent", "NAME-CANARY-agent"];
        self.ok(dir, &[&args[..], &["--summary", text, "--data", &data]].concat());
    }
}

/// The kinds of refs a server has: the part before the last name, `!` for one that has its own name.
fn kinds(refs: &BTreeMap<String, String>) -> BTreeSet<String> {
    let kind = |r: &String| {
        let (at, name) = r.rsplit_once('/').unwrap();
        let hidden = ["session-", "task-", "mark-"].iter().any(|p| {
            name.strip_prefix(p).is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        });
        format!("{at}{}", if hidden { "" } else { "!" })
    };
    refs.keys().map(kind).collect()
}

const COPIES: [&str; 4] = ["refs/marks", "refs/spruce/branches", "refs/spruce/journal-meta", "refs/spruce/marks"];
const FULL: [&str; 4] = ["refs/marks!", "refs/spruce/branches!", "refs/spruce/journal!", "refs/spruce/marks!"];

fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A value of a public copy: a number, a bool, or a string that nobody wrote.
fn is_bland(v: &Value) -> bool {
    let id = |s: &str| {
        let (kind, id) = s.split_once('-').unwrap_or_default();
        ["session", "agent", "task", "mark"].contains(&kind) && id.len() == 32
    };
    let time = |s: &str| {
        s.len() == 20
            && s.ends_with('Z')
            && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'T' | b'Z'))
    };
    let words = ["", "anonymous", "open", "merged", "closed", "prompt", "tool", "message", "other", "session.end"];
    match v {
        Value::String(s) => words.contains(&s.as_str()) || is_oid(s) || id(s) || time(s),
        Value::Array(a) => a.iter().all(is_bland),
        Value::Object(o) => o.values().all(is_bland),
        _ => true,
    }
}

/// Every key of a document, with the ones above it.
fn keys(v: &Value, above: &str, found: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => o.iter().for_each(|(k, v)| {
            found.insert(format!("{above}{k}"));
            keys(v, &format!("{above}{k}."), found);
        }),
        Value::Array(a) => a.iter().for_each(|v| keys(v, above, found)),
        _ => {}
    }
}

/// Every commit of every service ref: its file is alone, has only `allowed` fields with bland values, its message and
/// headers are of nobody, and its ancestry has no other commit.
fn assert_copies(w: &World, bare: &Path) {
    let allowed = |file: &str| -> Vec<&str> {
        match file {
            "event.json" => vec!["format", "seq", "time", "session", "agent", "branch", "type", "changed", "keep"],
            "mark.toml" => vec!["format", "name", "target", "paths", "paused", "created", "author"],
            _ => vec![
                "format",
                "name",
                "author",
                "created",
                "base",
                "status",
                "head",
                "ready_head",
                "merged_as",
                "parent",
                "parent_head",
                "split_from",
                "forked_from",
                "forked_from.session",
                "forked_from.step",
                "revisions",
                "revisions.n",
                "revisions.head",
                "revisions.base",
                "revisions.time",
                "revisions.desc",
                "reverted",
                "reverted.merged_as",
                "reverted.reverted_by",
            ],
        }
    };
    let code: BTreeSet<String> = w.git(bare, &["rev-list", "--branches"]).lines().map(String::from).collect();
    for (r, tip) in w.service(bare) {
        if r.starts_with("refs/marks/") {
            assert!(code.contains(&tip), "{r} is a commit of the code");
            continue;
        }
        let file = match () {
            _ if r.contains("/journal") => "event.json",
            _ if r.contains("/marks/") => "mark.toml",
            _ => "branch.toml",
        };
        for c in w.git(bare, &["rev-list", &tip]).lines() {
            assert!(!code.contains(c), "{r} leads to the code");
            assert_eq!(w.git(bare, &["ls-tree", "-r", "--name-only", c]), file, "{r}");
            let text = w.git(bare, &["show", &format!("{c}:{file}")]);
            let v: Value = match file {
                "event.json" => serde_json::from_str(&text).unwrap(),
                _ => serde_json::to_value(toml::from_str::<toml::Value>(&text).unwrap()).unwrap(),
            };
            let mut found = BTreeSet::new();
            keys(&v, "", &mut found);
            let allowed = allowed(file);
            assert!(found.iter().all(|k| allowed.contains(&k.as_str())), "{r}: {found:?}");
            assert!(is_bland(&v), "{r}: {v:#}");
            let raw = w.git(bare, &["cat-file", "-p", c]);
            let (head, msg) = raw.split_once("\n\n").unwrap();
            let names: Vec<&str> = head.lines().filter_map(|l| l.split(' ').next()).collect();
            assert!(names == ["tree", "author", "committer"] || names == ["tree", "parent", "author", "committer"]);
            for l in head.lines().skip_while(|l| !l.starts_with("author ")) {
                let (_, who) = l.split_once(' ').unwrap();
                let when = who.strip_prefix("spruce <spruce@public> ").and_then(|w| w.strip_suffix(" +0000"));
                assert!(when.is_some_and(|w| w.parse::<u64>().is_ok()), "{r}: {l}");
            }
            let word = |s: &str| s.len() <= 16 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'.' || b == b':');
            let good =
                |s: &str| word(s) || is_oid(s) || s.split_once("..").is_some_and(|(a, b)| is_oid(a) && is_oid(b));
            assert!(msg.split_whitespace().all(good), "{r}: {msg:?}");
        }
    }
}

// ---- who can read it, and who is told ----------------------------------------------------------------------------

#[test]
fn init_and_setup_ask_about_the_remote_and_say_it() {
    for command in ["init", "setup"] {
        for (answer, visibility) in [("PUBLIC", "public"), ("PRIVATE", "private"), ("fail", "unknown")] {
            let w = bare_world(answer);
            let r = w.run(&w.env.root, &[command, "app", "--create-remote", "remote.git"]);
            assert_eq!((r.code, &r.v["ok"]), (0, &json!(true)), "{command} {:#}", r.v);
            assert_eq!(w.asked(), [QUESTION], "{command} {answer}");
            let p = &r.v["publication"];
            assert_eq!((&p["visibility"], &p["repository"]), (&json!(visibility), &json!("fixture/remote")), "{p:#}");
            let private = visibility == "private";
            assert_eq!(p["journal"]["push"], if private { "all" } else { "metadata" });
            assert_eq!(
                (&p["journal"]["source"], &p["journal"]["generated_setting"]),
                (&json!("default"), &json!(false))
            );
            assert_eq!(p["records"], if private { "full" } else { "anonymous" });
            let config = std::fs::read_to_string(w.app.join(".spruce/config.toml")).unwrap();
            assert!(!config.lines().any(|l| l.starts_with("push")), "the new template chooses nothing: {config}");

            // the same for a person, in one line
            let mut c = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.app, &[command]);
            let out = c.output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            let lines: Vec<&str> = text.lines().filter(|l| l.contains("origin is ")).collect();
            assert_eq!(lines.len(), usize::from(!private), "{text}");
            if let Some(l) = lines.first() {
                assert!(l.contains(visibility) && l.contains("github.com/fixture/remote"), "{l}");
                assert!(l.contains("metadata") && l.contains("anonymous"), "{l}");
            }
        }
    }
}

#[test]
fn what_is_not_known_to_be_private_gets_metadata() {
    // (what gh does, how long the command may take)
    for (answer, says) in [
        ("fail", "could not say"),
        ("malformed", "not understood"),
        ("nothing", "not understood"),
        ("odd", "not understood"),
        ("INTERNAL", "enterprise"),
        ("other", "another repository"),
        ("hang", "did not answer"),
    ] {
        let w = world("PRIVATE");
        w.ok(&w.app, &["start", "--name", "t1", "T1"]);
        assert_eq!(kinds(&w.service(&w.remote)), BTreeSet::from(["refs/spruce/branches!".to_string()]));
        w.say("remote", answer);
        w.record(&w.app, "s1", "PROMPT-CANARY");
        w.asked();
        let start = std::time::Instant::now();
        let r = w.ok(&w.app, &["push"]);
        assert!(start.elapsed().as_secs() < 30, "{answer}: gh is not waited for: {:?}", start.elapsed());
        assert_eq!(w.asked(), [QUESTION], "{answer}");
        let p = &r.v["publication"];
        assert_eq!((&p["visibility"], &p["journal"]["push"]), (&json!("unknown"), &json!("metadata")), "{p:#}");
        assert!(p["reason"].as_str().unwrap().contains(says), "{answer}: {p:#}");
        let notices = r.notices();
        assert_eq!(notices.len(), 1, "{:?}", r.said);
        assert!(notices[0].contains("unknown") && notices[0].contains("journals: metadata"), "{notices:?}");
        assert_eq!(r.v["journal"]["mode"], "metadata", "{:#}", r.v);
        assert!(w.under(&w.remote, "refs/spruce/journal").is_empty());
        assert_eq!(w.under(&w.remote, "refs/spruce/journal-meta").len(), 1);
        assert!(!w.raw(&w.remote).contains("PROMPT-CANARY"), "{answer}");
    }
}

/// A folder with what git needs, and no `gh`.
fn path_without_gh(root: &Path) -> String {
    let dir = root.join("no-gh");
    std::fs::create_dir_all(&dir).unwrap();
    let path = std::env::var("PATH").unwrap();
    for tool in ["git", "git-receive-pack", "git-upload-pack", "sh", "kill", "ps"] {
        if let Some(found) = std::env::split_paths(&path).map(|d| d.join(tool)).find(|p| p.is_file()) {
            std::os::unix::fs::symlink(found, dir.join(tool)).unwrap();
        }
    }
    dir.to_str().unwrap().to_string()
}

#[test]
fn without_gh_and_on_other_hosts_nothing_is_known() {
    let w = world("PRIVATE");
    let path = path_without_gh(&w.env.root);
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    w.record(&w.app, "s1", "PROMPT-CANARY");
    w.asked();
    let r = w.run_with(&w.app, &[("PATH", &path)], &["push"]);
    assert_eq!((r.code, w.asked().len()), (0, 0), "{:#}", r.v);
    assert_eq!(r.v["publication"]["visibility"], "unknown");
    assert!(r.v["publication"]["reason"].as_str().unwrap().contains("not installed"), "{:#}", r.v["publication"]);
    assert_eq!(r.v["journal"]["mode"], "metadata");

    // a folder, or any other host: nobody is asked
    let w = bare_world("PRIVATE");
    w.env.plain_remotes();
    w.ok(&w.env.root, &["init", "app", "--create-remote", "remote.git"]);
    w.some_work(&w.app);
    let r = w.ok(&w.app, &["push"]);
    assert_eq!(w.asked(), Vec::<String>::new());
    let r = if r.v["publication"].is_null() { w.ok(&w.app, &["desc", "more"]) } else { r };
    let p = &r.v["publication"];
    assert_eq!((&p["visibility"], &p["repository"]), (&json!("unknown"), &Value::Null), "{:#}", r.v);
    assert_eq!(r.notices().len(), 1, "{:?}", r.said);
    assert_eq!(kinds(&w.service(&w.remote)), COPIES.map(String::from).into());
    w.assert_no_canary(&w.remote);
}

#[test]
fn every_publication_asks_again() {
    let w = world("PRIVATE");
    w.some_work(&w.app);
    assert_eq!(kinds(&w.service(&w.remote)), FULL.map(String::from).into(), "a private one gets it all");
    let raw = w.raw(&w.remote);
    assert!(CANARIES[..2].iter().all(|c| raw.contains(c)) && raw.contains("TALK-CANARY"));
    let full = w.service(&w.remote);

    // made public: what is there stays, nothing full is added, by any way of publishing
    w.say("remote", "PUBLIC");
    let after = |w: &World| {
        let now = w.service(&w.remote);
        assert!(full.iter().all(|(r, c)| now.get(r) == Some(c)), "no full record or journal moved: {now:#?}");
        let new: BTreeMap<String, String> = now.into_iter().filter(|(r, _)| !full.contains_key(r)).collect();
        assert!(kinds(&new).iter().all(|k| !k.ends_with('!')), "{new:#?}");
        new
    };
    w.asked();
    w.record(&w.app, "NAME-CANARY-s", "SECOND-CANARY");
    let r = w.ok(&w.app, &["push"]);
    assert_eq!((w.asked(), r.notices().len()), (vec![QUESTION.to_string()], 1), "{:?}", r.said);
    assert!(r.notices()[0].contains("origin is public (github.com/fixture/remote)"), "{:?}", r.said);
    after(&w);
    w.ok(&w.app, &["desc", "SECOND-CANARY"]);
    w.ok(&w.app, &["mark", "pause", "NAME-CANARY-mark", "--reason", "SECOND-CANARY"]);
    let new = after(&w);
    assert_eq!(kinds(&new), COPIES.map(String::from).into());
    assert!(!w.raw(&w.remote).contains("SECOND-CANARY"));
    // each copy has only itself behind it
    let code: BTreeSet<String> = full.values().cloned().collect();
    for (r, c) in new.iter().filter(|(r, _)| !r.starts_with("refs/marks/")) {
        let all = w.git(&w.remote, &["rev-list", c]);
        assert!(!all.lines().any(|c| code.contains(c)), "{r}");
    }
    // here all of it is as it was written
    let v = w.ok(&w.app, &["journal", "--session", "NAME-CANARY-s"]).v;
    assert_eq!(v["events"].as_array().unwrap().iter().filter(|e| e["type"] == "prompt").count(), 2, "{v:#}");
    assert!(v.to_string().contains("SECOND-CANARY") && v.to_string().contains("PROMPT-CANARY"));

    // private again: it gets the full ones again, the copies go
    w.say("remote", "PRIVATE");
    w.record(&w.app, "NAME-CANARY-s", "third");
    let r = w.ok(&w.app, &["push"]);
    assert_eq!((r.v["journal"]["mode"].as_str(), r.notices().len()), (Some("all"), 0), "{:#}", r.v);
    assert!(w.raw(&w.remote).contains("SECOND-CANARY"));
}

#[test]
fn a_repository_kept_open_asks_for_each_publication() {
    let w = world("PRIVATE");
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    let r = w.open(&w.app);
    let step = |text: &str| Step {
        session: "s1".into(),
        kind: "prompt".into(),
        summary: text.into(),
        data: json!({ "output": text }),
        ..Step::default()
    };
    r.journal_record(step("first")).unwrap();
    w.asked();
    assert_eq!(r.journal_push()["mode"], "all");
    assert_eq!(w.asked(), [QUESTION]);
    assert!(r.take_publication_notices().is_empty());

    w.say("remote", "PUBLIC");
    r.journal_record(step("SECOND-CANARY")).unwrap();
    let v = r.journal_push();
    assert_eq!((&v["mode"], &v["pushed"]), (&json!("metadata"), &json!(true)), "{v:#}");
    assert_eq!(w.asked(), [QUESTION], "one question for one publication");
    assert_eq!(r.take_publication_notices().len(), 1);
    assert_eq!(r.last_publication().unwrap()["visibility"], "public");

    // a landing's calls, as a merge train makes them
    std::fs::write(w.app.join("f.txt"), "f\n").unwrap();
    work::commit(&r, vec![], false, false).unwrap();
    work::push(&r, false).unwrap();
    r.branch_ready("t1", None, Some("SECOND-CANARY".into())).unwrap();
    assert_eq!(r.branch("t1").unwrap().description.trim(), "SECOND-CANARY");
    assert!(!w.raw(&w.remote).contains("SECOND-CANARY"));
}

#[test]
fn the_push_url_is_the_destination() {
    let w = world("PRIVATE");
    let second = w.env.root.join("second.git");
    w.git(&w.env.root, &["clone", "-q", "--bare", "remote.git", "second.git"]);
    w.say("second", "PUBLIC");
    let ask = |w: &World| {
        w.asked();
        w.record(&w.app, "s1", "PROMPT-CANARY");
        w.ok(&w.app, &["push"]).v["publication"].clone()
    };
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    // fetched from a private one, sent to a public one
    w.git(&w.app, &["remote", "set-url", "--push", "origin", "git@github.com:fixture/second.git"]);
    let p = ask(&w);
    assert_eq!((&p["repository"], &p["visibility"]), (&json!("fixture/second"), &json!("public")), "{p:#}");
    assert_eq!(w.asked(), [QUESTION.replace("/remote", "/second")]);
    assert_eq!(p["push_urls"], json!(["git@github.com:fixture/second.git"]));
    assert!(w.under(&second, "refs/spruce/journal").is_empty());
    assert_eq!(w.under(&second, "refs/spruce/journal-meta").len(), 1);
    assert!(w.under(&w.remote, "refs/spruce/journal").is_empty(), "nothing went to the other one");

    // the other way round, in other ways to write the same address
    w.say("second", "PRIVATE");
    w.say("remote", "PUBLIC");
    let p = ask(&w);
    assert_eq!((&p["repository"], &p["visibility"]), (&json!("fixture/second"), &json!("private")), "{p:#}");
    assert!(w.raw(&second).contains("PROMPT-CANARY"));

    // a push goes to all of its URLs: the most public one counts
    w.git(&w.app, &["remote", "set-url", "--add", "--push", "origin", "git@github.com:fixture/remote.git"]);
    let p = ask(&w);
    assert_eq!((&p["repository"], &p["visibility"]), (&json!("fixture/remote"), &json!("public")), "{p:#}");
    assert_eq!(w.asked().len(), 2);
    assert!(!w.raw(&w.remote).contains("PROMPT-CANARY"));

    // credentials in the address are not shown (nobody listens there)
    w.git(&w.app, &["config", "--unset-all", "remote.origin.pushurl"]);
    w.git(&w.app, &["remote", "set-url", "--push", "origin", "https://me:hunter2hunter2@127.0.0.1:1/x.git"]);
    let r = w.run_with(&w.app, &[PATIENT], &["doctor"]);
    let p = &r.v["publications"];
    assert_eq!(p["destination"]["push_urls"], json!(["https://127.0.0.1:1/x.git"]), "{p:#}");
    assert_eq!((&p["servers"][0]["state"], &p["servers"][0]["error"]), (&json!("unreachable"), &json!("offline")));
    assert!(!format!("{} {:?}", r.v, r.said).contains("hunter2hunter2"), "{:#}", r.v);
}

// ---- the policy --------------------------------------------------------------------------------------------------

/// The `.spruce/config.toml` that `spruce init` wrote up to 0.9.2 (what matters of it).
fn old_template() -> String {
    format!(
        "{OLD_HEAD}\n\nmain = \"remote\"\n\n[journal]\nenabled = true\nmode = \"normal\"\n{OLD_LINE}\nfetch = \"all\"\n"
    )
}

#[test]
fn the_first_that_chooses_decides() {
    let w = world("PUBLIC");
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    let project = w.app.join(".spruce/config.toml");
    let new = std::fs::read_to_string(&project).unwrap();
    let at = |push: &str| format!("[journal]\npush = \"{push}\"\n");
    // (project config, personal config, options) -> (policy where it is public, where it is private, who chose)
    let by_default = ("metadata", "all", "default");
    type Case = (String, String, Option<JournalPush>, (&'static str, &'static str, &'static str));
    let cases: Vec<Case> = vec![
        (new.clone(), String::new(), None, by_default),
        (old_template(), String::new(), None, by_default),
        // the comment is gone, or the head is: still what init wrote
        (old_template().replace(OLD_LINE, "push = \"all\""), String::new(), None, by_default),
        (old_template().replace(OLD_HEAD, "# our own"), String::new(), None, by_default),
        // someone's own choices; the line of the new template, put in force, is one
        (new.replace("# push = \"all\"", "push = \"all\""), String::new(), None, ("all", "all", "project")),
        (at("all"), String::new(), None, ("all", "all", "project")),
        (at("metadata"), String::new(), None, ("metadata", "metadata", "project")),
        (old_template().replace(OLD_LINE, "push = \"none\""), String::new(), None, ("none", "none", "project")),
        (old_template(), at("all"), None, ("all", "all", "personal")),
        (at("all"), at("none"), None, ("none", "none", "personal")),
        (at("none"), at("metadata"), None, ("metadata", "metadata", "personal")),
        (at("none"), at("none"), Some(JournalPush::All), ("all", "all", "options")),
        (at("all"), at("all"), Some(JournalPush::Metadata), ("metadata", "metadata", "options")),
        (old_template(), String::new(), Some(JournalPush::None), ("none", "none", "options")),
    ];
    for (i, (config, personal, options, (public, private, source))) in cases.iter().enumerate() {
        std::fs::write(&project, config).unwrap();
        w.personal(&w.app, personal);
        let before = std::fs::read(w.app.join(".git/spruce/config.toml")).unwrap();
        for (answer, push) in [("PUBLIC", public), ("PRIVATE", private)] {
            w.say("remote", answer);
            let r = w.open_with(&w.app, *options, "T", "t@example.com");
            let p = r.journal_policy();
            assert_eq!((p.push.as_str(), p.source), (*push, *source), "case {i} {answer}");
            let old = config.lines().any(|l| l.starts_with("push = \"all\""));
            assert_eq!(p.template, old && *source == "default", "case {i}");
            // and that is what goes
            let session = format!("s{i}-{answer}");
            let step = Step { session, kind: "prompt".into(), summary: "PROMPT".into(), ..Step::default() };
            r.journal_record(step).unwrap();
            let v = r.journal_push();
            assert_eq!((v["mode"].as_str(), &v["pushed"]), (Some(*push), &json!(*push != "none")), "case {i}: {v:#}");
            let full =
                w.under(&w.remote, "refs/spruce/journal").contains(&format!("refs/spruce/journal/s{i}-{answer}"));
            assert_eq!(full, *push == "all", "case {i} {answer}");
        }
        assert_eq!(&std::fs::read_to_string(&project).unwrap(), config, "case {i}: no file is rewritten");
        assert_eq!(std::fs::read(w.app.join(".git/spruce/config.toml")).unwrap(), before);
    }
    // a program that takes the library's defaults sends none, as ever
    let git_env = w.env.git_env();
    let r = Repo::open(&w.app, Options { git_env, ..Options::default() }).unwrap();
    assert_eq!((r.journal_policy().push.as_str(), r.journal_policy().source), ("none", "options"));
}

#[test]
fn an_old_template_is_explained_and_left_alone() {
    let w = world("PUBLIC");
    let project = w.app.join(".spruce/config.toml");
    std::fs::write(&project, old_template()).unwrap();
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    w.record(&w.app, "s1", "PROMPT-CANARY");
    let r = w.ok(&w.app, &["push"]);
    assert_eq!((&r.v["journal"]["mode"], r.notices().len()), (&json!("metadata"), 1), "{:?}", r.said);
    let n = r.notices()[0];
    assert!(n.contains("push = \"all\" under [journal] in .git/spruce/config.toml"), "how to choose it: {n}");
    assert_eq!(r.v["publication"]["journal"]["generated_setting"], true);
    let r = w.ok(&w.app, &["setup"]);
    assert_eq!(r.v["publication"]["journal"]["generated_setting"], true, "{:#}", r.v);
    assert_eq!(std::fs::read_to_string(&project).unwrap(), old_template());
    // what it says works
    w.personal(&w.app, "[journal]\npush = \"all\"");
    let r = w.ok(&w.app, &["push"]);
    assert_eq!(r.v["journal"]["mode"], "all", "{:#}", r.v);
    assert_eq!(w.under(&w.remote, "refs/spruce/journal"), ["refs/spruce/journal/s1"]);
    assert!(r.notices()[0].contains("journals: all (set in the personal config)"), "{:?}", r.said);
}

/// The config of a project is on its `main`: a directory set up for it goes by that one from the first answer on.
#[test]
fn setup_of_an_existing_repository_goes_by_the_config_on_its_main() {
    let w = world("PUBLIC");
    let project = w.app.join(".spruce/config.toml");
    let journal = |push, source, old| json!({ "push": push, "source": source, "generated_setting": old });
    let (all, none) = (journal("all", "project", false), journal("none", "project", false));
    // the config on main -> what is said of journals and records, a part of the line, whether a plain fetch brings journals
    let cases = [
        (
            "[journal]\npush = \"all\"\n".to_string(),
            all,
            "anonymous",
            "journals: all (set in the project config)",
            true,
        ),
        ("[journal]\npush = \"none\"\n".into(), none, "anonymous", "journals: none (set in the project config)", true),
        (
            "[journal]\nmode = \"local\"\n".into(),
            journal("all", "default", false),
            "anonymous",
            "no journals go there",
            false,
        ),
        (
            "records = \"local\"\n".into(),
            journal("metadata", "default", false),
            "local",
            "journals, tasks and marks stay in this clone",
            false,
        ),
        (
            old_template(),
            journal("metadata", "default", true),
            "anonymous",
            "push = \"all\" under [journal] in .git/spruce/config.toml",
            true,
        ),
    ];
    let url = w.remote.to_str().unwrap();
    for (i, (config, journal, records, says, fetched)) in cases.iter().enumerate() {
        std::fs::write(&project, config).unwrap();
        w.git(&w.app, &["add", ".spruce/config.toml"]);
        w.git(&w.app, &["commit", "-q", "-m", "Config"]);
        w.git(&w.app, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        for command in ["init", "setup"] {
            // a directory that is not there yet, and a repository without commits
            let name = format!("{command}-{i}");
            if command == "setup" {
                w.git(&w.env.root, &["init", "-q", "-b", "main", &name]);
            }
            w.asked();
            let r = w.ok(&w.env.root, &[command, &name, "--remote", url]);
            let case = format!("{command} {config}: {:#}", r.v);
            assert_eq!(w.asked(), [QUESTION], "{case}");
            let dir = w.env.root.join(&name);
            assert_eq!(&std::fs::read_to_string(dir.join(".spruce/config.toml")).unwrap(), config, "{case}");
            let p = &r.v["publication"];
            assert_eq!((&p["visibility"], &p["journal"]), (&json!("public"), journal), "{case}");
            assert_eq!(p["records"], *records, "{case}");
            assert!(p["notice"].as_str().unwrap().contains(says), "{case}");
            let fetch = w.git(&dir, &["config", "--get-all", "remote.origin.fetch"]);
            assert_eq!(fetch.contains("refs/spruce/journal"), *fetched, "{case} {fetch}");

            // set up again, now with the config in the tree: the same answer, and one line for a person
            let again = w.ok(&dir, &[command]);
            assert_eq!(&again.v["publication"], p, "{case}");
            let text = format!("{name}-text");
            let out = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.env.root, &[command, &text, "--remote", url]).output();
            let out = String::from_utf8(out.unwrap().stdout).unwrap();
            let lines: Vec<&str> = out.lines().filter(|l| l.contains("origin is ")).collect();
            assert!(lines.len() == 1 && lines[0].contains(says), "{case} {out}");
        }
    }
}

/// The address pushes go to is asked about also when the project came from another one.
#[test]
fn setup_of_an_existing_repository_asks_about_its_push_url() {
    let w = world("PRIVATE");
    w.say("other", "PUBLIC");
    let dir = w.env.root.join("mine");
    w.git(&w.env.root, &["init", "-q", "-b", "main", "mine"]);
    w.git(&dir, &["remote", "add", "origin", w.remote.to_str().unwrap()]);
    w.git(&dir, &["config", "remote.origin.pushurl", "git@github.com:fixture/other"]);
    let r = w.ok(&dir, &["setup"]);
    assert_eq!(w.asked(), [QUESTION.replace("remote", "other")]);
    let p = &r.v["publication"];
    assert_eq!((&p["visibility"], &p["repository"]), (&json!("public"), &json!("fixture/other")), "{:#}", r.v);
    assert_eq!((&p["journal"]["push"], &p["records"]), (&json!("metadata"), &json!("anonymous")), "{:#}", r.v);
}

#[test]
fn storage_modes_keep_their_meaning() {
    let w = world("PUBLIC");
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    // beside the repository, sent nowhere
    w.personal(&w.app, "[journal]\nmode = \"local\"");
    w.record(&w.app, "s1", "PROMPT-CANARY");
    let r = w.ok(&w.app, &["push"]);
    assert_eq!((&r.v["journal"]["pushed"], &r.v["journal"]["mode"]), (&json!(false), &json!("all")), "{:#}", r.v);
    // to a repository of its own, which the person chose for this: all of it, and nothing of it to the project's
    w.git(&w.env.root, &["init", "-q", "--bare", "journals.git"]);
    let to = w.env.root.join("journals.git");
    w.personal(&w.app, &format!("[journal]\nmode = \"remote\"\nremote = \"{}\"", to.display()));
    w.record(&w.app, "s2", "PROMPT-CANARY");
    let r = w.ok(&w.app, &["push"]);
    assert_eq!((&r.v["journal"]["pushed"], &r.v["journal"]["mode"]), (&json!(true), &json!("all")), "{:#}", r.v);
    assert_eq!(w.under(&to, "refs/spruce"), ["refs/spruce/journal/s2"]);
    assert!(w.raw(&to).contains("PROMPT-CANARY"));
    assert!(w.service(&w.remote).keys().all(|r| !r.contains("journal")));
    // (tasks go to the project all the same, as copies)
    assert_eq!(kinds(&w.service(&w.remote)), BTreeSet::from(["refs/spruce/branches".to_string()]));
}

// ---- every way to publish ----------------------------------------------------------------------------------------

#[test]
fn one_push_the_fallback_and_later_tries_send_copies() {
    let w = world("PUBLIC");
    w.ok(&w.app, &["start", "--name", "t1", "TALK-CANARY"]);
    w.record(&w.app, "s1", "PROMPT-CANARY");
    std::fs::write(w.app.join("a.txt"), "a\n").unwrap();
    // the code, its record and the journal in one push, one question
    w.asked();
    let r = w.ok(&w.app, &["commit", "--push"]);
    assert_eq!((w.asked().len(), r.notices().len()), (1, 1), "{:?}", r.said);
    assert_eq!(kinds(&w.service(&w.remote)).len(), 2);
    let journals = || w.refs(&w.remote, &["refs/spruce/journal-meta"]);
    let first = journals();

    // the remote takes no journals: the code goes without them, then they are tried alone
    let update = w.remote.join("hooks/update");
    hook_script(&update, "case \"$1\" in refs/spruce/journal*) exit 1;; esac");
    w.record(&w.app, "s1", "PROMPT-CANARY two");
    std::fs::write(w.app.join("b.txt"), "b\n").unwrap();
    let r = w.ok(&w.app, &["commit", "--push"]);
    assert_eq!(w.git(&w.remote, &["rev-parse", "t1"]), w.git(&w.app, &["rev-parse", "t1"]), "{:#}", r.v);
    assert_eq!((journals(), w.asked().len()), (first.clone(), 1), "all of that is one publication");
    std::fs::remove_file(&update).unwrap();
    w.ok(&w.app, &["push"]);
    assert_ne!(journals(), first);
    assert_eq!(journals().len(), 1);

    // nothing arrives: what waits while it is private goes as a copy once it is public
    w.say("remote", "PRIVATE");
    // (what it refuses leaves no objects either)
    let all = w.remote.join("hooks/pre-receive");
    hook_script(&all, "exit 1");
    let r = w.run(&w.app, &["mark", "create", "NAME-CANARY"]);
    assert_ne!(r.code, 0, "{:#}", r.v);
    w.run(&w.app, &["desc", "TALK-CANARY again"]);
    w.record(&w.app, "s2", "PROMPT-CANARY three");
    w.run(&w.app, &["push"]);
    std::fs::remove_file(&all).unwrap();
    w.say("remote", "PUBLIC");
    w.ok(&w.app, &["push"]);
    assert_eq!(journals().len(), 2);
    assert!(kinds(&w.service(&w.remote)).iter().all(|k| !k.ends_with('!')), "{:?}", w.service(&w.remote));
    w.assert_no_canary(&w.remote);
    assert_copies(&w, &w.remote);
}

#[test]
fn a_retry_after_a_race_is_the_same_publication() {
    let w = world("PUBLIC");
    w.ok(&w.app, &["start", "--name", "t1", "TALK-CANARY"]);
    std::fs::write(w.app.join("a.txt"), "a\n").unwrap();
    w.ok(&w.app, &["commit", "--push"]);
    let there = w.under(&w.remote, "refs/spruce/branches").remove(0);
    let mate = w.mate("mate");
    // while the call runs, right after its fetch, someone else moves the task's record on the remote
    let raced = w.app.join(".git/raced");
    let who = "GIT_AUTHOR_NAME=spruce GIT_AUTHOR_EMAIL=spruce@public GIT_COMMITTER_NAME=spruce \
               GIT_COMMITTER_EMAIL=spruce@public GIT_AUTHOR_DATE='1700000000 +0000' GIT_COMMITTER_DATE='1700000000 +0000'";
    let body = format!(
        "[ \"$1\" = committed ] || exit 0\n[ -e '{raced}' ] && exit 0\n: >'{raced}'\n\
         unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES\n\
         cd '{mate}' && git fetch -q origin '{there}' && \
         c=$({who} git commit-tree FETCH_HEAD^{{tree}} -p FETCH_HEAD -m update) && \
         git push -q origin \"$c:{there}\" >&2 && echo \"$c\" >'{raced}'",
        raced = raced.display(),
        mate = mate.display(),
    );
    hook_script(&w.app.join(".git/hooks/reference-transaction"), &body);
    let r = w.open(&w.app);
    w.asked();
    r.branch_ready("t1", None, Some("TALK-CANARY ready".into())).unwrap();
    std::fs::remove_file(w.app.join(".git/hooks/reference-transaction")).unwrap();
    let theirs = std::fs::read_to_string(&raced).unwrap().trim().to_string();
    assert!(is_oid(&theirs), "the race happened: {theirs:?}");
    let all = w.git(&w.remote, &["rev-list", &there]);
    assert!(all.lines().any(|c| c == theirs), "built on what the other one did");
    assert_eq!(w.asked(), [QUESTION], "the retry is part of the publication");
    let text = w.git(&w.remote, &["show", &format!("{there}:branch.toml")]);
    assert!(text.contains("ready_head"), "{text}");
    w.assert_no_canary(&w.remote);
}

#[test]
fn agent_hooks_send_copies_and_log_who_can_read_them() {
    let w = world("PUBLIC");
    let transcript = w.env.root.join("t.jsonl");
    std::fs::write(&transcript, "").unwrap();
    let hook = |extra: Value| {
        let mut v = json!({ "session_id": "NAME-CANARY-s", "cwd": w.app, "transcript_path": transcript });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        w.env.hook(&w.app, v);
    };
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    hook(json!({ "hook_event_name": "SessionStart", "source": "startup" }));
    hook(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "PROMPT-CANARY in /home/canary-user" }));
    std::fs::write(w.app.join("a.txt"), "a\n").unwrap();
    hook(json!({ "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": { "command": "FIELD-CANARY" },
                 "tool_response": { "stdout": "OUTPUT-CANARY" } }));
    hook(json!({ "hook_event_name": "Stop" }));
    hook(json!({ "hook_event_name": "SessionEnd", "reason": "exit" }));
    assert_eq!(
        kinds(&w.service(&w.remote)),
        ["refs/spruce/branches", "refs/spruce/journal-meta"].map(String::from).into()
    );
    w.assert_no_canary(&w.remote);
    let log = std::fs::read_to_string(w.app.join(".git/spruce/hook.log")).unwrap();
    assert!(log.contains("origin is public (github.com/fixture/remote)"), "{log}");
    let v = w.ok(&w.app, &["journal", "--session", "NAME-CANARY-s"]).v.to_string();
    assert!(v.contains("PROMPT-CANARY") && v.contains("FIELD-CANARY"), "here it is whole: {v}");
}

// ---- nothing of a person -----------------------------------------------------------------------------------------

/// A record with something of a person in every field that can have it.
fn full_record(m: &BranchMeta, main: &str, head: &str) -> BranchMeta {
    let f = |n: &str| format!("FIELD-CANARY-{n}");
    let pr = json!({ "host": "canary-host.example", "repo": f("repo"), "number": 7, "url": "https://canary-host.example/x",
                     "author": "ACCOUNT-CANARY", "head_repo": f("fork"), "remote": Value::Null, "head_branch": f("head") });
    BranchMeta {
        author: "ACCOUNT-CANARY".into(),
        status: Status::Open,
        created: "2026-03-04T05:06:07.123456+03:00".into(),
        head: head.into(),
        ready_head: Some(head.into()),
        closed_reason: Some(f("closed")),
        merged_by: Some(format!("ACCOUNT-CANARY <{MAIL}>")),
        external_id: Some(f("external")),
        parent: Some("NAME-CANARY-parent".into()),
        parent_head: Some(main.into()),
        structural: vec![f("structural")],
        split_from: Some("NAME-CANARY-split".into()),
        forked_from: Some(ForkedFrom { session: "NAME-CANARY-session".into(), step: 3 }),
        revisions: vec![
            Revision {
                n: 1,
                head: main.into(),
                base: main.into(),
                time: "2026-03-04T05:06:07Z".into(),
                desc: f("desc"),
            },
            Revision { n: 2, head: f("no-commit"), base: f("no-base"), time: f("no-time"), desc: String::new() },
        ],
        conflicts: vec![Conflict {
            path: "/home/canary-user/x".into(),
            base: main.into(),
            ours: f("ours"),
            theirs: f("theirs"),
            markers: true,
            with: "NAME-CANARY".into(),
        }],
        reverted: vec![Reverted { merged_as: main.into(), reverted_by: f("by") }],
        pr: Some(serde_json::from_value(pr).unwrap()),
        policy_override: Some(PolicyOverride { reason: f("override"), bypassed: vec![f("bypassed")] }),
        landed_review: Some(main.into()),
        description: "TALK-CANARY description".into(),
        ..m.clone()
    }
}

/// Everything there is to seed, by the account of a person, sent in every way there is.
fn seed(w: &World, r: &Repo) {
    let main = w.git(&w.app, &["rev-parse", "origin/main"]);
    branch::start(r, vec!["TALK-CANARY summary".into()], Some("NAME-CANARY-task".into()), false, None).unwrap();
    std::fs::write(w.app.join("a.txt"), "a\n").unwrap();
    let step = |kind: &str, n: usize| Step {
        session: format!("NAME-CANARY-{}", n % 2),
        kind: kind.into(),
        summary: "PROMPT-CANARY".into(),
        agent: Some("NAME-CANARY-agent".into()),
        data: json!({ "prompt": "PROMPT-CANARY", "output": "OUTPUT-CANARY", "nested": { "cwd": "/home/canary-user/x",
                      "list": ["canary-host.example", { "FIELD-CANARY-key": MAIL }] } }),
        worktree: Some(w.app.clone()),
        time: Some(format!("2026-03-04T05:06:{:02}.5+03:00", 10 + n)),
        keep: n == 1,
        ..Step::default()
    };
    // a kind nobody knows is a word of its writer too
    for (n, kind) in ["prompt", "tool", "message", "FIELD-CANARY-kind"].iter().enumerate() {
        r.journal_record(step(kind, n)).unwrap();
    }
    journal::record(r, "NAME-CANARY-1", "NAME-CANARY-agent", Rec::new("thinking", "PROMPT-CANARY", json!({}))).unwrap();
    let attach = vec![("transcript.jsonl.gz".to_string(), b"PROMPT-CANARY".to_vec())];
    let end = Rec { attach, ..Rec::new("session.end", "PROMPT-CANARY", json!({ "home": "/home/canary-user" })) };
    journal::record(r, "NAME-CANARY-1", "NAME-CANARY-agent", end).unwrap();
    work::commit(r, vec![], true, true).unwrap();
    // the whole of a record, by a direct push
    let (m, old) = meta::read(&r.git, "NAME-CANARY-task").unwrap().unwrap();
    let head = w.git(&w.app, &["rev-parse", "NAME-CANARY-task"]);
    let c = meta::write(
        &r.git,
        &full_record(&m, &main, &head),
        std::slice::from_ref(&old),
        "FIELD-CANARY event\n\nTALK-CANARY",
    )
    .unwrap();
    let up = RefUpdate { src: Some(c), dst: meta::meta_ref("NAME-CANARY-task"), expect: Some(old) };
    r.push(&[up]).unwrap();
    review::add(r, "NAME-CANARY-task", Verdict::Comment, "TALK-CANARY at /home/canary-user").unwrap();
    review::add(r, "NAME-CANARY-task", Verdict::Approve, "TALK-CANARY").unwrap();
    marks::create(r, "NAME-CANARY-mark", None, &["FIELD-CANARY/path".into()]).unwrap();
    marks::pause(r, "NAME-CANARY-mark", Some("TALK-CANARY paused")).unwrap();
    marks::log(r, "NAME-CANARY-mark", "TALK-CANARY deployed to canary-host.example").unwrap();
    r.journal_push();
}

#[test]
fn nothing_a_person_wrote_or_is_reaches_a_public_or_unknown_remote() {
    for answer in ["PUBLIC", "fail"] {
        let w = world(answer);
        let r = w.open(&w.app);
        seed(&w, &r);
        let refs = w.service(&w.remote);
        assert_eq!(kinds(&refs), COPIES.map(String::from).into(), "{refs:#?}");
        w.assert_no_canary(&w.remote);
        assert_copies(&w, &w.remote);

        // what others need is there
        let one = |prefix: &str, file: &str| {
            let r = w.under(&w.remote, prefix).remove(0);
            toml::from_str::<toml::Value>(&w.git(&w.remote, &["show", &format!("{r}:{file}")])).unwrap()
        };
        let task = one("refs/spruce/branches", "branch.toml");
        let head = w.git(&w.app, &["rev-parse", "NAME-CANARY-task"]);
        assert_eq!(task["ready_head"].as_str(), Some(head.as_str()));
        assert_eq!((task["status"].as_str(), task["created"].as_str()), (Some("open"), Some("2026-03-04T02:06:07Z")));
        assert_eq!(task["revisions"].as_array().unwrap().len(), 2);
        assert!(task["parent"].as_str().unwrap().starts_with("task-"));
        assert_eq!(task["forked_from"]["step"].as_integer(), Some(3));
        let mark = one("refs/spruce/marks", "mark.toml");
        assert_eq!(mark["target"].as_str(), Some(w.git(&w.remote, &["rev-parse", "main"]).as_str()));
        assert_eq!(mark["paused"].as_bool(), Some(true));

        // the journals: which steps, when, by which session and agent, on which task
        let mut kinds = vec![];
        for j in w.under(&w.remote, "refs/spruce/journal-meta") {
            for c in w.git(&w.remote, &["rev-list", "--reverse", &j]).lines() {
                let e: Value = serde_json::from_str(&w.git(&w.remote, &["show", &format!("{c}:event.json")])).unwrap();
                assert!(j.ends_with(e["session"].as_str().unwrap()), "{e}");
                assert_eq!(e["branch"], task["name"].as_str().unwrap(), "linked with its task: {e}");
                assert!(e["time"].as_str().unwrap().starts_with("20"), "{e}");
                kinds.push(e["type"].as_str().unwrap().to_string());
            }
        }
        kinds.sort();
        assert_eq!(kinds, ["message", "other", "prompt", "session.end", "tool"], "no reasoning");

        // here everything is as it was, after a fetch too
        r.fetch().unwrap();
        assert_eq!(kinds_here(&w, &w.app), 1);
        let m = r.branch("NAME-CANARY-task").unwrap();
        assert_eq!(
            (m.external_id.as_deref(), m.description.trim()),
            (Some("FIELD-CANARY-external"), "TALK-CANARY description")
        );
        assert_eq!(review::read(&r.git, "NAME-CANARY-task").comments.len(), 2);
        assert_eq!(r.mark("NAME-CANARY-mark").unwrap().paused_reason.as_deref(), Some("TALK-CANARY paused"));
        assert!(r.journal("NAME-CANARY-1").unwrap().iter().any(|e| e.data.to_string().contains("OUTPUT-CANARY")));
        // a landing: ordinary commits are the project's, as they always were
        let on = w.git(&w.remote, &["log", "-1", "--format=%an <%ae>", "NAME-CANARY-task"]);
        assert_eq!(on, format!("ACCOUNT-CANARY <{MAIL}>"));
        assert_eq!(w.git(&w.remote, &["show", "NAME-CANARY-task:a.txt"]), "a");
    }
}

/// Journals of others in a clone of one person: there are none.
fn kinds_here(w: &World, dir: &Path) -> usize {
    let refs = w.refs(dir, &["refs/spruce/journal", "refs/spruce/journal-meta"]);
    assert!(refs.keys().all(|r| r.starts_with("refs/spruce/journal/NAME-CANARY-")), "{refs:?}");
    refs.len() / 2
}

#[test]
fn explicit_all_is_about_journals_only() {
    let w = world("PUBLIC");
    w.personal(&w.app, "[journal]\npush = \"all\"");
    w.some_work(&w.app);
    let refs = w.service(&w.remote);
    let want = ["refs/marks", "refs/spruce/branches", "refs/spruce/journal!", "refs/spruce/marks"];
    assert_eq!(kinds(&refs), want.map(String::from).into(), "{refs:#?}");
    let journal = &refs["refs/spruce/journal/NAME-CANARY-s"];
    assert!(w.git(&w.remote, &["show", &format!("{journal}:event.json")]).contains("PROMPT-CANARY"));
    // take the journal away: nothing else says anything
    w.git(&w.remote, &["update-ref", "-d", "refs/spruce/journal/NAME-CANARY-s"]);
    w.git(&w.remote, &["gc", "-q", "--prune=now"]);
    w.assert_no_canary(&w.remote);
    assert_copies(&w, &w.remote);
}

#[test]
fn records_published_on_request_are_copies_too() {
    let w = world("PUBLIC");
    w.personal(&w.app, "records = \"local\"");
    w.some_work(&w.app);
    assert!(w.service(&w.remote).is_empty(), "local means local: {:?}", w.service(&w.remote));
    let r = w.ok(&w.app, &["push"]);
    assert!(w.service(&w.remote).is_empty());
    assert!(r.notices().len() <= 1);

    w.personal(&w.app, "");
    w.asked();
    let r = w.ok(&w.app, &["records", "publish"]);
    assert_eq!(r.v["published"], false, "{:#}", r.v);
    assert!(w.service(&w.remote).is_empty(), "a look at what would go sends nothing");
    w.ok(&w.app, &["records", "publish", "--yes"]);
    w.ok(&w.app, &["push"]);
    assert!(
        kinds(&w.service(&w.remote))
            .is_superset(&["refs/marks", "refs/spruce/branches", "refs/spruce/marks"].map(String::from).into())
    );
    w.assert_no_canary(&w.remote);
    assert_copies(&w, &w.remote);
}

#[test]
fn copies_of_an_older_spruce_are_not_built_on() {
    let w = world("PUBLIC");
    w.ok(&w.app, &["start", "--name", "t1", "T1"]);
    w.record(&w.app, "s1", "PROMPT-CANARY");
    // what 0.9 made: the session's name, the text of its steps, by its writer; here and on the remote
    let event = json!({ "format": 1, "seq": 1, "time": "2026-01-01T00:00:00Z", "session": "s1", "agent": "claude",
                        "type": "prompt", "summary": "PROMPT-CANARY", "data": { "prompt": "PROMPT-CANARY" } });
    let old = commit_file(&w, &w.app, "event.json", &event.to_string(), None, "prompt\n\nSpruce-Journal-Source: x");
    w.git(&w.app, &["update-ref", "refs/spruce/journal-meta/s1", &old]);
    w.git(&w.app, &["push", "-q", "origin", "refs/spruce/journal-meta/s1"]);
    for text in ["one", "two"] {
        w.record(&w.app, "s1", text);
        w.ok(&w.app, &["push"]);
    }
    let refs = w.refs(&w.remote, &["refs/spruce/journal-meta"]);
    assert_eq!(refs.len(), 2, "{refs:?}");
    assert_eq!(refs["refs/spruce/journal-meta/s1"], old, "left as it was");
    let new = refs.iter().find(|(r, _)| !r.ends_with("/s1")).unwrap().1;
    let chain = w.git(&w.remote, &["rev-list", new]);
    assert_eq!(chain.lines().count(), 3);
    assert!(!chain.contains(&old));
    // without it, nothing says anything
    w.git(&w.remote, &["update-ref", "-d", "refs/spruce/journal-meta/s1"]);
    w.git(&w.remote, &["gc", "-q", "--prune=now"]);
    w.assert_no_canary(&w.remote);
    assert_copies(&w, &w.remote);
}

/// A commit with one file, by a person.
fn commit_file(w: &World, dir: &Path, file: &str, text: &str, parent: Option<&str>, msg: &str) -> String {
    let at = w.env.root.join("blob");
    std::fs::write(&at, text).unwrap();
    let blob = w.git(dir, &["hash-object", "-w", at.to_str().unwrap()]);
    let list = w.env.root.join("tree");
    std::fs::write(&list, format!("100644 blob {blob}\t{file}\n")).unwrap();
    let mut c = w.env.cmd("git", dir, &["mktree"]);
    let tree = c.stdin(std::fs::File::open(&list).unwrap()).output().unwrap();
    let tree = String::from_utf8(tree.stdout).unwrap().trim().to_string();
    let mut args = vec!["commit-tree", &tree, "-m", msg];
    args.extend(parent.iter().flat_map(|p| ["-p", p]));
    w.git(dir, &args)
}

// ---- others read it ----------------------------------------------------------------------------------------------

#[test]
fn another_clone_reads_statuses_marks_and_history() {
    let w = world("PUBLIC");
    w.some_work(&w.app);
    let mate = w.mate("mate");
    let main = w.git(&w.remote, &["rev-parse", "main"]);
    let list = w.ok(&mate, &["branch", "list", "--all"]).v;
    let b = &list["branches"].as_array().unwrap_or_else(|| panic!("{list:#}"))[0];
    assert!(b["name"].as_str().unwrap().starts_with("task-") && b["status"] == "open", "{list:#}");
    let marks = w.ok(&mate, &["mark", "list"]).v;
    let m = &marks["marks"][0];
    assert_eq!((m["target"].as_str(), m["paused"].as_bool()), (Some(main.as_str()), Some(false)), "{marks:#}");
    let sessions = w.ok(&mate, &["journal", "sessions"]).v;
    let id = sessions["sessions"][0]["session"].as_str().unwrap_or_else(|| panic!("{sessions:#}")).to_string();
    assert!(id.starts_with("session-"), "{id}");
    let events = w.ok(&mate, &["journal", "--session", &id]).v;
    assert_eq!(events["events"][0]["type"], "prompt", "{events:#}");

    // the task lands, the mark moves: the other clone sees it, and this one keeps its own words
    w.ok(&w.app, &["finish", "--desc", "TALK-CANARY done"]);
    w.ok(&w.app, &["merge", "NAME-CANARY-task"]);
    w.ok(&w.app, &["mark", "move", "NAME-CANARY-mark"]);
    w.ok(&mate, &["mark", "list"]);
    let landed = w.git(&w.remote, &["rev-parse", "main"]);
    let r = w.open(&mate);
    r.fetch().unwrap();
    let m = r.branch_list().unwrap().remove(0);
    assert_eq!((m.status, m.merged_as.as_deref()), (Status::Merged, Some(landed.as_str())));
    assert_eq!(r.marks().unwrap()[0].target, landed);

    // and what the other one does with the mark arrives here, under its name here
    let name = r.marks().unwrap()[0].name.clone();
    r.mark_pause(&name, Some("mate's reason")).unwrap();
    let here = w.open(&w.app);
    here.fetch().unwrap();
    let m = here.mark("NAME-CANARY-mark").unwrap();
    assert_eq!((m.paused, m.target.as_str(), m.author.as_str()), (true, landed.as_str(), "Tester <t@example.com>"));
    assert_eq!(here.marks().unwrap().len(), 1, "the copy is no second mark");
    assert_eq!(here.branch_list().unwrap().len(), 1, "nor a second task");
    assert_eq!(here.branch("NAME-CANARY-task").unwrap().description.trim(), "TALK-CANARY done");
    here.mark_resume("NAME-CANARY-mark").unwrap();
    r.fetch().unwrap();
    assert!(!r.mark(&name).unwrap().paused);
    let raw = w.raw(&w.remote);
    assert!(!raw.contains("mate's reason") && !raw.contains("TALK-CANARY"), "{raw}");
    assert_copies(&w, &w.remote);
}

#[test]
fn undone_closed_and_deleted_there_as_here() {
    let w = world("PUBLIC");
    w.some_work(&w.app);
    let copy = |prefix: &str, file: &str| {
        let r = w.under(&w.remote, prefix).remove(0);
        toml::from_str::<toml::Value>(&w.git(&w.remote, &["show", &format!("{r}:{file}")])).unwrap()
    };
    // a landing and a move of the mark, and the move taken back
    w.ok(&w.app, &["finish", "--desc", "TALK-CANARY done"]);
    w.ok(&w.app, &["merge", "NAME-CANARY-task"]);
    let (old, new) = (w.git(&w.remote, &["rev-parse", "main~1"]), w.git(&w.remote, &["rev-parse", "main"]));
    let target = || w.refs(&w.remote, &["refs/marks"]).into_values().next().unwrap();
    assert_eq!(target(), old);
    w.ok(&w.app, &["mark", "move", "NAME-CANARY-mark"]);
    assert_eq!(target(), new);
    w.ok(&w.app, &["op", "undo"]);
    assert_eq!(
        (target(), copy("refs/spruce/marks", "mark.toml")["target"].as_str()),
        (old.clone(), Some(old.as_str()))
    );
    let v = w.ok(&w.app, &["mark", "show", "NAME-CANARY-mark"]).v;
    assert_eq!(v["mark"]["target"], json!(old), "{v:#}");

    // the landing is checked as well in a clone that has only copies
    let mate = w.mate("mate");
    let landings = |dir: &Path| {
        let v = w.run(dir, &["verify"]).v;
        let all = v["landings"].as_array().unwrap_or_else(|| panic!("{v:#}")).clone();
        all.iter().map(|l| (l["commit"].clone(), l["violations"].clone())).collect::<Vec<_>>()
    };
    assert_eq!(landings(&mate), landings(&w.app));
    assert_eq!(landings(&mate).len(), 1);

    // closed with a reason, reopened by nobody; the mark deleted
    w.ok(&w.app, &["start", "--name", "NAME-CANARY-two", "TALK-CANARY"]);
    w.ok(&w.app, &["close", "NAME-CANARY-two", "--reason", "TALK-CANARY"]);
    let r = w.open(&mate);
    r.fetch().unwrap();
    let mut states: Vec<Status> = r.branch_list().unwrap().iter().map(|m| m.status).collect();
    states.sort_by_key(|s| s.as_str());
    assert_eq!(states, [Status::Closed, Status::Merged]);
    w.ok(&w.app, &["mark", "delete", "NAME-CANARY-mark"]);
    assert!(kinds(&w.service(&w.remote)).iter().all(|k| !k.contains("marks")), "{:?}", w.service(&w.remote));
    r.fetch().unwrap();
    assert!(r.marks().unwrap().is_empty());
    w.assert_no_canary(&w.remote);
    assert_copies(&w, &w.remote);
}

#[test]
fn reviews_of_path_owners_count_here_and_are_not_published() {
    let w = world("PUBLIC");
    let land = |name: &str, file: &str, text: &str| {
        w.ok(&w.app, &["start", "--name", name, "TALK-CANARY"]);
        add(&w.app.join(file), text);
        w.ok(&w.app, &["finish", "--desc", "TALK-CANARY"]);
        w.run(&w.app, &["merge", name])
    };
    assert_eq!(land("NAME-CANARY-rules", ".spruce/owners", "/pay/ Tester <t@example.com>\n").code, 0);
    let refused = land("NAME-CANARY-task", "pay/a.txt", "a\n");
    assert_eq!((refused.code, &refused.v["blockers"][0]["kind"]), (9, &json!("missing_owner_approvals")));
    w.ok(&w.app, &["review", "NAME-CANARY-task", "--approve", "--comment", "TALK-CANARY fine"]);
    w.ok(&w.app, &["merge", "NAME-CANARY-task"]);
    let landed = w.git(&w.remote, &["rev-parse", "main"]);

    // here the reviews are looked at again; who has only copies is told that there are none in them
    let v = w.ok(&w.app, &["verify"]).v;
    assert_eq!(v["violations"], 0, "{v:#}");
    let mate = w.run(&w.mate("mate"), &["verify"]);
    let bad: Vec<&Value> =
        mate.v["landings"].as_array().unwrap().iter().filter(|l| l["violations"] != json!([])).collect();
    assert!(mate.code == 1 && bad.len() == 1 && bad[0]["commit"] == landed.as_str(), "{:#}", mate.v);
    let found = &bad[0]["violations"][0];
    assert_eq!(
        (&found["kind"], &found["paths"]),
        (&json!("owner_evidence_missing"), &json!(["pay/a.txt"])),
        "{found:#}"
    );
    assert!(found["message"].as_str().unwrap().contains("a public copy, which has no reviews"), "{found:#}");
    w.assert_no_canary(&w.remote);
    assert_copies(&w, &w.remote);
}

#[test]
fn full_records_survive_a_fetch_from_a_server_that_only_has_copies() {
    let w = world("PRIVATE");
    w.some_work(&w.app);
    let full = w.refs(&w.app, &["refs/spruce/branches", "refs/spruce/marks", "refs/spruce/journal"]);
    // made public, and cleaned as doctor says
    w.say("remote", "PUBLIC");
    w.ok(&w.app, &["desc", "new words"]);
    let v = w.run_with(&w.app, &[PATIENT], &["doctor"]).v;
    let commands = v["publications"]["servers"][0]["cleanup"].as_array().unwrap().clone();
    assert_eq!(commands.len(), 1, "{v:#}");
    let args: Vec<&str> = commands[0].as_str().unwrap().split(' ').skip(1).collect();
    w.git(&w.app, &args);
    assert!(kinds(&w.service(&w.remote)).iter().all(|k| !k.ends_with('!')), "{:?}", w.service(&w.remote));
    for _ in 0..2 {
        w.ok(&w.app, &["pull"]);
        w.ok(&w.app, &["push"]);
    }
    let now = w.refs(&w.app, &["refs/spruce/branches", "refs/spruce/marks", "refs/spruce/journal"]);
    assert_eq!(now.keys().collect::<Vec<_>>(), full.keys().collect::<Vec<_>>());
    let r = w.open(&w.app);
    assert_eq!(r.branch("NAME-CANARY-task").unwrap().description.trim(), "new words");
    assert!(!r.local_records());
    assert!(w.git(&w.app, &["log", "--format=%B", "refs/spruce/branches/NAME-CANARY-task"]).contains("start"));
    assert!(kinds(&w.service(&w.remote)).iter().all(|k| !k.ends_with('!')), "{:?}", w.service(&w.remote));
}

#[test]
fn safe_mode_refuses_before_anything_is_published() {
    for answer in ["PUBLIC", "PRIVATE"] {
        let w = world(answer);
        w.some_work(&w.app);
        let (refs, raw) = (w.refs(&w.remote, &["refs"]), w.raw(&w.remote));
        w.record(&w.app, "NAME-CANARY-s", "more");
        // (put together here: this file passes a check itself)
        let secret = ["ghp", "_0123456789abcdefghijABCDEFGHIJ0123"].concat();
        std::fs::write(w.app.join("b.txt"), format!("{secret}\n")).unwrap();
        w.ok(&w.app, &["commit"]);
        let r = w.run(&w.app, &["--safe", "push"]);
        assert_ne!(r.code, 0, "{answer}: {:#}", r.v);
        assert_eq!(r.v["error"]["kind"], "safe_blocked", "{:#}", r.v);
        assert_eq!((w.refs(&w.remote, &["refs"]), w.raw(&w.remote)), (refs, raw), "{answer}: nothing arrived");
        assert!(!r.v.to_string().contains(&secret));
    }
    // clean, it goes as anything else
    let w = world("PUBLIC");
    w.env.ok(&w.app, &["start", "--name", "t1", "TALK-CANARY"]);
    w.record(&w.app, "s1", "PROMPT-CANARY");
    std::fs::write(w.app.join("a.txt"), "a\n").unwrap();
    // (a word it would refuse, written without it: it is in the record here, not in the copy that goes)
    let secret = ["ghp", "_0123456789abcdefghijABCDEFGHIJ0123"].concat();
    w.ok(&w.app, &["desc", &format!("TALK-CANARY {secret}")]);
    w.asked();
    w.ok(&w.app, &["--safe", "commit", "--push"]);
    assert_eq!(w.asked(), [QUESTION], "looking first is part of the publication");
    assert!(!w.raw(&w.remote).contains(&secret));
    assert_eq!(w.under(&w.remote, "refs/spruce/journal-meta").len(), 1);
    w.assert_no_canary(&w.remote);
    assert_copies(&w, &w.remote);
}

#[test]
fn ordinary_git_data_is_the_same_whoever_reads_it() {
    // the same work for a private and for a public remote: the branches are the same, commit by commit
    let run = |answer: &str| {
        let w = world(answer);
        let say = |args: &[&str]| {
            let dates = [("GIT_AUTHOR_DATE", "2026-03-04T05:06:07Z"), ("GIT_COMMITTER_DATE", "2026-03-04T05:06:07Z")];
            let r = w.run_with(&w.app, &dates, args);
            assert_eq!(r.code, 0, "{args:?} {:#}", r.v);
        };
        let first = w.git(&w.remote, &["rev-parse", "main"]);
        say(&["start", "--name", "fix/login", "Fix it"]);
        std::fs::write(w.app.join("a.txt"), "a\n").unwrap();
        say(&["commit"]);
        say(&["push"]);
        say(&["finish", "--desc", "Fixed"]);
        let heads = w.under(&w.remote, "refs/heads");
        say(&["merge", "fix/login"]);
        let log = w.git(&w.remote, &["log", "--format=%an <%ae>%n%cn <%ce>%n%B%T", "main"]);
        let oid = |t: &str| t.split(['\n', ' ']).filter(|w| !is_oid(w)).collect::<Vec<_>>().join(" ");
        (heads, oid(&log), w.git(&w.remote, &["ls-tree", "-r", "main"]), first.len())
    };
    let (public, private) = (run("PUBLIC"), run("PRIVATE"));
    assert_eq!(public, private);
    assert!(public.0.contains(&"refs/heads/fix/login".to_string()), "{public:?}");
    assert!(public.1.contains("Tester <t@example.com>") && public.1.contains("Fixed"), "{public:?}");
}

// ---- doctor ------------------------------------------------------------------------------------------------------

/// The limits doctor has are for a person who waits, not for a machine that runs all tests at once.
const PATIENT: (&str, &str) = ("SPRUCE_TEST_DOCTOR", "probe_ms=60000;round_ms=120000");

struct Told {
    /// `publications` of the JSON.
    v: Value,
    /// The check, as `severity/status/outcome`.
    check: String,
    /// Its lines in the text.
    text: String,
}

/// What `doctor` and `doctor --fix` say of what is published, both the same as JSON and as text. Nothing on the server or
/// in the refs here changes, and no command that deletes is among those doctor recommends.
fn doctor(w: &World) -> Told {
    let state = || {
        let there = w.remote.exists().then(|| w.refs(&w.remote, &["refs"]));
        (there, w.refs(&w.app, &["refs"]))
    };
    let tmp = w.env.root.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let envs = [PATIENT, ("TMPDIR", tmp.to_str().unwrap())];
    let before = state();
    let mut told = vec![];
    for args in [&["doctor"][..], &["doctor", "--fix"]] {
        let r = w.run_with(&w.app, &envs, args);
        let c = r.v["checks"].as_array().unwrap().iter().find(|c| c["id"] == "publications");
        let c = c.unwrap_or_else(|| panic!("{:#}", r.v));
        // (a server that is away is in the way of other things: 1)
        assert_eq!(r.code != 0, r.v["totals"]["blocker"] != 0, "{:#}", r.v);
        assert!(!r.v["recommended_next_commands"].to_string().contains("--delete"), "{:#}", r.v);
        let word = |k: &str| c[k].as_str().unwrap_or("-").to_string();
        let check = [word("severity"), word("status"), word("outcome")].join("/");

        let mut cmd = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.app, args);
        let out = cmd.envs(envs).output().unwrap();
        assert_eq!(out.status.code(), Some(r.code), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        let mut lines = text.lines().skip_while(|l| !l.contains(" publications [repository] "));
        let mut own = vec![lines.next().unwrap_or_else(|| panic!("{text}"))];
        own.extend(lines.take_while(|l| l.starts_with(' ')));
        assert!(own[0].starts_with(&word("severity")) && own[0].contains(&word("outcome")), "{own:#?}");
        for l in word("reason").lines() {
            assert!(own.iter().any(|o| o.contains(l)), "{l:?}: {own:#?}");
        }
        assert_eq!(state(), before, "{args:?} deletes nothing");
        told.push(Told { v: r.v["publications"].clone(), check, text: own.join("\n") });
    }
    let (first, fixed) = (told.remove(0), told.remove(0));
    assert_eq!((&first.v, &first.check, &first.text), (&fixed.v, &fixed.check, &fixed.text), "--fix is not about this");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "what it looked at is gone");
    first
}

#[test]
fn doctor_tells_apart_what_is_published() {
    let w = world("PRIVATE");
    w.some_work(&w.app);
    w.ok(&w.app, &["lock", "a.txt", "--reason", "TALK-CANARY"]);
    w.say("remote", "PUBLIC");
    w.record(&w.app, "NAME-CANARY-s", "PROMPT-CANARY two");
    w.ok(&w.app, &["desc", "TALK-CANARY"]);
    w.ok(&w.app, &["mark", "pause", "NAME-CANARY-mark"]);
    w.ok(&w.app, &["push"]);
    // copies of an older spruce: under the session's name, and one that only looks like a new one
    let event = |s: &str, text: &str| {
        json!({ "format": 1, "seq": 1, "time": "2026-01-01T00:00:00Z", "session": s, "agent": "claude",
                "type": "prompt", "summary": text, "data": null })
        .to_string()
    };
    let hidden = format!("session-{}", "0f".repeat(16));
    let old = commit_file(&w, &w.app, "event.json", &event("s0", "PROMPT-CANARY"), None, "prompt");
    let like = commit_file(&w, &w.app, "event.json", &event(&hidden, "OUTPUT-CANARY"), None, "prompt");
    // a real copy on an old one: its own content is clean, its history is not
    let good = w.under(&w.remote, "refs/spruce/journal-meta").remove(0);
    let tree = w.git(&w.remote, &["rev-parse", &format!("{good}^{{tree}}")]);
    let grafted = format!("session-{}", "1e".repeat(16));
    let on_old = w.git(&w.remote, &["commit-tree", &tree, "-m", "prompt"]);
    w.git(&w.remote, &["update-ref", &format!("refs/spruce/journal-meta/{grafted}"), &on_old]);
    for (c, name) in [(&old, "s0"), (&like, hidden.as_str())] {
        w.git(&w.app, &["push", "-q", "origin", &format!("{c}:refs/spruce/journal-meta/{name}")]);
    }
    // refs that only this clone still has say nothing of the server
    w.git(&w.app, &["update-ref", "refs/spruce/remotes/origin/journal/GHOST", &old]);
    w.git(&w.app, &["update-ref", "refs/spruce/remotes/origin/branches/GHOST", &old]);

    let Told { v, check, text } = doctor(&w);
    assert_eq!(check, "warning/checked/exposed", "{text}");
    let d = &v["destination"];
    assert_eq!((&d["visibility"], &d["repository"]), (&json!("public"), &json!("fixture/remote")), "{v:#}");
    assert_eq!((&d["journal"]["push"], &d["journal"]["source"]), (&json!("metadata"), &json!("default")));
    let s = &v["servers"][0];
    assert_eq!(s["state"], "published", "{v:#}");
    let want = json!({ "journals_full": 1, "journals_legacy_metadata": 3, "journals_metadata": 1, "tasks_full": 1,
                       "tasks_anonymous": 1, "marks_full": 2, "marks_anonymous": 2, "summaries_full": 0,
                       "summaries_anonymous": 0, "locks": 1, "other": 0 });
    assert_eq!(s["counts"], want, "{v:#}");
    let kind = |k: &str| -> BTreeSet<String> {
        let of = s["refs"].as_array().unwrap().iter().filter(|r| r["kind"] == k);
        of.map(|r| r["ref"].as_str().unwrap().to_string()).collect()
    };
    let legacy = ["s0", &hidden, &grafted].map(|n| format!("refs/spruce/journal-meta/{n}"));
    assert_eq!(kind("journals_legacy_metadata"), legacy.clone().into());
    assert_eq!(kind("journals_metadata"), [good.clone()].into());
    assert_eq!(
        kind("marks_full"),
        ["refs/marks/NAME-CANARY-mark", "refs/spruce/marks/NAME-CANARY-mark"].map(String::from).into()
    );
    // every ref of the server is in the list, and no other
    let all: BTreeSet<String> =
        s["refs"].as_array().unwrap().iter().map(|r| r["ref"].as_str().unwrap().into()).collect();
    assert_eq!(all, w.service(&w.remote).into_keys().collect());

    // what to do: a command that takes the unsafe ones away, and only these
    let cleanup: Vec<&str> = s["cleanup"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    let [command] = cleanup[..] else { panic!("{cleanup:?}") };
    let refs = command.strip_prefix("git push origin --delete ").unwrap_or_else(|| panic!("{command}"));
    let refs: BTreeSet<String> = refs.split(' ').map(String::from).collect();
    let gone = ["journals_full", "journals_legacy_metadata", "tasks_full", "marks_full"];
    assert_eq!(refs, gone.iter().flat_map(|k| kind(k)).collect());
    assert!(v["warning"].as_str().unwrap().contains("does not guarantee"), "{v:#}");
    // of these it may have the only copies; the full ones are here too, and further than there
    let only: BTreeSet<String> =
        s["only_there"].as_array().unwrap().iter().map(|r| r.as_str().unwrap().into()).collect();
    assert_eq!(only, legacy.clone().into(), "{s:#}");

    // the text says the same, and neither says what is in them
    for says in [
        "origin is public (github.com/fixture/remote)",
        "journals: metadata (by default)",
        "1 full journal(s)",
        "3 old metadata journal(s)",
        "1 metadata journal(s)",
        "1 anonymous task(s)",
        command,
        "does not guarantee",
        "clones",
    ] {
        assert!(text.contains(says), "{says}: {text}");
    }
    for c in ["PROMPT-CANARY", "OUTPUT-CANARY", "TALK-CANARY", "GHOST"] {
        assert!(!text.contains(c) && !v.to_string().contains(c), "{c}: {text}");
    }

    // done as it says, there is nothing left to do
    let args: Vec<&str> = command.split(' ').skip(1).collect();
    w.git(&w.app, &args);
    let Told { v, check, text } = doctor(&w);
    assert_eq!(check, "ok/checked/anonymous", "{text}");
    let s = &v["servers"][0];
    assert_eq!((&s["cleanup"], &v["warning"], &s["state"]), (&json!([]), &Value::Null, &json!("published")), "{v:#}");
    assert_eq!(s["counts"]["journals_metadata"], 1);
}

#[test]
fn doctor_tells_an_empty_server_from_one_that_is_away() {
    let w = world("PUBLIC");
    w.some_work(&w.app);
    // refs that say what the server had once
    assert!(!w.refs(&w.app, &["refs/spruce/remotes/origin"]).is_empty());
    let kept = w.env.root.join("kept");
    std::fs::rename(&w.remote, &kept).unwrap();
    let Told { v, check, text } = doctor(&w);
    assert_eq!(check, "warning/incomplete/unreachable", "{text}");
    let s = &v["servers"][0];
    assert_eq!((&s["state"], &s["counts"], &s["refs"]), (&json!("unreachable"), &Value::Null, &json!([])), "{v:#}");
    assert_eq!(s["error"], "missing", "{v:#}");
    assert!(text.contains("cannot be reached") && !text.contains("nothing is published"), "{text}");

    w.git(&w.env.root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let Told { v, check, text } = doctor(&w);
    assert_eq!(check, "ok/checked/none", "{text}");
    let s = &v["servers"][0];
    assert_eq!((&s["state"], &s["error"]), (&json!("empty"), &Value::Null), "{v:#}");
    assert!(s["counts"].as_object().unwrap().values().all(|n| n == 0) && s["refs"] == json!([]));
    assert!(text.contains("empty, nothing is published") && !text.contains("cannot be reached"), "{text}");
    // code and nothing of spruce is a third thing
    w.git(&w.app, &["push", "-q", "origin", "refs/remotes/origin/main:refs/heads/main"]);
    let Told { v, check, text } = doctor(&w);
    assert_eq!(check, "ok/checked/none", "{text}");
    assert_eq!(v["servers"][0]["state"], "no_publications", "{v:#}");

    // a private one: said too, with what to do before that ends
    std::fs::remove_dir_all(&w.remote).unwrap();
    std::fs::rename(&kept, &w.remote).unwrap();
    w.say("remote", "PRIVATE");
    w.ok(&w.app, &["desc", "more"]);
    let Told { v, check, text } = doctor(&w);
    assert_eq!(check, "ok/checked/private", "{text}");
    assert_eq!((&v["destination"]["visibility"], &v["destination"]["records"]), (&json!("private"), &json!("full")));
    assert_eq!(v["servers"][0]["cleanup"].as_array().map(Vec::len), Some(1), "{v:#}");
    assert!(text.contains("origin is private") && text.contains("before this repository is made public"), "{text}");
}

// ---- the documents -----------------------------------------------------------------------------------------------

#[test]
fn the_documents_say_it() {
    let read = |f: &str| {
        let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(f)).unwrap();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let page = read("docs/privacy.md");
    for says in [
        "## Public repositories",
        "`gh repo view`",
        "public or unknown",
        "`metadata`",
        "push = \"all\"",
        ".git/spruce/config.toml",
        "that `spruce init` wrote",
        "`push = \"all\"` never publishes full task or mark records",
        "`spruce doctor`",
        "never deletes",
        "git push origin --delete",
        "cannot guarantee",
        "Reviews are not in the copies.",
    ] {
        assert!(page.contains(says), "docs/privacy.md: {says}");
    }
    assert!(read("docs/commands.md").contains("`spruce setup`"));
    let spec = read("SPEC.md");
    for says in [
        "`spruce setup`",
        "`gh repo view github.com/<владелец>/<имя> --json nameWithOwner,visibility`",
        "публичный или неизвестный",
        "refs/spruce/journal-meta/session-<id>",
        "refs/spruce/branches/task-<id>",
        "refs/spruce/marks/mark-<id>",
        "`spruce doctor`",
        "не гарантирует",
        "`records = \"local\"`",
    ] {
        assert!(spec.contains(says), "SPEC.md: {says}");
    }
    // what the examples say is what the program knows
    let changes = read("CHANGELOG.md");
    assert!(changes.contains("publicjournal") || changes.contains("public or unknown"), "CHANGELOG.md");
}

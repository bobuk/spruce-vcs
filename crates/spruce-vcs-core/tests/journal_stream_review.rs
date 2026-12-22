//! What a review of `journal_stream` found: attachments named like files of the import, a fetch for each object in a
//! partial clone, one unreadable thing that ended the whole export, and an old list that ended the import.

use serde_json::{Value, json};
use spruce_vcs_core::journal::{self, Rec};
use spruce_vcs_core::journal_stream::{Have, ImportOpts, Imported, Select};
use spruce_vcs_core::{Error, Identity, Main, Options, Repo, Step};
use std::path::{Path, PathBuf};
use std::process::Command;

// no fsmonitor daemon for test repositories
const ENV: [(&str, &str); 9] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
    ("GIT_AUTHOR_NAME", "T"),
    ("GIT_COMMITTER_NAME", "T"),
    ("GIT_AUTHOR_EMAIL", "t@example.com"),
    ("GIT_COMMITTER_EMAIL", "t@example.com"),
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).envs(ENV).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const NORMAL: &str = "";
const LOCAL: &str = "[journal]\nmode = \"local\"\n";

fn config(dir: &Path, text: &str) {
    std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
    std::fs::write(dir.join(".git/spruce/config.toml"), text).unwrap();
}

/// Two clones of a project, `run` that records and `home` that receives.
struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    run: PathBuf,
    home: PathBuf,
}

impl World {
    /// `clone`: more arguments for the clone `home`.
    fn new(journal: &str, clone: &[&str]) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (run, home) = (root.join("run"), root.join("home"));
        git(&root, &["init", "-q", "-b", "main", "run"]);
        git(&root, &["init", "-q", "-b", "main", "--bare", "origin.git"]);
        for key in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
            git(&root.join("origin.git"), &["config", key, "true"]);
        }
        std::fs::create_dir_all(run.join("src")).unwrap();
        for n in 0..5 {
            std::fs::write(run.join(format!("src/{n}.txt")), format!("file {n}\n")).unwrap();
        }
        git(&run, &["add", "-A"]);
        git(&run, &["commit", "-q", "-m", "start"]);
        let url = format!("file://{}", root.join("origin.git").display());
        git(&run, &["remote", "add", "origin", &url]);
        git(&run, &["push", "-q", "origin", "main"]);
        git(&root, &[&["clone", "-q"], clone, &[url.as_str(), "home"]].concat());
        config(&run, journal);
        config(&home, journal);
        World { _tmp: tmp, root, run, home }
    }

    fn open(&self, dir: &Path) -> Repo {
        self.open_with(dir, &[])
    }

    fn open_with(&self, dir: &Path, env: &[(&str, &str)]) -> Repo {
        let opts = Options {
            identity: Some(Identity { name: "R".into(), email: "r@example.com".into(), signing_key: None }),
            git_env: ENV.iter().chain(env).map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            main: Some(Main::Local("main".into())),
            ..Options::default()
        };
        Repo::open(dir, opts).unwrap()
    }

    /// The next step of `session` in `run`, with a snapshot in which `src/0.txt` says `text`.
    fn step(&self, session: &str, text: &str) {
        std::fs::create_dir_all(self.run.join("src")).unwrap();
        std::fs::write(self.run.join("src/0.txt"), format!("{text}\n")).unwrap();
        let rec = Rec::new("message", text, json!({ "text": text })).snap();
        journal::record(&self.open(&self.run), session, "claude", rec).unwrap();
    }

    fn attached(&self, session: &str, names: &[&str]) {
        let mut rec = Rec::new("message", "files", json!({}));
        rec.attach = names.iter().map(|n| (n.to_string(), format!("this is {n}\n").into_bytes())).collect();
        journal::record(&self.open(&self.run), session, "claude", rec).unwrap();
    }

    /// The stream, and what is said of each session.
    fn export(&self, from: &Path, have: Option<&[u8]>) -> Result<(Vec<u8>, Vec<Value>), Error> {
        let have = have.map(|h| Have::read(&mut &h[..]).unwrap());
        let mut out = vec![];
        let sent = self.open(from).journal_export(&all(), have.as_ref(), &mut out)?;
        Ok((out, serde_json::to_value(&sent).unwrap()["sessions"].as_array().unwrap().clone()))
    }

    fn import(&self, stream: &[u8], source: Option<&str>, env: &[(&str, &str)]) -> Result<Imported, Error> {
        let mut opts = ImportOpts::default();
        opts.source = source.map(String::from);
        self.open_with(&self.home, env).journal_import(&mut &stream[..], &opts)
    }

    /// The file of `run`'s own store that is the content `text`.
    fn content(&self, text: &str) -> PathBuf {
        find(&self.run.join(".git/spruce/journal-local/files"), text.as_bytes()).expect("the content")
    }
}

fn all() -> Select {
    let mut what = Select::default();
    what.prefix = Some("run-".into());
    what
}

fn find(dir: &Path, data: &[u8]) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find_map(|p| if p.is_dir() { find(&p, data) } else { (std::fs::read(&p).ok()? == data).then_some(p) })
}

/// (session, state, added, step, steps without their snapshot)
fn rows(got: &Imported) -> Vec<(String, String, u64, u64, u64)> {
    let state = |s| serde_json::to_value(s).unwrap().as_str().unwrap().to_string();
    got.sessions.iter().map(|s| (s.session.clone(), state(s.state), s.added, s.step, s.without_snapshot)).collect()
}

fn row(session: &str, state: &str, added: u64, step: u64, without: u64) -> (String, String, u64, u64, u64) {
    (session.into(), state.into(), added, step, without)
}

fn local_step(dir: &Path, session: &str, n: u64) -> PathBuf {
    dir.join(format!(".git/spruce/journal-local/sessions/{session}/{n:08}"))
}

/// Git commands that are a fetch, in a trace of git (`GIT_TRACE2_EVENT`).
fn fetches(trace: &Path) -> usize {
    let text = std::fs::read_to_string(trace).unwrap();
    let starts: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    assert!(starts.iter().any(|v| v["event"] == "start"), "git was traced");
    let is = |v: &&Value| {
        v["event"] == "start"
            && v["argv"].as_array().is_some_and(|a| a.iter().any(|x| x == "fetch" || x == "fetch-pack"))
    };
    starts.iter().filter(is).count()
}

#[test]
fn attachments_may_have_any_name() {
    // (the import once kept them as `new-<N>` in the folder that becomes the step)
    let names = ["a.txt", "new-0", "new-3", "z.txt"];
    for (from, to) in [(LOCAL, "local"), (NORMAL, "local"), (LOCAL, "normal")] {
        let w = World::new(from, &[]);
        w.attached("run-1", &names);
        let (stream, _) = w.export(&w.run, None).unwrap();
        assert_eq!(rows(&w.import(&stream, Some(to), &[]).unwrap()), [row("run-1", "imported", 1, 1, 0)]);
        for n in names {
            let got = match to {
                "local" => std::fs::read_to_string(local_step(&w.home, "run-1", 1).join(n)).unwrap_or_default(),
                _ => git(&w.home, &["cat-file", "blob", &format!("refs/spruce/journal/run-1:{n}")]) + "\n",
            };
            assert_eq!(got, format!("this is {n}\n"), "{from:?} to {to}: {n}");
        }
        if to == "local" {
            assert_eq!(std::fs::read_dir(local_step(&w.home, "run-1", 1)).unwrap().count(), names.len() + 1);
            assert_eq!(std::fs::read_dir(w.home.join(".git/spruce/journal-local/tmp")).unwrap().count(), 0);
        }
    }
}

#[test]
fn a_partial_clone_asks_its_server_for_nothing() {
    for safe in ["", "safe = true\n"] {
        let w = World::new(NORMAL, &["--filter=blob:none", "--no-checkout"]);
        config(&w.home, safe);
        w.step("run-1", "one");
        w.step("run-1", "two");
        let trace = w.root.join("trace");
        let env = [("GIT_TRACE2_EVENT", trace.to_str().unwrap())];
        let (stream, _) = w.export(&w.run, None).unwrap();
        let got = w.import(&stream, None, &env).unwrap();
        assert_eq!(rows(&got), [row("run-1", "imported", 2, 2, 0)]);
        assert_eq!(fetches(&trace), 0, "{safe:?}");
        // it is there whole, without the server
        std::fs::rename(w.root.join("origin.git"), w.root.join("away.git")).unwrap();
        let home = w.open(&w.home);
        assert!(home.journal_diff("run-1", 2).unwrap().diff.contains("+two"));
        for n in 1..5 {
            let at = |d: &Path| git(d, &["cat-file", "blob", &format!("refs/spruce/journal/run-1^2:src/{n}.txt")]);
            assert_eq!(at(&w.home), at(&w.run));
        }
        std::fs::rename(w.root.join("away.git"), w.root.join("origin.git")).unwrap();

        // a commit of the project the server has and this clone has not: as in any clone, it is not fetched
        git(&w.run, &["commit", "-q", "-am", "pushed, not fetched"]);
        git(&w.run, &["push", "-q", "origin", "main"]);
        w.step("run-1", "three");
        let (stream, _) = w.export(&w.run, None).unwrap();
        let got = w.import(&stream, None, &env).unwrap();
        assert_eq!(rows(&got), [row("run-1", "missing_base", 0, 2, 0)]);
        assert_eq!(fetches(&trace), 0, "{safe:?}");
        git(&w.home, &["fetch", "-q"]);
        assert_eq!(rows(&w.import(&stream, None, &env).unwrap()), [row("run-1", "imported", 1, 3, 0)]);
        assert_eq!(fetches(&trace), 0, "{safe:?}");
    }
}

/// A content that is damaged in the sender's store: its snapshots are left out, all steps and sessions come.
#[test]
fn a_damaged_content_costs_its_snapshot() {
    for mode in [LOCAL, NORMAL] {
        let w = World::new(mode, &[]);
        w.step("run-1", "one");
        // (another new content, which must not go out alone)
        std::fs::write(w.run.join("new.txt"), "new\n").unwrap();
        w.step("run-1", "damaged");
        std::fs::remove_file(w.run.join("new.txt")).unwrap();
        w.step("run-1", "three");
        w.step("run-2", "healthy");
        let file = if mode == LOCAL {
            w.content("damaged\n")
        } else {
            let id = git(&w.run, &["rev-parse", "refs/spruce/journal/run-1~1^2:src/0.txt"]);
            w.run.join(".git/objects").join(&id[..2]).join(&id[2..])
        };
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, "damagee\n").unwrap();
        let (stream, sent) = w.export(&w.run, None).unwrap();
        assert_eq!((&sent[0]["sent"], &sent[0]["without_snapshot"]), (&json!(3), &json!(1)), "{mode:?} {sent:?}");
        assert_eq!((&sent[1]["sent"], &sent[1]["without_snapshot"]), (&json!(1), &json!(0)));
        let got = w.import(&stream, None, &[]).unwrap();
        assert_eq!(rows(&got), [row("run-1", "imported", 3, 3, 1), row("run-2", "imported", 1, 1, 0)], "{mode:?}");
    }
}

/// A step that cannot be sent: the session ends before it, the others come.
#[test]
fn an_unreadable_step_costs_the_rest_of_its_session() {
    type Harm = fn(&Path);
    let cases: [(&str, &str, Harm, u64); 5] = [
        ("a name for a path", "is a path", |d| std::fs::rename(d.join("log"), d.join("a:b")).unwrap(), 1),
        ("another one", "is a path", |d| std::fs::rename(d.join("log"), d.join("a\\b")).unwrap(), 1),
        // (a folder cannot be read as a file, whoever runs the test)
        (
            "no file",
            "cannot be read",
            |d| {
                std::fs::remove_file(d.join("log")).unwrap();
                std::fs::create_dir(d.join("log")).unwrap();
            },
            1,
        ),
        ("a damaged event", "cannot be read", |d| std::fs::write(d.join("event.json"), "{").unwrap(), 1),
        ("a lost step", "order", |d| std::fs::remove_dir_all(d).unwrap(), 1),
    ];
    for (what, why, harm, left) in cases {
        for last in [false, true] {
            if last && what == "a lost step" {
                continue; // (nobody can tell)
            }
            let w = World::new(LOCAL, &[]);
            w.step("run-1", "one");
            w.attached("run-1", &["log"]);
            if !last {
                w.step("run-1", "three");
            }
            w.step("run-2", "healthy");
            harm(&local_step(&w.run, "run-1", 2));
            let (stream, sent) = w.export(&w.run, None).unwrap_or_else(|e| panic!("{what}: {}", e.message));
            assert_eq!(sent.len(), 2, "{what}: {sent:?}");
            let said = sent[0]["unreadable"].as_str().unwrap_or_default();
            assert!(said.contains("after step 1") && said.contains(why), "{what}: {said}");
            assert_eq!(
                (&sent[0]["sent"], &sent[0]["step"]),
                (&json!(left), &json!(if last { 2 } else { 3 })),
                "{what}"
            );
            assert!(sent[1]["unreadable"].is_null() && sent[1]["sent"] == 1, "{what}: {sent:?}");
            let got = w.import(&stream, None, &[]).unwrap();
            assert_eq!(rows(&got), [row("run-1", "imported", left, 1, 0), row("run-2", "imported", 1, 1, 0)], "{what}");
        }
    }
}

/// The last event of a git journal is damaged: nothing of that session can be found, and that is said.
#[test]
fn a_damaged_tip_costs_its_session() {
    let w = World::new(NORMAL, &[]);
    w.step("run-1", "one");
    w.step("run-2", "healthy");
    let id = git(&w.run, &["rev-parse", "refs/spruce/journal/run-1:event.json"]);
    let file = w.run.join(".git/objects").join(&id[..2]).join(&id[2..]);
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, "not an object").unwrap();
    let (stream, sent) = w.export(&w.run, None).unwrap();
    assert_eq!((sent.len(), &sent[0]["sent"], &sent[1]["sent"]), (2, &json!(0), &json!(1)), "{sent:?}");
    assert!(sent[0]["unreadable"].as_str().is_some_and(|w| w.contains("run-1")), "{sent:?}");
    assert_eq!(rows(&w.import(&stream, None, &[]).unwrap()), [row("run-2", "imported", 1, 1, 0)]);
}

/// The sender is a partial clone that lacks contents, and its server is away.
#[test]
fn a_server_that_is_away_costs_the_snapshots_that_need_it() {
    let w = World::new(LOCAL, &["--filter=blob:none", "--no-checkout"]);
    let sender = w.open(&w.home);
    let step = |session: &str, tree: Option<String>| {
        let step = Step { session: session.into(), kind: "message".into(), tree, ..Step::default() };
        sender.journal_record(step).unwrap();
    };
    step("run-1", Some("HEAD".into()));
    step("run-1", None);
    step("run-2", Some(git(&w.home, &["hash-object", "-w", "-t", "tree", "/dev/null"])));
    std::fs::rename(w.root.join("origin.git"), w.root.join("away.git")).unwrap();
    let (stream, sent) = w.export(&w.home, None).unwrap();
    assert_eq!((&sent[0]["sent"], &sent[0]["without_snapshot"]), (&json!(2), &json!(1)), "{sent:?}");
    assert_eq!((&sent[1]["sent"], &sent[1]["without_snapshot"]), (&json!(1), &json!(0)), "{sent:?}");
    // with the server they are sent
    std::fs::rename(w.root.join("away.git"), w.root.join("origin.git")).unwrap();
    let (whole, sent) = w.export(&w.home, None).unwrap();
    assert_eq!(sent[0]["without_snapshot"], 0, "{sent:?}");
    for (stream, without) in [(stream, 1), (whole, 0)] {
        let _ = std::fs::remove_dir_all(w.run.join(".git/spruce/journal-local"));
        let got = w.open(&w.run).journal_import(&mut &stream[..], &ImportOpts::default()).unwrap();
        assert_eq!(rows(&got), [row("run-1", "imported", 2, 2, without), row("run-2", "imported", 1, 1, 0)]);
    }
}

/// The list of `have` says more than there is now: the session of it has a gap, the others come, also what they share
/// with it.
#[test]
fn an_old_list_is_a_gap() {
    for (mode, safe) in [(LOCAL, ""), (LOCAL, "safe = true\n"), (NORMAL, ""), (NORMAL, "safe = true\n")] {
        let w = World::new(mode, &[]);
        config(&w.home, &format!("{safe}{mode}"));
        w.step("run-1", "one");
        w.import(&w.export(&w.run, None).unwrap().0, None, &[]).unwrap();
        let mut have = vec![];
        w.open(&w.home).journal_have(&all(), None, &mut have).unwrap();
        // the journal goes; so does what its snapshot held
        if mode == LOCAL {
            std::fs::remove_dir_all(w.home.join(".git/spruce/journal-local")).unwrap();
        } else {
            git(&w.home, &["update-ref", "-d", "refs/spruce/journal/run-1"]);
            git(&w.home, &["-c", "gc.pruneExpire=now", "gc", "-q", "--prune=now"]);
        }
        // step 2 keeps a file of step 1, which the list has, and brings a new folder
        std::fs::create_dir_all(w.run.join("kept")).unwrap();
        std::fs::rename(w.run.join("src/0.txt"), w.run.join("kept/one.txt")).unwrap();
        std::fs::create_dir_all(w.run.join("fresh/deep")).unwrap();
        std::fs::write(w.run.join("fresh/deep/f.txt"), "fresh\n").unwrap();
        w.step("run-1", "two");
        // run-2 is new: all it holds came with run-1
        for d in ["src", "kept"] {
            std::fs::remove_dir_all(w.run.join(d)).unwrap();
        }
        let rec = Rec::new("message", "m", json!({})).snap();
        journal::record(&w.open(&w.run), "run-2", "claude", rec).unwrap();
        let (stream, sent) = w.export(&w.run, Some(&have)).unwrap();
        assert_eq!((&sent[0]["after"], &sent[0]["sent"]), (&json!(1), &json!(1)));
        let got = w.import(&stream, None, &[]).unwrap_or_else(|e| panic!("{mode:?} {safe:?}: {}", e.message));
        assert_eq!(rows(&got), [row("run-1", "gap", 0, 0, 0), row("run-2", "imported", 1, 1, 0)], "{mode:?} {safe:?}");
        if mode == NORMAL {
            assert_eq!(git(&w.home, &["show", "refs/spruce/journal/run-2^1:fresh/deep/f.txt"]), "fresh");
            git(&w.home, &["fsck", "--strict"]);
        }
        // with a new list all of it comes
        let mut have = vec![];
        w.open(&w.home).journal_have(&all(), None, &mut have).unwrap();
        let (stream, _) = w.export(&w.run, Some(&have)).unwrap();
        let got = w.import(&stream, None, &[]).unwrap();
        assert_eq!(rows(&got), [row("run-1", "imported", 2, 2, 0), row("run-2", "up_to_date", 0, 1, 0)]);
    }
}

//! Journal sessions as a stream from one clone to another (`journal_stream`): every source, cut, repeated, grown,
//! diverged, broken and hostile streams, and safe mode at the receiver.

use serde_json::{Value, json};
use sha2::Digest;
use spruce_vcs_core::journal::{self, Rec};
use spruce_vcs_core::journal_history::Reader;
use spruce_vcs_core::journal_stream::{Exported, Have, ImportOpts, Imported, Limits, Select, State};
use spruce_vcs_core::{Error, Identity, Main, Options, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;

// no fsmonitor daemon for test repositories
const ENV: [(&str, &str); 5] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
];

fn git_out(dir: &Path, args: &[&str]) -> std::process::Output {
    let who = [("GIT_AUTHOR_NAME", "T"), ("GIT_COMMITTER_NAME", "T")];
    let mail = [("GIT_AUTHOR_EMAIL", "t@example.com"), ("GIT_COMMITTER_EMAIL", "t@example.com")];
    Command::new("git").current_dir(dir).args(args).envs(ENV).envs(who).envs(mail).output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_out(dir, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Two clones of a project: `run` records, `home` receives. `ja`: a journal repository.
struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    run: PathBuf,
    home: PathBuf,
}

const MARK: &str = "marker-of-a-snapshot";

impl World {
    fn new(journal: &str) -> World {
        World::with(journal, &[])
    }

    fn with(journal: &str, init: &[&str]) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (run, home) = (root.join("run"), root.join("home"));
        for (d, bare) in [("run", false), ("origin.git", true), ("ja.git", true)] {
            let mut args = [&["init", "-q", "-b", "main"], init].concat();
            args.extend(bare.then_some("--bare"));
            args.push(d);
            git(&root, &args);
        }
        std::fs::create_dir_all(run.join("src/deep")).unwrap();
        std::fs::write(run.join("src/a.txt"), "a\n").unwrap();
        std::fs::write(run.join("src/deep/b.txt"), "b\n").unwrap();
        git(&run, &["add", "-A"]);
        git(&run, &["commit", "-q", "-m", "start"]);
        git(&run, &["remote", "add", "origin", "../origin.git"]);
        git(&run, &["push", "-q", "origin", "main"]);
        git(&root, &["clone", "-q", "origin.git", "home"]);
        let w = World { _tmp: tmp, root, run, home };
        w.config(&w.run, journal);
        w.config(&w.home, journal);
        w
    }

    fn config(&self, dir: &Path, text: &str) {
        let f = dir.join(".git/spruce/config.toml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text.replace("@", &self.root.display().to_string())).unwrap();
    }

    fn open(&self, dir: &Path) -> Repo {
        let opts = Options {
            identity: Some(Identity { name: "R".into(), email: "r@example.com".into(), signing_key: None }),
            git_env: ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            main: Some(Main::Local("main".into())),
            ..Options::default()
        };
        Repo::open(dir, opts).unwrap()
    }

    /// Step `n` of `session` in `dir`: it changes a file, and every second one has an attachment.
    fn step(&self, dir: &Path, session: &str, n: u64) {
        std::fs::write(dir.join("src/deep/b.txt"), format!("{MARK} {session} {n}\n")).unwrap();
        // (safe mode takes no unknown binary file)
        let safe = std::fs::read_to_string(self.home.join(".git/spruce/config.toml")).unwrap().contains("safe");
        std::fs::write(dir.join("new.bin"), if safe { *b"text" } else { [0u8, 1, n as u8, 255] }).unwrap();
        let mut r = Rec::new("message", &format!("step {n}"), json!({ "text": format!("said {n}"), "x": 0.1 })).snap();
        if n.is_multiple_of(2) {
            r.attach.push(("transcript.jsonl".into(), format!("line of {session} {n}\n").repeat(20).into_bytes()));
        }
        let e = journal::record(&self.open(dir), session, "claude", r).unwrap();
        assert_eq!(e.seq, n);
    }

    fn steps(&self, session: &str, steps: std::ops::RangeInclusive<u64>) {
        steps.for_each(|n| self.step(&self.run, session, n));
    }

    fn export(&self, prefix: &str, have: Option<&[u8]>) -> (Vec<u8>, Exported) {
        let have = have.map(|h| Have::read(&mut &h[..]).unwrap());
        let mut out = vec![];
        let sent = self.open(&self.run).journal_export(&all(prefix), have.as_ref(), &mut out).unwrap();
        assert_eq!(sent.bytes, out.len() as u64);
        (out, sent)
    }

    fn import(&self, stream: &[u8]) -> Result<Imported, Error> {
        self.import_as(stream, None)
    }

    fn import_as(&self, stream: &[u8], source: Option<&str>) -> Result<Imported, Error> {
        let opts = ImportOpts { source: source.map(String::from), ..Default::default() };
        self.open(&self.home).journal_import(&mut &stream[..], &opts)
    }

    fn have(&self, prefix: &str) -> Vec<u8> {
        let mut out = vec![];
        self.open(&self.home).journal_have(&all(prefix), None, &mut out).unwrap();
        out
    }

    /// Everything git has in a repository, reachable or not, and its refs.
    fn objects(&self, dir: &Path) -> Vec<u8> {
        let mut all = git_out(dir, &["cat-file", "--batch-all-objects", "--batch"]).stdout;
        all.extend(git_out(dir, &["for-each-ref"]).stdout);
        all
    }

    /// `home` has the steps of `session` as `run` has them: events, attachments, paths and snapshots.
    fn same(&self, session: &str, steps: u64) {
        let (run, home) = (self.open(&self.run), self.open(&self.home));
        let read = |d: &Path| Reader::open(d, run.opts.git_env.clone());
        let (theirs, ours) = (read(&self.run).steps(session).unwrap(), read(&self.home).steps(session).unwrap());
        assert_eq!(ours.len() as u64, steps);
        for (a, b) in theirs.iter().zip(ours.iter()) {
            let v = |s| serde_json::to_value(s).unwrap();
            assert_eq!(v(a), v(b));
        }
        assert_eq!(run.journal_source(session).unwrap(), home.journal_source(session).unwrap());
        for n in 1..=steps {
            let (a, b) = (run.journal_diff(session, n).unwrap(), home.journal_diff(session, n).unwrap());
            assert_eq!(a, b);
            assert!(b.diff.contains(&format!("+{MARK} {session} {n}")), "{}", b.diff);
        }
        let mut theirs = attachments(&run, session);
        theirs.retain(|(n, _)| *n <= steps);
        assert!(theirs == attachments(&home, session) && theirs.len() as u64 == steps / 2);
    }
}

fn all(prefix: &str) -> Select {
    Select { prefix: Some(prefix.into()), ..Select::default() }
}

/// The attachments of a session wherever it is, as (step, bytes).
fn attachments(repo: &Repo, session: &str) -> Vec<(u64, Vec<u8>)> {
    let local = repo.common_dir.join("spruce/journal-local/sessions").join(session);
    let evs = journal::read_events(repo, session).unwrap();
    let mut git_dir = repo.common_dir.clone();
    for d in std::fs::read_dir(repo.common_dir.join("spruce/journal-remotes")).into_iter().flatten().flatten() {
        git_dir = d.path();
    }
    evs.iter()
        .filter_map(|(id, e)| {
            let bytes = if local.exists() {
                std::fs::read(local.join(format!("{:08}/transcript.jsonl", e.seq))).ok()
            } else {
                let out = git_out(&git_dir, &["cat-file", "blob", &format!("{id}:transcript.jsonl")]);
                out.status.success().then_some(out.stdout)
            };
            Some((e.seq, bytes?))
        })
        .collect()
}

fn states(i: &Imported) -> Vec<(&str, State, u64, u64)> {
    i.sessions.iter().map(|s| (s.session.as_str(), s.state, s.added, s.step)).collect()
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

const NORMAL: &str = "";
const LOCAL: &str = "[journal]\nmode = \"local\"\n";
const REMOTE: &str = "[journal]\nmode = \"remote\"\nremote = \"@/ja.git\"\n";

/// Export here and import there; then what grew; then again.
fn round_trip(w: &World) {
    w.steps("run-1", 1..=4);
    w.steps("run-2", 1..=1);
    w.steps("other", 1..=1);
    let (first, sent) = w.export("run-", None);
    assert_eq!(
        sent.sessions.iter().map(|s| (s.session.as_str(), s.sent)).collect::<Vec<_>>(),
        [("run-1", 4), ("run-2", 1)]
    );
    let got = w.import(&first).unwrap();
    assert_eq!(states(&got), [("run-1", State::Imported, 4, 4), ("run-2", State::Imported, 1, 1)]);
    assert_eq!(got.bytes, first.len() as u64);
    w.same("run-1", 4);
    w.same("run-2", 1);
    assert!(w.open(&w.home).journal("other").is_err());

    // it goes back to a step
    let home = w.open(&w.home);
    let done = home.restore_step("run-1", 3).unwrap();
    assert_eq!(std::fs::read_to_string(w.home.join("src/deep/b.txt")).unwrap(), format!("{MARK} run-1 3\n"));
    assert_eq!(std::fs::read(w.home.join("new.bin")).unwrap(), [0, 1, 3, 255]);
    // (the tree before it is a step of that session: not what this test is about)
    assert_eq!((done.undo_step, done.undo_session.ends_with("run-1")), (5, true));

    // run-2 grows; everything again adds that, and leaves the session that has a step of its own here
    w.steps("run-2", 2..=3);
    let (again, _) = w.export("run-", None);
    let got = w.import(&again).unwrap();
    assert_eq!(states(&got), [("run-1", State::UpToDate, 0, 5), ("run-2", State::Imported, 2, 3)]);
    // only what is missing
    w.steps("run-2", 4..=5);
    let have = w.have("run-2");
    let (small, sent) = w.export("run-2", Some(&have));
    assert_eq!((sent.sessions[0].after, sent.sessions[0].sent), (3, 2));
    assert!(small.len() < again.len() / 2, "{} of {}", small.len(), again.len());
    assert!(!contains(&small, "said 3") && contains(&small, "said 4"));
    assert_eq!(states(&w.import(&small).unwrap()), [("run-2", State::Imported, 2, 5)]);
    w.same("run-2", 5);
    // nothing new: no content at all
    let (none, sent) = w.export("run-2", Some(&w.have("run-2")));
    assert_eq!((sent.sessions[0].sent, sent.contents), (0, 0));
    assert!(none.len() < 500, "{}", none.len());
    assert_eq!(states(&w.import(&none).unwrap()), [("run-2", State::UpToDate, 0, 5)]);
    assert_eq!(states(&w.import(&small).unwrap()), [("run-2", State::UpToDate, 0, 5)]);
}

#[test]
fn normal_goes_to_normal() {
    // the files of the project are there before the first session is
    let w = World::new(NORMAL);
    w.steps("run-1", 1..=1);
    let (all, first) = w.export("run-1", None);
    let (part, sent) = w.export("run-1", Some(&w.have("run-1")));
    assert!(sent.contents < first.contents && part.len() < all.len(), "{} of {}", sent.contents, first.contents);
    w.import(&part).unwrap();
    w.same("run-1", 1);
    let w = World::new(NORMAL);
    round_trip(&w);
    let tip = |d: &Path| git(d, &["rev-parse", "refs/spruce/journal/run-2"]);
    assert_eq!(tip(&w.run), tip(&w.home), "one history");
    git(&w.home, &["fsck", "--strict"]);
}

#[test]
fn local_goes_to_local_and_nowhere_else() {
    let w = World::new(LOCAL);
    let origin = w.objects(&w.root.join("origin.git"));
    let before = w.objects(&w.home);
    round_trip(&w);
    assert_eq!(w.objects(&w.home), before, "nothing in the project's objects or refs");
    assert_eq!(w.objects(&w.root.join("origin.git")), origin);
    // also when the receiver's own journals are the project's
    let w = World::new(LOCAL);
    w.config(&w.home, NORMAL);
    let before = w.objects(&w.home);
    w.steps("run-1", 1..=2);
    w.import(&w.export("run-1", None).0).unwrap();
    assert_eq!(w.open(&w.home).journal_source("run-1").unwrap(), "local");
    assert_eq!(w.objects(&w.home), before);
    w.same("run-1", 2);
}

#[test]
fn remote_goes_to_the_same_source_without_its_repository() {
    let w = World::new(REMOTE);
    std::fs::rename(w.root.join("ja.git"), w.root.join("away.git")).unwrap();
    round_trip(&w);
    let store = std::fs::read_dir(w.home.join(".git/spruce/journal-remotes")).unwrap().next().unwrap().unwrap().path();
    git(&store, &["fsck", "--strict"]);
    let refs = git(&w.home, &["for-each-ref"]);
    assert!(!refs.contains("journal"), "{refs}");
    assert!(!contains(&w.objects(&w.home), MARK));
    // the repository is back: both clones have one history to send
    std::fs::rename(w.root.join("away.git"), w.root.join("ja.git")).unwrap();
    for d in [&w.run, &w.home] {
        let pushed = w.open(d).journal_push();
        assert!(pushed["error"].is_null(), "{pushed}");
    }
    // a clone that never heard of that repository keeps the source
    let w = World::new(REMOTE);
    w.config(&w.home, NORMAL);
    w.steps("run-1", 1..=2);
    w.import(&w.export("run-1", None).0).unwrap();
    w.same("run-1", 2);
}

#[test]
fn sha256_repositories() {
    for mode in [NORMAL, LOCAL, REMOTE] {
        let w = World::with(mode, &["--object-format=sha256"]);
        w.steps("run-1", 1..=3);
        assert_eq!(states(&w.import(&w.export("run", None).0).unwrap()), [("run-1", State::Imported, 3, 3)]);
        w.same("run-1", 3);
        let other = World::new(mode);
        assert_eq!(other.import(&w.export("run", None).0).unwrap_err().slug, "object_format");
    }
}

#[test]
fn the_caller_names_the_store() {
    let w = World::new(NORMAL);
    w.steps("run-1", 1..=3);
    let stream = w.export("run-1", None).0;
    let before = w.objects(&w.home);
    let got = w.import_as(&stream, Some("local")).unwrap();
    assert_eq!((got.sessions[0].from.as_str(), got.sessions[0].source.as_str()), ("normal", "local"));
    assert_eq!(w.objects(&w.home), before);
    let (run, home) = (w.open(&w.run), w.open(&w.home));
    for n in 1..=3 {
        // also the first step: the snapshot says which commit it was taken on
        assert_eq!(home.journal_diff("run-1", n).unwrap().diff, run.journal_diff("run-1", n).unwrap().diff);
    }
    let paths = |d: &Path| {
        let steps = Reader::open(d, run.opts.git_env.clone()).steps("run-1").unwrap();
        steps.iter().map(|s| s.paths.clone()).collect::<Vec<_>>()
    };
    assert_eq!(paths(&w.run), paths(&w.home));
    assert!(home.safe_check(true).is_ok_and(|a| a.report.failures.is_empty()));
    // the list for a store the caller names, and a repeat into it
    w.steps("run-1", 4..=4);
    let mut have = vec![];
    home.journal_have(&all("run-1"), Some("local"), &mut have).unwrap();
    let (small, sent) = w.export("run-1", Some(&have));
    assert_eq!((sent.sessions[0].after, sent.sessions[0].sent), (3, 1));
    assert_eq!(states(&w.import_as(&small, Some("local")).unwrap()), [("run-1", State::Imported, 1, 4)]);
    assert_eq!(states(&w.import_as(&stream, Some("local")).unwrap()), [("run-1", State::UpToDate, 0, 4)]);

    // and into a journal's own git database, which has no history of the project
    w.config(&w.home, REMOTE);
    let id = w.open(&w.home).journal_sources().into_iter().find(|s| s.active).unwrap().id;
    w.import_as(&stream, Some(&id)).unwrap();
    git(&w.home.join(".git/spruce/journal-remotes").join(&id), &["fsck", "--strict"]);
    let diff = w.open(&w.home).journal_diff(&format!("{id}:run-1"), 1).unwrap().diff;
    assert_eq!(diff, run.journal_diff("run-1", 1).unwrap().diff);

    // from ordinary files into the project's objects
    let w = World::new(LOCAL);
    w.steps("run-1", 1..=3);
    w.import_as(&w.export("run-1", None).0, Some("normal")).unwrap();
    git(&w.home, &["fsck", "--strict"]);
    w.config(&w.home, NORMAL);
    w.open(&w.home).restore_step("run-1", 2).unwrap();
    assert_eq!(std::fs::read_to_string(w.home.join("src/deep/b.txt")).unwrap(), format!("{MARK} run-1 2\n"));
    assert_eq!(w.import_as(b"x\n", Some("nowhere")).unwrap_err().slug, "journal_stream");
    assert_eq!(w.import_as(&w.export("run-1", None).0, Some("nowhere")).unwrap_err().slug, "unknown_source");
}

/// A snapshot of `normal` whose commit of the project the receiver lacks.
#[test]
fn a_commit_that_is_not_here() {
    let w = World::new(NORMAL);
    w.steps("run-1", 1..=2);
    git(&w.run, &["add", "-A"]);
    git(&w.run, &["commit", "-q", "-m", "not pushed yet"]);
    w.steps("run-1", 3..=4);
    let stream = w.export("run-1", None).0;
    assert_eq!(states(&w.import(&stream).unwrap()), [("run-1", State::MissingBase, 2, 2)]);
    git(&w.home, &["fsck", "--strict"]);
    w.same("run-1", 2);
    git(&w.run, &["push", "-q", "origin", "main"]);
    git(&w.home, &["fetch", "-q"]);
    let rest = w.export("run-1", Some(&w.have("run-1"))).0;
    assert_eq!(states(&w.import(&rest).unwrap()), [("run-1", State::Imported, 2, 4)]);
    w.same("run-1", 4);
}

/// Journals fetched as metadata have no snapshots and lack steps.
#[test]
fn metadata_copies() {
    let w = World::new(NORMAL);
    w.steps("run-1", 1..=2);
    let repo = w.open(&w.run);
    journal::record(&repo, "run-1", "claude", Rec::new("thinking", "hm", json!({}))).unwrap();
    w.steps("run-1", 4..=4);
    spruce_vcs_core::journal_sync::build_meta(&repo).unwrap();
    git(&w.run, &["update-ref", "-d", "refs/spruce/journal/run-1"]);
    let stream = w.export("run-1", None).0;
    assert_eq!(states(&w.import(&stream).unwrap()), [("run-1", State::Imported, 3, 4)]);
    let tip = |d: &Path| git(d, &["rev-parse", "refs/spruce/journal-meta/run-1"]);
    assert_eq!(tip(&w.run), tip(&w.home));
    let (_, sent) = w.export("run-1", Some(&w.have("run-1")));
    assert_eq!((sent.sessions[0].after, sent.sessions[0].sent), (4, 0));
    assert_eq!(states(&w.import_as(&stream, Some("local")).unwrap()), [("run-1", State::Imported, 3, 4)]);
    assert_eq!(states(&w.import_as(&stream, Some("local")).unwrap()), [("run-1", State::UpToDate, 0, 4)]);
}

#[test]
fn a_cut_stream_leaves_whole_steps() {
    for mode in [NORMAL, LOCAL, REMOTE] {
        let w = World::new(mode);
        w.steps("run-1", 1..=4);
        let (stream, _) = w.export("run-1", None);
        let mut last = 0;
        // longer and longer parts, each into what the ones before left
        for part in 1..24 {
            let cut = stream.len() * part / 24;
            let e = w.import(&stream[..cut]).unwrap_err();
            assert_eq!((e.slug.as_str(), e.code()), ("journal_stream_cut", 8), "{mode} {cut}: {}", e.message);
            let step = e.data["sessions"][0]["step"].as_u64().unwrap_or(0);
            assert!(step >= last, "{mode} {cut}: {step} after {last}");
            last = step;
            if step > 0 {
                w.same("run-1", step);
            }
        }
        assert!(last >= 2, "{mode}: {last}");
        assert_eq!(w.import(&stream[..stream.len() - 1]).unwrap_err().slug, "journal_stream_cut");
        let rest = w.export("run-1", Some(&w.have("run-1"))).0;
        w.import(&rest).unwrap();
        w.same("run-1", 4);
        assert_eq!(states(&w.import(&stream).unwrap()), [("run-1", State::UpToDate, 0, 4)]);
        // nothing is left in the way
        for d in [".git/spruce/tmp", ".git/spruce/journal-local/tmp"] {
            assert_eq!(std::fs::read_dir(w.home.join(d)).into_iter().flatten().count(), 0, "{mode}: {d}");
        }
    }
}

#[test]
fn a_diverged_session_stays() {
    for mode in [NORMAL, LOCAL, REMOTE] {
        let w = World::new(mode);
        w.steps("run-1", 1..=2);
        w.import(&w.export("run-1", None).0).unwrap();
        // both go on
        journal::record(&w.open(&w.home), "run-1", "claude", Rec::new("message", "its own", json!({}))).unwrap();
        w.steps("run-1", 3..=4);
        w.steps("run-2", 1..=1);
        let before = serde_json::to_value(w.open(&w.home).journal("run-1").unwrap()).unwrap();
        let have = w.have("run-");
        for have in [None, Some(&have[..])] {
            let (stream, sent) = w.export("run-", have);
            assert_eq!(sent.sessions[0].differs, have.is_some());
            let got = w.import(&stream).unwrap();
            assert_eq!((got.sessions[0].state, got.sessions[0].added), (State::Diverged, 0), "{mode}");
            // the others are not held up
            assert_ne!(got.sessions[1].state, State::Diverged);
            assert_eq!(serde_json::to_value(w.open(&w.home).journal("run-1").unwrap()).unwrap(), before);
        }
        w.same("run-2", 1);
        // the receiver being further along is no difference
        w.step(&w.home, "run-2", 2);
        let got = w.import(&w.export("run-2", None).0).unwrap();
        assert_eq!(states(&got), [("run-2", State::UpToDate, 0, 2)]);
        // steps after ones that are not here
        let fresh = World::new(mode);
        w.steps("run-2", 2..=2);
        let list = json!({ "source": "x", "session": "run-3", "step": 2, "digest": "x", "metadata": null });
        assert!(
            Have::read(&mut format!("{}\n{list}\n", String::from_utf8_lossy(&have).lines().next().unwrap()).as_bytes())
                .is_ok()
        );
        let (whole, _) = w.export("run-2", None);
        let late = edit(&whole, |r| {
            if r["is"] == "session" {
                r["after"] = json!(7)
            }
        });
        assert_eq!(states(&fresh.import(&late).unwrap_err_or_gap()), [("run-2", State::Gap, 0, 0)]);
    }
}

/// For a stream whose `after` was changed: its steps are out of order then, and the report says why it stopped.
trait GapOf {
    fn unwrap_err_or_gap(self) -> Imported;
}

impl GapOf for Result<Imported, Error> {
    fn unwrap_err_or_gap(self) -> Imported {
        let e = self.unwrap_err();
        let s = &e.data["sessions"][0];
        assert_eq!(s["state"], "gap", "{}", e.data);
        Imported {
            sessions: vec![spruce_vcs_core::journal_stream::Received {
                session: s["session"].as_str().unwrap().into(),
                from: String::new(),
                source: String::new(),
                state: State::Gap,
                added: s["added"].as_u64().unwrap(),
                step: s["step"].as_u64().unwrap(),
                without_snapshot: 0,
            }],
            bytes: 0,
        }
    }
}

// ---- streams made by hand ----

/// (record, its bytes)
type Parts = Vec<(Value, Vec<u8>)>;

fn parts(stream: &[u8]) -> Parts {
    let mut at = 0;
    let line = |at: &mut usize| {
        let end = *at + stream[*at..].iter().position(|&b| b == b'\n').unwrap();
        let v: Value = serde_json::from_slice(&stream[*at..end]).unwrap();
        *at = end + 1;
        v
    };
    let mut found = vec![(line(&mut at), vec![])];
    while at < stream.len() {
        let r = line(&mut at);
        let n = (r["size"].as_u64().unwrap_or(0) + r["commit"].as_u64().unwrap_or(0)) as usize;
        found.push((r, stream[at..at + n].to_vec()));
        at += n + 1;
    }
    found
}

fn join(parts: &Parts) -> Vec<u8> {
    let mut out = format!("{}\n", parts[0].0).into_bytes();
    for (r, data) in &parts[1..] {
        out.extend(format!("{r}\n").into_bytes());
        out.extend(data);
        out.push(b'\n');
    }
    out
}

fn edit(stream: &[u8], f: impl Fn(&mut Value)) -> Vec<u8> {
    let mut p = parts(stream);
    p.iter_mut().for_each(|(r, _)| f(r));
    join(&p)
}

fn id(kind: &str, data: &[u8]) -> String {
    let mut all = format!("{kind} {}\0", data.len()).into_bytes();
    all.extend(data);
    sha1_smol::Sha1::from(&all).digest().to_string()
}

fn tree(entries: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut out = vec![];
    for (mode, name, id) in entries {
        out.extend(format!("{mode} {name}\0").into_bytes());
        out.extend((0..20).map(|i| u8::from_str_radix(&id[2 * i..2 * i + 2], 16).unwrap()));
    }
    out
}

/// A stream of one step whose snapshot has the folders `trees` (the last one is its root) and the contents `blobs`.
fn made(source: &str, session: &str, blobs: &[&[u8]], trees: &[Vec<u8>]) -> Parts {
    let rec = |kind: &str, is: &str, d: &[u8]| (json!({ "is": is, "id": id(kind, d), "size": d.len() }), d.to_vec());
    let mut p: Parts = vec![
        (json!({ "spruce_journal_stream": 1, "ids": "sha1" }), vec![]),
        (json!({ "is": "session", "session": session, "source": source, "after": 0, "digest": "" }), vec![]),
    ];
    p.extend(blobs.iter().map(|b| rec("blob", "blob", b)));
    p.extend(trees.iter().map(|t| rec("tree", "tree", t)));
    let root = id("tree", trees.last().unwrap());
    let who = "X <x@example.com> 1700000000 +0000";
    let snap = format!("tree {root}\nauthor {who}\ncommitter {who}\n\nspruce snapshot\n").into_bytes();
    let event = json!({ "format": 1, "seq": 1, "time": "2026-12-20T10:00:00Z", "session": session, "agent": "x",
                        "type": "message", "snapshot": id("commit", &snap), "tree": root, "changed": true });
    let event = event.to_string().into_bytes();
    p.push(rec("commit", "snapshot", &snap));
    let mut step = rec("blob", "step", &event);
    step.0["snapshot"] = json!(true);
    p.push(step);
    p.push((json!({ "is": "end" }), vec![]));
    p
}

/// Every file under the clone and around it, with what it holds.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(files(&p)) } else { out.push((p.clone(), std::fs::read(&p).unwrap_or_default())) }
    }
    out.sort();
    out
}

#[test]
fn hostile_streams() {
    let w = World::new(LOCAL);
    let blob = id("blob", b"x");
    let flat = tree(&[("100644", "f", &blob)]);
    let good = made("local", "s", &[b"x"], std::slice::from_ref(&flat));
    let field = |is: &str, key: &str, v: Value| {
        edit(&join(&good), |r| {
            if r["is"] == is {
                r[key] = v.clone();
            }
        })
    };
    // (the content it needs may be there from an earlier case)
    let with = |entries: &[(&str, &str, &str)]| {
        let used = entries.iter().any(|(_, _, i)| *i == blob);
        join(&made("local", "s", if used { &[b"x"] } else { &[] }, &[tree(entries)]))
    };
    let mut cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("no stream", b"hello\n".to_vec(), "journal_stream"),
        ("nothing", vec![], "journal_stream_cut"),
        ("a record of the future", field("step", "is", json!("later")), "journal_stream"),
        ("another content", field("blob", "id", json!("0".repeat(40))), "journal_stream"),
        ("a path for an id", field("blob", "id", json!("../../../../../evil")), "journal_stream"),
        ("a longer record", field("blob", "size", json!(0)), "journal_stream"),
        ("a size that is a lie", field("blob", "size", json!(900_000_000)), "journal_stream_cut"),
        ("too large", field("blob", "size", json!(u64::MAX)), "journal_stream_limit"),
        ("a negative size", field("blob", "size", json!(-1)), "journal_stream"),
        ("an event too large", field("step", "size", json!(1u64 << 40)), "journal_stream_limit"),
        ("a session elsewhere", field("session", "session", json!("../s")), "journal_stream"),
        ("no session", field("session", "session", json!("")), "journal_stream"),
        ("another session", field("session", "session", json!("t")), "journal_stream"),
        ("a source elsewhere", field("session", "source", json!("../x")), "journal_stream"),
        ("a source it is not", field("session", "source", json!("remote-0123456789ab")), "unknown_source"),
        ("a begun session", field("session", "digest", json!("x")), "journal_stream"),
        ("a name that leads up", with(&[("100644", "..", &blob)]), "journal_stream"),
        ("a name with folders", with(&[("100644", "../../x", &blob)]), "journal_stream"),
        ("a git folder", with(&[("100644", ".Git", &blob)]), "journal_stream"),
        ("no name", with(&[("100644", "", &blob)]), "journal_stream"),
        ("a name twice", with(&[("100644", "f", &blob), ("100755", "f", &blob)]), "journal_stream"),
        ("a mode git has not", with(&[("104755", "f", &blob)]), "journal_stream"),
        ("a file for a folder", with(&[("40000", "f", &blob)]), "journal_stream"),
        ("a missing content", with(&[("100644", "f", &id("blob", b"not sent"))]), "journal_stream"),
        (
            "a content for nothing",
            join(&made("local", "s", &[b"x", b"y"], std::slice::from_ref(&flat))),
            "journal_stream",
        ),
        ("a folder that is none", join(&made("local", "s", &[], &[b"zzz".to_vec()])), "journal_stream"),
        ("a very long line", vec![b'x'; 3 << 20], "journal_stream_limit"),
    ];
    let mut newer = good.clone();
    newer[0].0["spruce_journal_stream"] = json!(2);
    cases.push(("a newer version", join(&newer), "newer_format"));
    let mut dropped = good.clone();
    dropped.retain(|(r, _)| r["is"] != "snapshot" && r["is"] != "tree" && r["is"] != "blob");
    cases.push(("a snapshot that did not come", join(&dropped), "journal_stream"));
    for name in ["../../evil", "/tmp/evil", "event.json", "Event.JSON", "..", "", "a\\b", "c:d"] {
        let mut p = good.clone();
        let file = json!({ "is": "file", "name": name, "id": id("blob", b"evil"), "size": 4 });
        p.insert(p.len() - 2, (file, b"evil".to_vec()));
        let sum = sha2::Sha256::digest(format!("{} {name}\n", id("blob", b"evil")));
        let step = p.len() - 2;
        p[step].0["files"] = json!(sum.iter().map(|b| format!("{b:02x}")).collect::<String>());
        cases.push(("an attachment elsewhere", join(&p), "journal_stream"));
    }
    // every folder holds the one before ten times: 10^30 paths
    let mut trees = vec![flat.clone()];
    for _ in 0..30 {
        let below = id("tree", trees.last().unwrap());
        let names: Vec<String> = (0..10).map(|n| n.to_string()).collect();
        trees.push(tree(&names.iter().map(|n| ("40000", n.as_str(), below.as_str())).collect::<Vec<_>>()));
    }
    cases.push(("more paths than there can be", join(&made("local", "s", &[b"x"], &trees)), "journal_stream_limit"));
    let mut trees = vec![flat.clone()];
    for _ in 0..5000 {
        trees.push(tree(&[("40000", "d", &id("tree", trees.last().unwrap()))]));
    }
    cases.push(("deeper than there can be", join(&made("local", "s", &[b"x"], &trees)), "journal_stream_limit"));

    let store = w.home.join(".git/spruce/journal-local");
    // (what safe mode found clean is remembered)
    let checked = w.home.join(".git/spruce/safe");
    let outside = |all: Vec<(PathBuf, Vec<u8>)>| {
        all.into_iter().filter(|(p, _)| !p.starts_with(&store) && !p.starts_with(&checked)).collect::<Vec<_>>()
    };
    let before = outside(files(&w.root));
    for safe in ["", "safe = true\n"] {
        w.config(&w.home, &format!("{safe}{LOCAL}"));
        for (what, stream, slug) in &cases {
            let e = w.import(stream).map(|_| ()).expect_err(what);
            assert_eq!(e.slug, *slug, "{what}: {}", e.message);
            assert!(w.open(&w.home).journal("s").is_err(), "{what}");
            assert!(!files(&store).iter().any(|(p, _)| p.ends_with("event.json")), "{what}");
        }
    }
    w.config(&w.home, LOCAL);
    let new: Vec<PathBuf> =
        outside(files(&w.root)).into_iter().filter(|f| !before.contains(f)).map(|(p, _)| p).collect();
    assert!(new.is_empty(), "written outside of the store: {new:?}");
    // the stream they were made from is a good one
    assert_eq!(states(&w.import(&join(&good)).unwrap()), [("s", State::Imported, 1, 1)]);

    // what a small receiver takes
    let limited = |limits| w.open(&w.home).journal_import(&mut &join(&good)[..], &ImportOpts { source: None, limits });
    assert_eq!(limited(Limits { content: 0, ..Limits::default() }).unwrap_err().slug, "journal_stream_limit");
    assert_eq!(limited(Limits { total: 200, ..Limits::default() }).unwrap_err().slug, "journal_stream_limit");
}

/// Bytes changed anywhere never make a step that is not whole, and never a panic.
#[test]
fn broken_bytes() {
    let w = World::new(LOCAL);
    w.steps("run-1", 1..=2);
    let (stream, _) = w.export("run-1", None);
    let events = |w: &World| serde_json::to_value(w.open(&w.run).journal("run-1").unwrap()).unwrap();
    let sent = events(&w);
    for i in 0..150 {
        let mut bad = stream.clone();
        let at = (i * 7919 + 13) % bad.len();
        bad[at] ^= 1 << (i % 8);
        let _ = w.import(&bad);
        let got = w.open(&w.home).journal("run-1").map(|e| serde_json::to_value(e).unwrap()).unwrap_or(json!([]));
        let n = got.as_array().unwrap().len();
        assert_eq!(got.as_array().unwrap()[..], sent.as_array().unwrap()[..n], "byte {at}");
    }
    w.import(&stream).unwrap();
    w.same("run-1", 2);
}

#[test]
fn safe_mode_looks_before_it_stores() {
    let secret = format!("ghp_{}", "aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC5");
    for mode in [NORMAL, LOCAL, REMOTE] {
        let w = World::new(mode);
        w.config(&w.home, &format!("safe = true\n{mode}"));
        w.steps("run-1", 1..=3);
        // what is clean comes in
        assert_eq!(states(&w.import(&w.export("run-1", None).0).unwrap()), [("run-1", State::Imported, 3, 3)]);
        w.same("run-1", 3);
        let before = files(&w.home.join(".git"));
        let same = |what: &str| {
            let now = files(&w.home.join(".git"));
            let new: Vec<_> = now.iter().filter(|f| !before.contains(f)).map(|(p, _)| p).collect();
            // (what the checks found clean is remembered)
            assert!(new.iter().all(|p| p.to_string_lossy().contains("safe")), "{mode} {what}: {new:?}");
        };
        // a secret in a file of a snapshot
        let run = w.open(&w.run);
        std::fs::write(w.run.join("key.txt"), format!("token {secret}\n")).unwrap();
        journal::record(&run, "bad-1", "x", Rec::new("message", "m", json!({})).snap()).unwrap();
        std::fs::remove_file(w.run.join("key.txt")).unwrap();
        // a file a snapshot may not have by its name
        std::fs::write(w.run.join("tool.zip"), "PK").unwrap();
        journal::record(&run, "bad-2", "x", Rec::new("message", "m", json!({})).snap()).unwrap();
        std::fs::remove_file(w.run.join("tool.zip")).unwrap();
        for (session, what) in [("bad-1", "key.txt"), ("bad-2", "tool.zip")] {
            let e = w.import(&w.export(session, None).0).unwrap_err();
            assert!(spruce_vcs_core::safe::is_refusal(&e), "{mode}: {}", e.message);
            assert!(e.message.contains(what) && !e.message.contains(&secret), "{}", e.message);
            assert!(w.open(&w.home).journal(session).is_err());
            same(what);
        }
        // in an event and an attachment that were not masked
        for (what, data, attached) in
            [("event.json", json!({ "text": secret }), "fine"), ("log.txt", json!({}), secret.as_str())]
        {
            w.config(
                &w.run,
                &match mode {
                    NORMAL => "[journal]\nredact = false\n".to_string(),
                    m => format!("{m}redact = false\n"),
                },
            );
            let mut r = Rec::new("message", "m", data);
            r.attach.push(("log.txt".into(), attached.as_bytes().to_vec()));
            let session = format!("text-{}", what.len());
            journal::record(&w.open(&w.run), &session, "x", r).unwrap();
            let e = w.import(&w.export(&session, None).0).unwrap_err();
            assert!(spruce_vcs_core::safe::is_refusal(&e) && e.message.contains(what), "{mode}: {}", e.message);
            same(what);
        }
    }
}

/// Several processes bring the same sessions in at once: every step is there once.
#[test]
fn at_the_same_time() {
    for mode in [NORMAL, LOCAL, REMOTE] {
        let w = World::new(mode);
        w.steps("run-1", 1..=6);
        let (stream, _) = w.export("run-1", None);
        let added: u64 = std::thread::scope(|s| {
            let all: Vec<_> = (0..4).map(|_| s.spawn(|| w.import(&stream).unwrap())).collect();
            all.into_iter()
                .map(|t| t.join().unwrap())
                .map(|i| (i.sessions[0].added, i.sessions[0].state))
                .map(|(n, s)| {
                    assert_ne!(s, State::Diverged);
                    n
                })
                .sum()
        });
        assert_eq!(added, 6, "{mode}");
        w.same("run-1", 6);
    }
}

/// What a cut stream left is pruned, and comes again.
#[test]
fn a_prune_after_a_cut_stream() {
    let w = World::new(LOCAL);
    w.steps("run-1", 1..=2);
    w.steps("run-2", 1..=2);
    let (stream, _) = w.export("run-1", None);
    w.import(&w.export("run-2", None).0).unwrap();
    // everything but the end of the last step: its contents are there
    w.import(&stream[..stream.len() - 200]).unwrap_err();
    let count = || files(&w.home.join(".git/spruce/journal-local/files")).len();
    let before = count();
    let home = w.open(&w.home);
    spruce_vcs_core::journal_prune::prune_source_cmd(&home, Some("local"), Some("0s".into()), false, false).unwrap();
    assert!(count() < before);
    let have = w.have("run-");
    w.import(&w.export("run-", Some(&have)).0).unwrap();
    w.same("run-1", 2);
    w.same("run-2", 2);
}

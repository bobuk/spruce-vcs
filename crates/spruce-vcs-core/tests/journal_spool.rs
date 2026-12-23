//! Steps that cannot be written into their journal at once (`journal_spool`), through the library: kept, published
//! later as they were, once and in order, or counted as lost. Failures are made at named points
//! (`journal_spool::set_faults`); processes that end at one are this test binary run again ([`child`]).

use serde_json::{Value, json};
use spruce_vcs_core::journal::{self, Event, Rec, SnapshotOf, SnapshotSource};
use spruce_vcs_core::journal_spool::{Counts, StepId, StepOutcome, set_faults};
use spruce_vcs_core::{Identity, Main, Options, Repo, Step, journal_prune, journal_store};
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
const FULL: &str = "queue=enospc;publish=enospc";
const TIME: &str = "2026-02-03T04:05:06Z";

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

fn open_at(dir: &Path) -> Repo {
    let opts = Options {
        identity: Some(Identity { name: "R".into(), email: "r@example.com".into(), signing_key: None }),
        git_env: ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        journal_push: None,
        main: Some(Main::Local("main".into())),
        cwd: None,
        agent: None,
        local_records: false,
    };
    Repo::open(dir, opts).unwrap()
}

/// A project and two journal repositories.
struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    app: PathBuf,
}

/// Every place journals are kept in.
const MODES: [&str; 4] = ["normal", "local", "ja", "jb"];

impl World {
    fn new(mode: &str) -> World {
        World::with(mode, &[])
    }

    /// `extra`: arguments of `git init`.
    fn with(mode: &str, extra: &[&str]) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let app = root.join("app");
        for (d, bare) in [("app", false), ("ja", true), ("jb", true)] {
            let mut args = vec!["init", "-q", "-b", "main"];
            args.extend(extra);
            if bare {
                args.push("--bare");
            }
            args.push(d);
            git(&root, &args);
        }
        std::fs::write(app.join("a.txt"), "first\n").unwrap();
        git(&app, &["add", "-A"]);
        git(&app, &["commit", "-q", "-m", "start"]);
        let w = World { _tmp: tmp, root, app };
        w.set(mode, "");
        w
    }

    /// `mode`: `normal`, `local`, or the journal repository `ja` or `jb`; `more`: other lines of the configuration,
    /// those of `[journal]` first.
    fn set(&self, mode: &str, more: &str) {
        let f = self.app.join(".git/spruce/config.toml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let place = match mode {
            "normal" | "local" => format!("mode = \"{mode}\"\n"),
            j => format!("mode = \"remote\"\nremote = \"{}\"\n", self.root.join(j).display()),
        };
        let safe = if more.contains("safe = true") { "safe = true\n" } else { "" };
        std::fs::write(f, format!("{safe}[journal]\n{place}{}\n", more.replace("safe = true", ""))).unwrap();
        // a kept configuration is trusted when it is a little older than its reader
        std::thread::sleep(std::time::Duration::from_millis(40));
    }

    fn open(&self) -> Repo {
        open_at(&self.app)
    }

    /// Everything under the project's git folder and in the journal repositories: names and contents, of git objects
    /// what is in them.
    fn everything(&self) -> Vec<u8> {
        let mut all = files(&self.app.join(".git"));
        let mut dbs = vec![self.app.clone(), self.root.join("ja"), self.root.join("jb")];
        let remotes = std::fs::read_dir(self.app.join(".git/spruce/journal-remotes")).into_iter().flatten().flatten();
        dbs.extend(remotes.map(|e| e.path()).filter(|p| p.join("HEAD").exists()));
        for d in dbs {
            all.extend(git_out(&d, &["cat-file", "--batch-all-objects", "--batch"]).stdout);
            all.extend(git_out(&d, &["for-each-ref"]).stdout);
        }
        all
    }

    /// The folder of the queue that has something.
    fn spool(&self) -> PathBuf {
        let base = self.app.join(".git/spruce");
        let remotes = std::fs::read_dir(base.join("journal-remotes")).into_iter().flatten().flatten();
        let mut all = vec![base.join("journal-spool"), base.join("journal-local/spool")];
        all.extend(remotes.map(|e| e.path().join("spool")));
        let busy = |d: &PathBuf| std::fs::read_dir(d.join("pending")).is_ok_and(|mut r| r.next().is_some());
        all.into_iter().find(busy).expect("something waits")
    }
}

/// Names and contents of all files below `d`.
fn files(d: &Path) -> Vec<u8> {
    let mut out = vec![];
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        out.extend(e.file_name().to_string_lossy().bytes());
        out.push(b'\n');
        if e.path().is_dir() {
            out.extend(files(&e.path()));
        } else {
            out.extend(std::fs::read(e.path()).unwrap_or_default());
        }
    }
    out
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

fn step(session: &str, text: &str, dir: Option<&Path>) -> Step {
    Step {
        session: session.into(),
        kind: "tool".into(),
        summary: text.into(),
        data: json!({ "text": text }),
        worktree: dir.map(Path::to_path_buf),
        time: Some(TIME.into()),
        ..Step::default()
    }
}

fn recorded(o: StepOutcome) -> Event {
    match o {
        StepOutcome::Recorded(e) => *e,
        o => panic!("not recorded: {o:?}"),
    }
}

fn queued(o: StepOutcome) {
    assert!(matches!(o, StepOutcome::Queued(_)), "{o:?}");
}

fn skipped(o: StepOutcome) -> spruce_vcs_core::journal_spool::Unrecorded {
    match o {
        StepOutcome::Skipped(u) => u,
        o => panic!("not skipped: {o:?}"),
    }
}

/// `f` with these failures.
fn failing<T>(spec: &str, f: impl FnOnce() -> T) -> T {
    set_faults(spec);
    let out = f();
    set_faults("");
    out
}

/// (pending, skipped) of all sources together.
fn totals(repo: &Repo) -> (usize, u64) {
    let all = repo.journal_unrecorded();
    (all.iter().map(|c| c.pending).sum(), all.iter().map(|c| c.skipped).sum())
}

fn of<'a>(all: &'a [Counts], source: &str) -> &'a Counts {
    all.iter().find(|c| c.source == source).unwrap_or_else(|| panic!("no {source} in {all:?}"))
}

fn ids(repo: &Repo, session: &str) -> Vec<String> {
    let evs = repo.journal(session).unwrap();
    assert_eq!(evs.iter().map(|e| e.seq).collect::<Vec<_>>(), (1..=evs.len() as u64).collect::<Vec<_>>());
    evs.into_iter().map(|e| e.id.unwrap()).collect()
}

/// `a.txt` in the snapshot of a step, taken back into the worktree.
fn restored(w: &World, repo: &Repo, session: &str, seq: u64) -> String {
    repo.restore_step(session, seq).unwrap();
    std::fs::read_to_string(w.app.join("a.txt")).unwrap()
}

// ---- other processes ----

/// Not a test by itself: what another process does. `SPOOL_CHILD`: `accept <dir> <session> <id>...` hands over steps
/// with a snapshot, `race <dir> <session> <who> <n>` shared and own steps with replays in between, `replay <dir>`.
#[test]
fn child() {
    let Ok(args) = std::env::var("SPOOL_CHILD") else { return };
    let args: Vec<&str> = args.split(' ').collect();
    let dir = PathBuf::from(args[1]);
    let repo = open_at(&dir);
    match args[0] {
        "accept" | "accept-plain" => {
            let of = (args[0] == "accept").then_some(dir.as_path());
            for id in &args[3..] {
                repo.journal_accept(id, step(args[2], id, of)).unwrap();
            }
        }
        "race" => {
            for n in 0..args[4].parse::<usize>().unwrap() {
                // every third step meets a full disk where it would be published
                set_faults(if n % 3 == 1 { "publish=enospc" } else { "" });
                repo.journal_accept(&format!("both-{n}"), step(args[2], "the same", None)).unwrap();
                repo.journal_accept(&format!("{}-{n}", args[3]), step(args[2], "the same", None)).unwrap();
                set_faults("");
                repo.journal_replay();
            }
        }
        "replay" => {
            repo.journal_replay();
        }
        other => panic!("{other}"),
    }
}

fn spawn(args: &str, faults: &str) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture"])
        .env("SPOOL_CHILD", args)
        .env("SPRUCE_TEST_JOURNAL", faults)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_for(file: &Path) {
    for _ in 0..2000 {
        if file.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("{} did not come", file.display());
}

// ---- keeping and replaying ----

#[test]
fn a_kept_step_is_published_as_it_was() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        assert_eq!(totals(&repo), (0, 0));
        std::fs::write(w.app.join("a.txt"), "at the step\n").unwrap();
        let rec = || {
            let mut r = Rec::new("tool", "with files", json!({ "n": 1 }));
            r.time = Some(TIME.into());
            r.attach = vec![("log.txt".into(), b"attached text".to_vec()), ("raw.bin".into(), vec![0, 159, 146, 150])];
            r
        };
        let snap = || Some(SnapshotSource::Dir(SnapshotOf { dir: &w.app, exclude: &[] }));
        failing("publish=enospc", || {
            queued(journal::append_step(&repo, StepId::Own("s/1"), "S", "a", rec(), snap()).unwrap());
            // the same step again is the same step
            queued(journal::append_step(&repo, StepId::Own("s/1"), "S", "a", rec(), snap()).unwrap());
            // one behind it waits too, also when it could be written itself
            queued(repo.journal_accept("s/2", step("S", "second", None)).unwrap());
        });
        assert_eq!(totals(&repo), (2, 0), "{mode}");
        let warned = repo.take_journal_warnings();
        assert!(warned.iter().any(|w| w.contains("waits to be written (no space left on the disk")), "{warned:?}");
        // the worktree moves on, on another branch, and what git does not need goes
        std::fs::write(w.app.join("a.txt"), "later\n").unwrap();
        git(&w.app, &["checkout", "-q", "-b", "other"]);
        git(&w.app, &["commit", "-qam", "later"]);
        for d in [w.app.clone(), w.spool().parent().unwrap().to_path_buf()] {
            if d == w.app || d.join("HEAD").exists() {
                git(&d, &["gc", "-q", "--prune=now"]);
            }
        }

        // another process
        let repo = w.open();
        assert_eq!(totals(&repo), (2, 0), "{mode}");
        let done = repo.journal_replay();
        assert_eq!((done.published, done.dropped, done.pending), (2, 0, 0), "{mode}");
        assert_eq!(totals(&repo), (0, 0));
        assert_eq!(ids(&repo, "S"), ["s/1", "s/2"], "{mode}");
        let evs = repo.journal("S").unwrap();
        assert_eq!((evs[0].time.as_str(), evs[0].branch.as_deref()), (TIME, Some("main")), "{mode}");
        assert_eq!((evs[0].summary.as_str(), &evs[0].data), ("with files", &json!({ "n": 1 })));
        assert!(evs[0].changed && evs[0].snapshot.is_some());
        let all = w.everything();
        assert!(contains(&all, "attached text") && contains(&all, "log.txt") && contains(&all, "raw.bin"), "{mode}");
        assert!(!contains(&all, " commit\trefs/spruce/journal-pending/"), "{mode}: no pin is left");
        // the id still names the step
        assert_eq!(recorded(repo.journal_accept("s/1", step("S", "other text", None)).unwrap()).seq, 1);
        assert_eq!(ids(&repo, "S").len(), 2);
        assert_eq!(restored(&w, &repo, "S", 1), "at the step\n", "{mode}");
    }
}

#[test]
fn sha256_repositories_too() {
    for mode in ["normal", "local", "ja"] {
        let w = World::with(mode, &["--object-format=sha256"]);
        let repo = w.open();
        std::fs::write(w.app.join("a.txt"), "at the step\n").unwrap();
        failing("ref=enospc", || queued(repo.journal_accept("1", step("S", "one", Some(&w.app))).unwrap()));
        std::fs::write(w.app.join("a.txt"), "later\n").unwrap();
        assert_eq!(w.open().journal_replay().published, 1, "{mode}");
        assert_eq!(restored(&w, &repo, "S", 1), "at the step\n", "{mode}");
    }
}

#[test]
fn the_next_step_of_the_session_takes_the_waiting_ones_along() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        failing("ref=enospc", || {
            for id in ["1", "2", "3"] {
                queued(repo.journal_accept(id, step("S", id, Some(&w.app))).unwrap());
            }
            queued(repo.journal_accept("x", step("T", "x", None)).unwrap());
        });
        let ev = recorded(repo.journal_accept("4", step("S", "4", Some(&w.app))).unwrap());
        assert_eq!((ev.seq, ids(&repo, "S")), (4, ["1", "2", "3", "4"].map(String::from).to_vec()), "{mode}");
        // one tree, one snapshot
        let evs = repo.journal("S").unwrap();
        assert!(evs.iter().all(|e| e.snapshot == evs[0].snapshot && e.changed == (e.seq == 1 && e.changed)));
        assert_eq!(totals(&repo), (1, 0), "{mode}: the other session waits for a replay");
    }
}

#[test]
fn a_step_that_only_the_queue_cannot_take_is_recorded() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        let ev =
            failing("queue=enospc", || recorded(repo.journal_accept("1", step("S", "one", Some(&w.app))).unwrap()));
        assert_eq!((ev.seq, totals(&repo)), (1, (0, 0)), "{mode}");
        // but never before those that wait
        failing("publish=enospc", || queued(repo.journal_accept("2", step("S", "two", None)).unwrap()));
        failing(FULL, || skipped(repo.journal_accept("3", step("S", "three", None)).unwrap()));
        assert_eq!((repo.journal_replay().published, totals(&repo)), (1, (0, 1)));
        assert_eq!(ids(&repo, "S"), ["1", "2"], "{mode}");
    }
}

#[test]
fn journal_record_returns_only_events_of_the_journal() {
    let w = World::new("normal");
    let repo = w.open();
    let e = failing("publish=enospc", || repo.journal_record(step("S", "one", None)).unwrap_err());
    assert_eq!((e.slug.as_str(), e.data["reason"].as_str()), ("journal_queued", Some("no space left on the disk")));
    let e = failing(FULL, || repo.journal_record(step("S", "two", None)).unwrap_err());
    assert_eq!(e.slug, "journal_skipped");
    let ev = repo.journal_record(step("S", "three", None)).unwrap();
    assert_eq!((ev.seq, ev.summary.as_str()), (2, "three"));
}

#[test]
fn input_and_configuration_errors_stay_errors() {
    let w = World::new("normal");
    let repo = w.open();
    let slug = |id: &str, s: Step| repo.journal_accept(id, s).unwrap_err().slug.clone();
    assert_eq!(slug("1", step("", "x", None)), "no_session");
    assert_eq!(slug("1", Step { kind: String::new(), ..step("S", "x", None) }), "no_kind");
    assert_eq!(slug("1", Step { data: json!([1]), ..step("S", "x", None) }), "bad_data");
    assert_eq!(slug("1", Step { tree: Some("nope".into()), ..step("S", "x", None) }), "unknown_tree");
    assert_eq!(slug("", step("S", "x", None)), "bad_step_id");
    assert_eq!(slug("a b", step("S", "x", None)), "bad_step_id");
    assert_eq!(slug("1", step("S", "x", Some(&w.root))), "not_a_worktree");
    w.set("nowhere", "");
    std::fs::write(w.app.join(".git/spruce/config.toml"), "[journal]\nmode = \"cloud\"\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(40));
    let repo = w.open();
    assert_eq!(repo.journal_accept("1", step("S", "x", None)).unwrap_err().slug, "journal_mode");
    // nothing of it is kept or counted
    assert_eq!(totals(&repo), (0, 0));
}

// ---- processes that are stopped ----

#[test]
fn stopped_at_every_point() {
    for mode in MODES {
        // (where it ends, whether that step is in the queue or in the journal)
        for (point, kept) in [
            ("queue", false),
            ("stored", false),
            ("accepted", true),
            ("publish", true),
            ("ref", true),
            ("published", true),
        ] {
            let w = World::new(mode);
            let repo = w.open();
            recorded(repo.journal_accept("0", step("S", "0", Some(&w.app))).unwrap());
            std::fs::write(w.app.join("a.txt"), "at the step\n").unwrap();
            let args = format!("accept {} S 1 2", w.app.display());
            let code = spawn(&args, &format!("{point}=exit")).wait().unwrap().code();
            assert_eq!(code, Some(86), "{mode} {point}");
            std::fs::write(w.app.join("a.txt"), "later\n").unwrap();
            assert_eq!(totals(&repo).0, kept as usize, "{mode} {point}");
            // a new process, and once more: nothing comes twice
            let repo = w.open();
            repo.journal_replay();
            repo.journal_replay();
            let want: &[&str] = if kept { &["0", "1"] } else { &["0"] };
            assert_eq!(ids(&repo, "S"), want, "{mode} {point}");
            // the caller, which heard of nothing, hands both over again
            let one = recorded(repo.journal_accept("1", step("S", "1", None)).unwrap());
            let two = recorded(repo.journal_accept("2", step("S", "2", None)).unwrap());
            assert_eq!((one.seq, two.seq, ids(&repo, "S").len()), (2, 3, 3), "{mode} {point}");
            assert_eq!(totals(&repo), (0, 0), "{mode} {point}");
            if kept {
                assert_eq!(restored(&w, &repo, "S", 2), "at the step\n", "{mode} {point}");
            }
        }
    }
}

#[test]
fn a_replay_that_is_stopped_goes_on() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        failing("publish=enospc", || {
            for id in ["1", "2", "3"] {
                queued(repo.journal_accept(id, step("S", "same", None)).unwrap());
            }
        });
        // each of these ends right after it published one step, whose file the next one deletes
        for left in [3, 3, 2] {
            assert_eq!(totals(&repo).0, left, "{mode}");
            assert_eq!(
                spawn(&format!("replay {}", w.app.display()), "published=exit").wait().unwrap().code(),
                Some(86)
            );
        }
        assert_eq!(totals(&repo).0, 1, "{mode}: published, and its file is still there");
        repo.journal_replay();
        assert_eq!((totals(&repo).0, ids(&repo, "S")), (0, ["1", "2", "3"].map(String::from).to_vec()), "{mode}");
    }
}

#[test]
fn two_processes_write_and_replay_one_session() {
    const EACH: usize = 12;
    for mode in MODES {
        let w = World::new(mode);
        let run = |who: &str| spawn(&format!("race {} S {who} {EACH}", w.app.display()), "");
        let (mut a, mut b) = (run("a"), run("b"));
        assert!(a.wait().unwrap().success() && b.wait().unwrap().success(), "{mode}");
        let repo = w.open();
        repo.journal_replay();
        assert_eq!(totals(&repo), (0, 0), "{mode}");
        let all = ids(&repo, "S");
        // the shared ones once, the others, with the same contents, each for itself
        let mut sorted = all.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!((all.len(), sorted.len()), (3 * EACH, 3 * EACH), "{mode}: {all:?}");
        // every process finds its steps in the order it made them
        for who in ["a", "b", "both"] {
            let mine: Vec<&String> = all.iter().filter(|i| i.starts_with(&format!("{who}-"))).collect();
            let want: Vec<String> = (0..EACH).map(|n| format!("{who}-{n}")).collect();
            assert_eq!(mine, want.iter().collect::<Vec<_>>(), "{mode}");
        }
    }
}

// ---- losses ----

#[test]
fn losses_are_counted_without_their_contents() {
    for (mode, source) in [("normal", "normal"), ("local", "local"), ("ja", "remote-")] {
        let w = World::new(mode);
        let repo = w.open();
        let at = |n: usize| format!("2026-03-01T00:{:02}:{:02}Z", n / 60, n % 60);
        let lose = |repo: &Repo, n: usize| {
            let s = Step { time: Some(at(n)), ..step("S", "PAYLOAD-TEXT", None) };
            skipped(repo.journal_accept(&format!("l{n}"), s).unwrap())
        };
        // the disk is full from the first step on, but for the reserve
        failing(FULL, || {
            for n in 0..100 {
                let u = lose(&repo, n);
                assert!(u.noted && u.source.starts_with(source) && u.reason == "no space left on the disk", "{u:?}");
            }
            // tried again, it is the same loss
            lose(&repo, 3);
        });
        let size = |w: &World| std::fs::read(w.app.join(".git/spruce/journal-spool/reserve")).map_or(0, |b| b.len());
        let before = size(&w);
        // a restart
        let repo = w.open();
        let all = repo.journal_unrecorded();
        let c = all.iter().find(|c| c.source.starts_with(source) && c.active).unwrap();
        assert_eq!((c.pending, c.skipped), (0, 100), "{mode}");
        assert_eq!((c.skipped_from.as_deref(), c.skipped_to.as_deref()), (Some(&*at(0)), Some(&*at(99))));
        assert_eq!(c.losses.len(), 64, "the rest is only counted");
        let l = &c.losses[7];
        assert_eq!((l.id.as_str(), l.session.as_str(), l.kind.as_str()), ("l7", "S", "tool"));
        assert_eq!((l.time.as_str(), l.reason.as_str()), (at(7).as_str(), "no space left on the disk"));
        assert!(!contains(&w.everything(), "PAYLOAD-TEXT"), "{mode}");
        // given again when there is room, a step is no loss any more, and the note stays
        recorded(repo.journal_accept("l3", step("S", "again", None)).unwrap());
        let all = repo.journal_unrecorded();
        let c = all.iter().find(|c| c.source.starts_with(source) && c.active).unwrap();
        assert_eq!((c.skipped, c.losses.len(), c.losses[3].recovered), (99, 64, true), "{mode}");
        assert_eq!(size(&w), before, "the reserve never grows");
        // a replay takes nothing from it
        repo.journal_replay();
        assert_eq!(totals(&repo).1, 99);
    }
}

#[test]
fn without_a_reserve_there_is_a_warning() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        let u = failing(&format!("{FULL};reserve-create=enospc"), || {
            skipped(repo.journal_accept("1", step("S", "PAYLOAD-TEXT", Some(&w.app))).unwrap())
        });
        assert!(!u.noted, "{u:?}");
        let warned = repo.take_journal_warnings();
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned[0].contains("was skipped") && warned[0].contains("no room to note it"), "{warned:?}");
        assert!(!warned[0].contains("PAYLOAD"), "{warned:?}");
        // and it goes on when there is room
        recorded(repo.journal_accept("2", step("S", "two", None)).unwrap());
        assert_eq!((totals(&repo), ids(&repo, "S")), ((0, 0), vec!["2".to_string()]), "{mode}");
    }
}

#[test]
fn a_step_that_cannot_reach_the_disk_itself_is_not_called_safe() {
    let w = World::new("normal");
    let repo = w.open();
    let u =
        failing("publish=enospc;sync=enospc", || skipped(repo.journal_accept("1", step("S", "one", None)).unwrap()));
    assert!(u.noted);
    assert_eq!(totals(&repo), (0, 1));
    failing("snapshot=enospc", || skipped(repo.journal_accept("2", step("S", "two", Some(&w.app))).unwrap()));
    assert_eq!(totals(&repo), (0, 2));
}

#[test]
#[cfg(unix)]
fn a_folder_that_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("normal");
    let repo = w.open();
    recorded(repo.journal_accept("1", step("S", "one", None)).unwrap());
    let refs = w.app.join(".git/refs/spruce/journal");
    let set = |mode| std::fs::set_permissions(&refs, std::fs::Permissions::from_mode(mode)).unwrap();
    set(0o500);
    if std::fs::write(refs.join("probe"), "").is_ok() {
        set(0o700);
        return; // root may write anywhere
    }
    let done = repo.journal_accept("2", step("S", "two", None)).unwrap();
    set(0o700);
    queued(done);
    assert_eq!((repo.journal_replay().published, ids(&repo, "S").len()), (1, 2));
}

#[test]
fn a_damaged_step_does_not_hold_up_the_others() {
    let w = World::new("local");
    let repo = w.open();
    failing("publish=enospc", || {
        queued(repo.journal_accept("1", step("S", "one", None)).unwrap());
        queued(repo.journal_accept("2", step("S", "two", None)).unwrap());
    });
    let mut all: Vec<PathBuf> =
        std::fs::read_dir(w.spool().join("pending")).unwrap().flatten().map(|e| e.path()).collect();
    all.sort();
    let bytes = std::fs::read(&all[0]).unwrap();
    std::fs::write(&all[0], &bytes[..bytes.len() - 9]).unwrap();
    let done = repo.journal_replay();
    assert_eq!((done.published, done.dropped, totals(&repo)), (1, 1, (0, 1)));
    assert_eq!(ids(&repo, "S"), ["2"]);
}

// ---- sources ----

#[test]
fn a_waiting_step_stays_with_its_source() {
    for from in MODES {
        let w = World::new(from);
        let repo = w.open();
        let source = journal_store::active_id(&repo).unwrap();
        std::fs::write(w.app.join("a.txt"), "at the step\n").unwrap();
        failing("publish=enospc", || queued(repo.journal_accept("1", step("S", "QUEUED-TEXT", Some(&w.app))).unwrap()));
        for to in MODES.iter().filter(|m| **m != from) {
            w.set(to, "");
            let repo = w.open();
            // it belongs there although nothing of it is in a journal yet
            let e = repo.journal_accept("2", step("S", "two", None)).unwrap_err();
            assert_eq!(e.slug, "session_source", "{from} -> {to}");
            let all = repo.journal_unrecorded();
            assert_eq!((of(&all, &source).pending, totals(&repo)), (1, (1, 0)), "{from} -> {to}");
            let sources = repo.journal_sources();
            let s = sources.iter().find(|s| s.id == source).unwrap();
            assert_eq!((s.pending_steps, s.skipped_steps, s.sessions, s.active), (1, 0, 0, false));
        }
        // the last of the other modes is on, and gets a step of its own that waits
        let repo = w.open();
        let other = journal_store::active_id(&repo).unwrap();
        failing("publish=enospc", || queued(repo.journal_accept("1", step("T", "other", None)).unwrap()));
        assert_eq!(repo.journal_replay().published, 2, "{from}");
        assert_eq!(repo.journal_source("S").unwrap(), source);
        assert_eq!(repo.journal_source("T").unwrap(), other);
        assert_eq!(restored(&w, &repo, "S", 1), "at the step\n", "{from}");
        // no other place has anything of it, and nothing was sent by itself
        for j in ["ja", "jb"] {
            let d = w.root.join(j);
            assert!(git_out(&d, &["cat-file", "--batch-all-objects", "--batch"]).stdout.is_empty(), "{from}: {j}");
        }
        if from != "normal" {
            let mut project = git_out(&w.app, &["cat-file", "--batch-all-objects", "--batch"]).stdout;
            project.extend(git_out(&w.app, &["for-each-ref"]).stdout);
            assert!(!contains(&project, "QUEUED-TEXT"), "{from}");
        }
    }
}

#[test]
fn nothing_of_the_queue_is_published() {
    for (mode, dest) in [("normal", "origin"), ("ja", "ja"), ("jb", "jb")] {
        let w = World::new(mode);
        git(&w.root, &["init", "-q", "--bare", "origin"]);
        git(&w.app, &["remote", "add", "origin", w.root.join("origin").to_str().unwrap()]);
        w.set(mode, "push = \"all\"");
        let repo = w.open();
        recorded(repo.journal_accept("1", step("S", "one", Some(&w.app))).unwrap());
        failing(FULL, || skipped(repo.journal_accept("lost", step("S", "lost", None)).unwrap()));
        std::fs::write(w.app.join("a.txt"), "WAITING-CONTENT\n").unwrap();
        failing("publish=enospc", || {
            queued(repo.journal_accept("2", step("S", "WAITING-TEXT", Some(&w.app))).unwrap());
            queued(repo.journal_accept("3", step("T", "only waiting", None)).unwrap());
        });
        let sent = repo.journal_push();
        assert_eq!(sent["error"], Value::Null, "{mode}: {sent}");
        let there = |what: &str| {
            let d = w.root.join(dest);
            let mut all = git_out(&d, &["cat-file", "--batch-all-objects", "--batch"]).stdout;
            all.extend(git_out(&d, &["for-each-ref"]).stdout);
            all.extend(files(&d));
            contains(&all, what)
        };
        assert!(there("refs/spruce/journal/S"), "{mode}");
        for internal in ["WAITING", "journal-pending", "only waiting", "spool", "reserve", "refs/spruce/journal/T"] {
            assert!(!there(internal), "{mode}: {internal}");
        }
        // published by a replay, and sent by the next push, not before
        assert_eq!(repo.journal_replay().published, 2);
        assert!(!there("WAITING-TEXT"), "{mode}: a replay sends nothing");
        repo.journal_push();
        assert!(there("WAITING-TEXT") && there("refs/spruce/journal/T") && !there("journal-pending"), "{mode}");
    }
}

// ---- prune ----

fn prune(repo: &Repo) -> spruce_vcs_core::Result<spruce_vcs_core::Out> {
    journal_prune::prune_cmd(repo, Some("0s".into()), false, false)
}

#[test]
fn a_prune_leaves_what_waits_and_a_replay_publishes_it() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        recorded(repo.journal_accept("1", step("S", "one", Some(&w.app))).unwrap());
        recorded(repo.journal_accept("1", step("GONE", "PRUNED-TEXT", None)).unwrap());
        failing("publish=enospc", || {
            std::fs::write(w.app.join("a.txt"), "at the step\n").unwrap();
            queued(repo.journal_accept("2", step("S", "two", Some(&w.app))).unwrap());
            // of a session with nothing in the journal
            queued(repo.journal_accept("1", step("T", "only waits", None)).unwrap());
        });
        // and one whose process was stopped while it wrote it: nobody was told that it is kept
        let args = format!("accept-plain {} S HALF-WRITTEN", w.app.display());
        assert_eq!(spawn(&args, "stored=exit").wait().unwrap().code(), Some(86));
        assert!(contains(&files(&w.app.join(".git/spruce")), "HALF-WRITTEN"));
        let out = prune(&repo).unwrap_or_else(|e| panic!("{mode}: {e:?}"));
        let named = |key: &str| -> Vec<(String, String)> {
            let of = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
            out.data[key].as_array().unwrap().iter().map(|v| (of(v, "session"), of(v, "kind"))).collect()
        };
        assert_eq!(named("pruned"), [("GONE".to_string(), String::new())], "{mode}: {}", out.data);
        let pending = |s: &str| (s.to_string(), "pending".to_string());
        assert_eq!(named("kept"), [pending("S"), pending("T")], "{mode}: {}", out.data);
        assert_eq!(totals(&repo), (2, 0), "{mode}: nothing is taken from the queue");
        let queue = files(&w.app.join(".git/spruce"));
        for text in ["PRUNED-TEXT", "HALF-WRITTEN"] {
            assert!(!contains(&queue, text), "{mode} {text}");
        }
        assert_eq!(w.open().journal_replay().published, 2, "{mode}");
        let repo = w.open();
        assert_eq!((ids(&repo, "S"), ids(&repo, "T")), (vec!["1".into(), "2".into()], vec!["1".into()]), "{mode}");
        // the contents of its snapshot were not swept away
        std::fs::write(w.app.join("a.txt"), "later\n").unwrap();
        assert_eq!(restored(&w, &repo, "S", 2), "at the step\n", "{mode}");
        // with nothing left to wait, the next prune takes them
        assert_eq!(prune(&repo).unwrap().data["pruned"].as_array().unwrap().len(), 2, "{mode}");
    }
}

#[test]
fn a_prune_and_a_replay_at_once() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        recorded(repo.journal_accept("1", step("S", "one", None)).unwrap());
        failing("publish=enospc", || queued(repo.journal_accept("2", step("S", "two", None)).unwrap()));
        // a replay has read the step and is about to publish it
        let go = w.root.join("go");
        let at = w.root.join("go.at");
        let mut late = spawn(&format!("replay {}", w.app.display()), &format!("publish=wait:{}", go.display()));
        wait_for(&at);
        // the step waits: the session is not touched, and the prune need not wait for anyone
        let out = prune(&w.open()).unwrap();
        assert_eq!(out.data["kept"][0]["kind"], "pending", "{mode}: {}", out.data);
        std::fs::write(&go, "").unwrap();
        assert!(late.wait().unwrap().success());
        assert_eq!(ids(&repo, "S"), ["1", "2"], "{mode}");
        prune(&w.open()).unwrap();
        w.open().journal_replay();
        assert!(w.open().journal_sessions().unwrap().is_empty(), "{mode}");
    }
}

#[test]
fn a_step_that_comes_while_a_prune_decides_keeps_the_session() {
    for mode in MODES {
        // published, or only accepted
        for faults in ["", "publish=enospc"] {
            let w = World::new(mode);
            let repo = w.open();
            recorded(repo.journal_accept("1", step("S", "one", None)).unwrap());
            let go = w.root.join("go");
            let pruned = std::thread::scope(|s| {
                let (app, go) = (&w.app, &go);
                let t = s.spawn(move || {
                    // it has judged the session, and is about to write down what stays of it
                    failing(&format!("summary=wait:{}", go.display()), || {
                        prune(&open_at(app)).map(|_| ()).map_err(|e| e.slug.clone())
                    })
                });
                wait_for(&w.root.join("go.at"));
                failing(faults, || {
                    let _ = repo.journal_accept("2", step("S", "two", None)).unwrap();
                });
                std::fs::write(go, "").unwrap();
                t.join().unwrap()
            });
            assert_eq!(pruned, Err("locked".to_string()), "{mode} {faults}");
            w.open().journal_replay();
            assert_eq!(ids(&w.open(), "S"), ["1", "2"], "{mode} {faults}");
        }
    }
}

#[test]
fn a_prune_that_was_stopped_is_not_undone_by_a_replay() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        let source = journal_store::active_id(&repo).unwrap();
        failing("publish=enospc", || queued(repo.journal_accept("1", step("S", "old", None)).unwrap()));
        // the note a prune makes first; it was killed when the journal was gone and the queue not yet
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(w.app.join(format!(".git/spruce/prune-unfinished-{source}")), "S\n").unwrap();
        assert_eq!(repo.journal_replay().published, 0, "{mode}");
        assert_eq!(totals(&repo).0, 0, "{mode}");
        // a step made after that begins the session anew
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(recorded(repo.journal_accept("2", step("S", "new", None)).unwrap()).seq, 1, "{mode}");
    }
}

#[test]
fn late_steps_of_a_pruned_session_do_not_wait() {
    let w = World::new("normal");
    let repo = w.open();
    recorded(repo.journal_accept("1", step("S", "one", None)).unwrap());
    let late = w.open().completing();
    failing("publish=enospc", || queued(late.journal_accept("2", step("S", "late", None)).unwrap()));
    // the journal goes in some other way
    git(&w.app, &["update-ref", "-d", "refs/spruce/journal/S"]);
    repo.journal_replay();
    assert_eq!((totals(&repo), repo.journal_sessions().unwrap()), ((0, 0), vec![]));
    let e = late.journal_accept("3", step("S", "later", None)).unwrap_err();
    assert_eq!(e.slug, "unknown_session");
}

// ---- secrets and limits ----

/// Looks like a token, and is none.
fn secret() -> String {
    format!("gh{}_{}", 'p', "Zt8Qw2".repeat(6))
}

#[test]
fn secrets_and_long_outputs_never_reach_the_queue() {
    for mode in MODES {
        let w = World::new(mode);
        w.set(mode, "max_output_bytes = 100\nredact_patterns = [\"HOUSE-[0-9]+\"]");
        let repo = w.open();
        let (token, long) = (secret(), format!("{}LONG-TAIL", "x".repeat(300)));
        let rec = || {
            let data = json!({ "output": long, "key": format!("token {token}"), "own": "HOUSE-4711" });
            let mut r = Rec::new("tool", &format!("ran with {token}"), data);
            r.attach = vec![("log.txt".into(), format!("log {token} HOUSE-4711").into_bytes())];
            r
        };
        let clean = |when: &str| {
            let all = w.everything();
            for bad in [token.as_str(), "LONG-TAIL", "HOUSE-4711"] {
                assert!(!contains(&all, bad), "{mode}, {when}: {bad}");
            }
        };
        failing("publish=enospc", || {
            queued(journal::append_step(&repo, StepId::Own("1"), "S", "a", rec(), None).unwrap());
        });
        clean("while it waits");
        assert!(contains(&files(&w.spool().join("pending")), "[REDACTED]"));
        // a lost one, with secrets where only names should be; and what is said of it
        let mut r = rec();
        r.kind = format!("kind {token}");
        failing(FULL, || {
            skipped(journal::append_step(&repo, StepId::Own("2"), &token, "a", r, None).unwrap());
        });
        clean("in the reserve");
        let said = format!("{:?} {:?}", repo.take_journal_warnings(), repo.journal_unrecorded());
        assert!(!said.contains(&token) && said.contains("[REDACTED]"), "{said}");
        let e = repo.journal_accept(&token, step("S", "x", None)).unwrap_err();
        assert!(e.slug == "bad_step_id" && !format!("{e:?}").contains(&token), "{e:?}");
        // where the process ends, in the middle of it
        repo.journal_replay();
        clean("after the replay");
        let out = repo.journal("S").unwrap()[0].data["output"].as_str().unwrap().to_string();
        assert!(out.ends_with("[truncated 209 bytes]"), "cut once: {out}");
    }
}

#[test]
fn stricter_masks_and_limits_hold_for_what_waits() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        let mut r = Rec::new("tool", "PROJECT-X", json!({ "output": "y".repeat(500), "text": "about PROJECT-X" }));
        r.attach = vec![("log.txt".into(), b"log of PROJECT-X".to_vec())];
        failing("publish=enospc", || {
            queued(journal::append_step(&repo, StepId::Own("1"), "S", "a", r, None).unwrap());
        });
        w.set(mode, "max_output_bytes = 50\nredact_patterns = [\"PROJECT-[X]\"]");
        let repo = w.open();
        assert_eq!(repo.journal_replay().published, 1, "{mode}");
        let e = &repo.journal("S").unwrap()[0];
        assert_eq!((e.summary.as_str(), e.data["text"].as_str()), ("[REDACTED]", Some("about [REDACTED]")), "{mode}");
        assert!(e.data["output"].as_str().unwrap().len() < 100, "{mode}");
        let all = w.everything();
        assert!(!contains(&all, "PROJECT-X"), "{mode}");
    }
}

#[test]
fn safe_mode_refuses_and_nothing_waits() {
    for mode in MODES {
        let w = World::new(mode);
        w.set(mode, "safe = true");
        let repo = w.open();
        assert!(repo.is_safe());
        let token = secret();
        let refused = |o: spruce_vcs_core::Result<StepOutcome>| {
            let e = o.unwrap_err();
            assert!(spruce_vcs_core::safe::is_refusal(&e), "{mode}: {e:?}");
            assert!(!format!("{e:?}").contains(&token), "{mode}: {e:?}");
        };
        // whatever the disk does
        for faults in ["", "publish=enospc", FULL] {
            failing(faults, || {
                refused(repo.journal_accept("1", step("S", &format!("with {token}"), None)));
                refused(repo.journal_accept("2", step(&token, "x", None)));
                let mut r = Rec::new("tool", "x", json!({}));
                r.attach = vec![("log.txt".into(), token.clone().into_bytes())];
                refused(journal::append_step(&repo, StepId::Own("3"), "S", "a", r, None));
                // in the worktree
                std::fs::write(w.app.join("key.txt"), format!("{token}\n")).unwrap();
                refused(repo.journal_accept("4", step("S", "x", Some(&w.app))));
                std::fs::remove_file(w.app.join("key.txt")).unwrap();
            });
        }
        assert_eq!(totals(&repo), (0, 0), "{mode}: a refusal is no loss of the disk");
        assert!(!contains(&w.everything(), &token), "{mode}");
        // what is allowed waits and comes, snapshot and all
        std::fs::write(w.app.join("a.txt"), "at the step\n").unwrap();
        failing("publish=enospc", || queued(repo.journal_accept("5", step("S", "fine", Some(&w.app))).unwrap()));
        std::fs::write(w.app.join("a.txt"), "later\n").unwrap();
        assert_eq!(w.open().journal_replay().published, 1, "{mode}");
        assert_eq!(restored(&w, &w.open(), "S", 1), "at the step\n", "{mode}");
        let left = std::fs::read_dir(w.app.join(".git/spruce")).unwrap().flatten();
        let held: Vec<_> = left.filter(|e| e.file_name().to_string_lossy().starts_with("quarantine-")).collect();
        assert!(held.is_empty(), "{mode}: {held:?}");
    }
}

#[test]
fn safe_mode_turned_on_refuses_what_waits_for_good() {
    for mode in MODES {
        let w = World::new(mode);
        w.set(mode, "redact = false");
        let repo = w.open();
        let token = secret();
        // (without safe mode and masks, the secret is what the person chose to keep)
        failing("publish=enospc", || {
            queued(repo.journal_accept("text", step("S", &format!("with {token}"), None)).unwrap());
            queued(repo.journal_accept("fine", step("S", "fine", None)).unwrap());
            std::fs::write(w.app.join("key.txt"), format!("{token}\n")).unwrap();
            queued(repo.journal_accept("file", step("S", "file", Some(&w.app))).unwrap());
            std::fs::remove_file(w.app.join("key.txt")).unwrap();
        });
        assert!(contains(&files(&w.spool()), &token));
        w.set(mode, "redact = false\nsafe = true");
        let repo = w.open();
        let audit = repo.safe_check(true).unwrap();
        assert!(!audit.report.findings.is_empty(), "{mode}: `safe check` sees what waits");
        let done = repo.journal_replay();
        assert_eq!((done.published, done.dropped, done.pending), (1, 2, 0), "{mode}");
        assert_eq!((ids(&repo, "S"), totals(&repo)), (vec!["fine".to_string()], (0, 2)), "{mode}");
        let all = repo.journal_unrecorded();
        let c = all.iter().find(|c| c.active).unwrap();
        assert!(c.losses.iter().all(|l| l.reason == "refused by the protection rules" && l.time == TIME), "{c:?}");
        assert!(!contains(&files(&w.app.join(".git/spruce/journal-spool")), &token), "{mode}");
        assert!(!format!("{c:?} {:?}", repo.take_journal_warnings()).contains(&token));
        // no way back: with the old rules again there is nothing left to publish
        w.set(mode, "redact = false");
        assert_eq!(w.open().journal_replay().published, 0, "{mode}");
        for r in w.open().journal("S").unwrap() {
            assert!(!r.summary.contains(&token));
        }
    }
}

/// The first stored step of the queue: the line of JSON in its file.
fn stored(w: &World) -> Value {
    let f = std::fs::read_dir(w.spool().join("pending")).unwrap().flatten().next().unwrap();
    let bytes = std::fs::read(f.path()).unwrap();
    serde_json::from_slice(bytes.split(|&b| b == b'\n').nth(1).unwrap()).unwrap()
}

#[test]
fn safe_mode_turned_on_looks_at_a_snapshot_that_did_not_change() {
    // a secret in a file; a name that safe mode forbids
    for (name, text) in [("key.txt", format!("{}\n", secret())), ("data.zip", "not really\n".to_string())] {
        for mode in MODES {
            let w = World::new(mode);
            let repo = w.open();
            std::fs::write(w.app.join(name), &text).unwrap();
            recorded(repo.journal_accept("1", step("S", "one", Some(&w.app))).unwrap());
            failing("publish=enospc", || {
                queued(repo.journal_accept("2", step("S", "two", Some(&w.app))).unwrap());
            });
            let shot = &stored(&w)["shot"];
            assert!(shot["tree"].is_string() && shot["commit"].is_null(), "{mode}: the tree of the step before");
            w.set(mode, "safe = true");
            let repo = w.open();
            let done = repo.journal_replay();
            assert_eq!((done.published, done.dropped, done.pending), (0, 1, 0), "{mode} {name}");
            assert_eq!((ids(&repo, "S"), totals(&repo)), (vec!["1".to_string()], (0, 1)), "{mode} {name}");
            // and with the old rules it does not come back
            w.set(mode, "");
            assert_eq!(w.open().journal_replay().published, 0, "{mode} {name}");
        }
    }
}

#[test]
fn an_allowed_snapshot_that_did_not_change_is_published_in_safe_mode() {
    for mode in MODES {
        let w = World::new(mode);
        let repo = w.open();
        std::fs::create_dir(w.app.join("d")).unwrap();
        std::fs::write(w.app.join("d/new.txt"), "only in the journal\n").unwrap();
        let first = recorded(repo.journal_accept("1", step("S", "one", Some(&w.app))).unwrap());
        failing("publish=enospc", || queued(repo.journal_accept("2", step("S", "two", Some(&w.app))).unwrap()));
        w.set(mode, "safe = true");
        let repo = w.open();
        assert_eq!(repo.journal_replay().published, 1, "{mode}");
        let e = &repo.journal("S").unwrap()[1];
        assert_eq!((&e.snapshot, e.changed), (&first.snapshot, false), "{mode}");
        assert!(repo.safe_check(true).unwrap().report.findings.is_empty(), "{mode}");
    }
}

#[test]
fn safe_mode_refuses_what_a_newer_mask_or_limit_would_hide() {
    let token = secret();
    let tail = format!("{} {token}", "x".repeat(300));
    // (what, summary, data, attachment, the stricter rules beside safe mode; masks are on by default)
    let none = json!({});
    let cases = [
        ("masked", "x", json!({ "output": token }), "", ""),
        ("summary", token.as_str(), none.clone(), "", ""),
        ("attached", "x", none, token.as_str(), ""),
        ("cut", "x", json!({ "output": tail }), "", "redact = false\nmax_output_bytes = 50"),
        ("pattern", "x", json!({ "output": token }), "", "redact_patterns = [\"gh[a-z]_[A-Za-z0-9]+\"]"),
    ];
    for mode in MODES {
        for (what, summary, data, log, stricter) in &cases {
            let w = World::new(mode);
            w.set(mode, "redact = false");
            let mut rec = Rec::new("tool", summary, data.clone());
            rec.attach = vec![("log.txt".into(), log.as_bytes().to_vec())];
            failing("publish=enospc", || {
                queued(journal::append_step(&w.open(), StepId::Own("1"), "S", "a", rec, None).unwrap());
            });
            assert!(contains(&files(&w.spool()), &token), "{mode} {what}");
            w.set(mode, &format!("{stricter}\nsafe = true"));
            let repo = w.open();
            let done = repo.journal_replay();
            assert_eq!((done.published, done.dropped, done.pending), (0, 1, 0), "{mode} {what}");
            assert_eq!(totals(&repo), (0, 1), "{mode} {what}");
            assert!(!contains(&w.everything(), &token), "{mode} {what}");
            let said = format!("{:?} {:?}", repo.take_journal_warnings(), repo.journal_unrecorded());
            assert!(!said.contains(&token), "{mode} {what}: {said}");
        }
    }
}

#[test]
fn the_audit_looks_into_a_queue_that_has_no_journal_yet() {
    let token = secret();
    for mode in MODES {
        // in a waiting step, in the notes on lost ones, in what a stopped process left
        for place in ["pending", "reserve", "tmp"] {
            let w = World::new(mode);
            w.set(mode, "redact = false");
            let repo = w.open();
            let text = if place == "pending" { token.as_str() } else { "fine" };
            failing("publish=enospc", || queued(repo.journal_accept("1", step("S", text, None)).unwrap()));
            let made = [".git/spruce/journal-local/made", ".git/spruce/journal-local/sessions"];
            assert!(made.iter().all(|f| !w.app.join(f).exists()), "{mode}: no journal yet");
            if place != "pending" {
                assert!(repo.safe_check(true).unwrap().report.findings.is_empty(), "{mode}: clean so far");
            }
            match place {
                "reserve" => std::fs::write(w.spool().join("reserve"), format!("{token}\n")).unwrap(),
                "tmp" => {
                    let d = w.spool().join("tmp/step-1-0-abc");
                    std::fs::create_dir(&d).unwrap();
                    std::fs::write(d.join("step"), format!("spruce step 00\n{{\"summary\":\"{token}\"")).unwrap();
                }
                _ => {}
            }
            let audit = repo.safe_check(true).unwrap();
            let f = &audit.report.findings;
            assert!(!f.is_empty(), "{mode} {place}");
            assert!(mode != "local" || f.iter().all(|f| f.source.as_deref() == Some("local")), "{place}: {f:?}");
            assert!(!format!("{:?}", audit.report).contains(&token), "{mode} {place}");
        }
    }
}

#[test]
fn a_step_id_that_newer_rules_mask_is_written_as_its_hash() {
    let (id, token) = ("HOUSE-4711", secret());
    let stricter = "redact_patterns = [\"HOUSE-[0-9]+\"]";
    for mode in MODES {
        // published
        let w = World::new(mode);
        failing("publish=enospc", || queued(w.open().journal_accept(id, step("S", "fine", None)).unwrap()));
        w.set(mode, stricter);
        assert_eq!(w.open().journal_replay().published, 1, "{mode}");
        assert!(!contains(&w.everything(), id), "{mode}");
        // (the caller's id is still the step's)
        w.set(mode, "");
        recorded(w.open().journal_accept(id, step("S", "again", None)).unwrap());
        assert_eq!(ids(&w.open(), "S").len(), 1, "{mode}");
        // refused
        let w = World::new(mode);
        w.set(mode, "redact = false");
        failing("publish=enospc", || queued(w.open().journal_accept(id, step("S", &token, None)).unwrap()));
        w.set(mode, &format!("{stricter}\nsafe = true"));
        let repo = w.open();
        assert_eq!((repo.journal_replay().dropped, totals(&repo)), (1, (0, 1)), "{mode}");
        let all = w.everything();
        assert!(!contains(&all, id) && !contains(&all, &token), "{mode}");
    }
}

#[test]
#[cfg(unix)]
fn the_queue_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("normal");
    let repo = w.open();
    failing("publish=enospc", || queued(repo.journal_accept("1", step("S", "one", None)).unwrap()));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o077;
    let spool = w.spool();
    assert_eq!((mode(&spool), mode(&spool.join("pending")), mode(&spool.join("reserve"))), (0, 0, 0));
    for f in std::fs::read_dir(spool.join("pending")).unwrap().flatten() {
        assert_eq!(mode(&f.path()), 0);
    }
}

//! `spruce journal prune` says it succeeded only when nothing of the pruned sessions is on disk, and nothing brings them
//! back afterwards.

#![cfg(unix)]

mod common;
use common::*;
use std::os::unix::fs::PermissionsExt;

const EVENT: &str = "EVENT-MARK-1";
const FILE: &str = "FILE-MARK-2";
const TALK: &str = "TALK-MARK-3";

struct World {
    env: Env,
    app: PathBuf,
}

impl World {
    /// A project whose journals go where `mode` says.
    fn new(mode: &str) -> World {
        let env = Env::new();
        let app = env.root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("README.md"), "hi\n").unwrap();
        env.ok(&app, &["init", "--create-remote", env.root.join("origin.git").to_str().unwrap()]);
        env.git(&env.root, &["init", "-q", "--bare", "journal.git"]);
        let remote = match mode {
            "remote" => format!("remote = \"{}\"\npush = \"none\"\n", env.root.join("journal.git").display()),
            _ => String::new(),
        };
        std::fs::create_dir_all(app.join(".git/spruce")).unwrap();
        std::fs::write(app.join(".git/spruce/config.toml"), format!("[journal]\nmode = \"{mode}\"\n{remote}")).unwrap();
        World { env, app }
    }

    fn spruce(&self, args: &[&str]) -> (i32, Value) {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.app, &a);
        let out = c.env_remove("SPRUCE_SESSION").env_remove("CLAUDECODE").stdin(Stdio::null()).output().unwrap();
        (out.status.code().unwrap_or(-1), serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, v) = self.spruce(args);
        assert_eq!(code, 0, "spruce {args:?}: {v:#}");
        v
    }

    fn prune(&self) -> (i32, Value) {
        self.spruce(&["journal", "prune", "--older-than", "0s"])
    }

    /// A step with an event and a snapshot of a file that is nowhere else.
    fn record(&self, session: &str) {
        std::fs::write(self.app.join("scratch.txt"), format!("{FILE}\n")).unwrap();
        let data = json!({ "text": EVENT }).to_string();
        self.ok(&["journal", "record", "--type", "message", "--session", session, "--summary", "m", "--data", &data]);
        std::fs::remove_file(self.app.join("scratch.txt")).unwrap();
    }

    fn sessions(&self) -> usize {
        self.ok(&["journal", "sessions"])["sessions"].as_array().unwrap().len()
    }

    fn local(&self) -> PathBuf {
        self.app.join(".git/spruce/journal-local")
    }

    /// The files of the local store with `mark`.
    fn with(&self, mark: &str) -> Vec<PathBuf> {
        let mut all = vec![];
        files(&self.local(), &mut all);
        all.retain(|f| String::from_utf8_lossy(&std::fs::read(f).unwrap()).contains(mark));
        all
    }
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() { files(&e.path(), out) } else { out.push(e.path()) }
    }
}

/// Nothing in the folder `dir` can be deleted; `None` for root, whom permissions do not hold back.
fn hold(dir: &Path) -> Option<()> {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let probe = dir.join("probe");
    if std::fs::write(&probe, "").is_ok() {
        std::fs::remove_file(&probe).unwrap();
        eprintln!("skipped: runs as root");
        return None;
    }
    Some(())
}

fn free(dir: &Path) {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// The error of a prune names files that are there, and only such.
fn named(v: &Value) -> Vec<PathBuf> {
    assert_eq!(v["error"]["kind"], "prune_incomplete", "{v:#}");
    let left: Vec<PathBuf> =
        v["left"].as_array().unwrap().iter().map(|l| PathBuf::from(l["path"].as_str().unwrap())).collect();
    assert!(!left.is_empty() && left.iter().all(|p| p.exists()), "{v:#}");
    assert!(v["error"]["message"].as_str().unwrap().contains(left[0].to_str().unwrap()), "{v:#}");
    left
}

#[test]
fn a_session_that_cannot_be_deleted_is_no_success() {
    let w = World::new("local");
    w.record("s1");
    w.record("s2");
    assert_eq!((w.with(EVENT).len(), w.with(FILE).len()), (2, 1));
    if hold(&w.local().join("sessions/s1/00000001")).is_none() {
        return;
    }
    let (code, v) = w.prune();
    assert_eq!(code, 1, "{v:#}");
    let left = named(&v);
    assert_eq!(left, w.with(EVENT), "the error names what is left: {v:#}");
    assert_eq!(left.len(), 1, "everything else is gone: {v:#}");
    assert_eq!((w.with(FILE).len(), w.sessions()), (0, 0));

    // the next prune says so too as long as it is there, and then finishes, with no session to prune
    let (code, v) = w.prune();
    assert_eq!((code, named(&v)), (1, left.clone()), "{v:#}");
    free(left[0].parent().unwrap());
    let (code, v) = w.prune();
    assert_eq!((code, &v["pruned"]), (0, &json!([])), "{v:#}");
    assert_eq!(w.with(EVENT), Vec::<PathBuf>::new());
    assert_eq!(std::fs::read_dir(w.local().join("tmp")).unwrap().count(), 0);
}

#[test]
fn contents_that_cannot_be_deleted_are_no_success() {
    let w = World::new("local");
    w.record("s1");
    let content = w.with(FILE);
    let dir = content[0].parent().unwrap();
    if hold(dir).is_none() {
        return;
    }
    let (code, v) = w.prune();
    assert_eq!((code, named(&v)), (1, content.clone()), "{v:#}");
    assert_eq!((w.with(FILE), w.with(EVENT).len()), (content.clone(), 0));
    free(dir);
    assert_eq!(w.prune().0, 0);
    assert_eq!(w.with(FILE), Vec::<PathBuf>::new());
}

#[test]
fn objects_of_a_journal_database_that_cannot_be_deleted_are_no_success() {
    let w = World::new("remote");
    w.record("s1");
    let stores = w.app.join(".git/spruce/journal-remotes");
    let store = std::fs::read_dir(&stores).unwrap().next().unwrap().unwrap().path();
    let git = |args: &[&str]| w.env.git(&store, args);
    let event = git(&["rev-parse", "refs/spruce/journal/s1:event.json"]);
    let dir = store.join("objects").join(&event[..2]);
    let file = dir.join(&event[2..]);
    assert!(file.exists());
    if hold(&dir).is_none() {
        return;
    }
    let (code, v) = w.prune();
    assert_eq!(code, 1, "{v:#}");
    assert!(named(&v).contains(&file), "{v:#}");
    assert_eq!(w.sessions(), 0);
    free(&dir);
    let (code, v) = w.prune();
    assert_eq!((code, &v["pruned"]), (0, &json!([])), "{v:#}");
    assert!(!file.exists());
    assert_eq!(git(&["cat-file", "--batch-all-objects", "--batch-check"]), "");
}

#[test]
fn a_prune_clears_what_another_left_and_no_folder_in_use() {
    let w = World::new("local");
    w.record("s1");
    let tmp = w.local().join("tmp");
    // a process that is gone
    let mut child = Command::new("true").spawn().unwrap();
    let (gone, me) = (child.id(), std::process::id());
    child.wait().unwrap();
    let make = |name: String, old: bool| {
        let d = tmp.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("event.json"), EVENT).unwrap();
        if old {
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600);
            std::fs::File::open(&d).unwrap().set_modified(then).unwrap();
        }
        d
    };
    let killed = make(format!("pruned-{gone}-0-abcdef"), false);
    let view = make(format!("view-{gone}-0-abcdef"), true);
    let mine = [make(format!("view-{me}-0-abcdef"), false), make(format!("step-{me}-1-abcdef"), true)];
    let (code, v) = w.prune();
    assert_eq!(code, 0, "{v:#}");
    assert!(!killed.exists() && !view.exists());
    assert!(mine.iter().all(|d| d.join("event.json").exists()), "in use");
    // also when there is nothing to prune
    let killed = make(format!("pruned-{gone}-0-fedcba"), false);
    assert_eq!(w.prune().0, 0);
    assert!(!killed.exists() && mine.iter().all(|d| d.join("event.json").exists()));
}

/// The end of a turn leaves a `spruce agent flush` behind that reads the transcript some seconds later: after a prune it
/// finds no session, and must not make one of the whole transcript.
fn late_flush(mode: &str) {
    let w = World::new(mode);
    w.record("s1");
    let t = w.env.root.join("t.jsonl");
    let line = json!({ "type": "assistant", "timestamp": "2026-12-20T10:00:00Z",
                       "message": { "id": "m1", "model": "claude-x", "content": [{ "type": "text", "text": TALK }] } });
    std::fs::write(&t, format!("{line}\n")).unwrap();
    let flush = ["agent", "flush", "--session", "s1", "--transcript", t.to_str().unwrap()];
    assert_eq!(w.prune().0, 0);
    assert_eq!(w.sessions(), 0);
    assert_eq!(w.spruce(&flush).0, 0);
    assert_eq!(w.sessions(), 0, "{mode}: the pruned session is back");
    assert_eq!(w.with(TALK), Vec::<PathBuf>::new());
    // a session that is there gets the rest of its talk
    w.record("s1");
    assert_eq!(w.spruce(&flush).0, 0);
    let v = w.ok(&["journal", "list", "--session", "s1"]);
    assert!(v["events"].as_array().unwrap().iter().any(|e| e["summary"] == TALK), "{v:#}");
}

#[test]
fn a_late_flush_does_not_bring_a_pruned_session_back() {
    late_flush("local");
}

#[test]
fn a_late_flush_does_not_bring_a_pruned_session_back_in_the_other_modes() {
    late_flush("normal");
    late_flush("remote");
}

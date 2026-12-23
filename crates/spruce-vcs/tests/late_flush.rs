//! Several processes import the transcript of one session: the hooks, the `spruce agent flush` a finished turn leaves
//! behind, and `spruce journal resync`. Whatever their order, and also when one of them is killed, what the transcript
//! has gets into the journal once, and into no session that was pruned.
//!
//! The order is forced: a flush stands still where it reads its transcript (a named pipe the test has not written to
//! yet) or where it writes its first event (the test holds the store as a prune does).

#![cfg(unix)]

mod common;
use common::*;
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Child;
use std::time::{Duration, Instant};

const EARLY: &str = "The early prompt";
const REPLY: &str = "The reply";
/// A session of Codex, whose own history is read as a whole every time: 12 steps and 6 requests.
const ROLLOUT: &str = include_str!("fixtures/agent_parity/codex/history.jsonl");

fn rollout() -> String {
    ROLLOUT.replace("00000001-0000-4000-8000-000000000000", "s1")
}

struct World {
    env: Env,
    app: PathBuf,
}

/// Wait for something another process does; its order is given by what is waited for, not by the time.
fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "never happened: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn user(text: &str) -> String {
    json!({ "type": "user", "timestamp": "2026-12-20T09:00:00Z", "message": { "role": "user", "content": text } })
        .to_string()
        + "\n"
}

fn reply(text: &str) -> String {
    json!({ "type": "assistant", "timestamp": "2026-12-20T10:00:00Z",
            "message": { "content": [{ "type": "text", "text": text }] } })
    .to_string()
        + "\n"
}

/// A reply with nothing but its token count.
fn tokens(id: &str) -> String {
    json!({ "type": "assistant", "timestamp": "2026-12-20T10:00:00Z",
            "message": { "id": id, "model": "claude-x", "content": [], "usage": { "input_tokens": 1000 } } })
    .to_string()
        + "\n"
}

impl World {
    /// A project with journals in ordinary files, and a session with one step.
    fn new() -> World {
        World::with("local")
    }

    fn with(mode: &str) -> World {
        World::of(mode, "claude-code")
    }

    fn of(mode: &str, agent: &str) -> World {
        let env = Env::new();
        let app = env.root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("README.md"), "hi\n").unwrap();
        env.ok(&app, &["init", "--create-remote", env.root.join("origin.git").to_str().unwrap()]);
        std::fs::create_dir_all(app.join(".git/spruce")).unwrap();
        let remote = match mode {
            "remote" => format!("remote = \"{}\"\npush = \"none\"\n", env.root.join("journal.git").display()),
            _ => String::new(),
        };
        env.git(&env.root, &["init", "-q", "--bare", "journal.git"]);
        std::fs::write(app.join(".git/spruce/config.toml"), format!("[journal]\nmode = \"{mode}\"\n{remote}")).unwrap();
        let w = World { env, app };
        w.ok(&["journal", "record", "--type", "note", "--session", "s1", "--agent", agent, "--summary", "begin"]);
        w
    }

    fn ok(&self, args: &[&str]) -> Value {
        self.env.ok(&self.app, args)
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.env.root.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.app, args);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn flush(&self, transcript: &Path) -> Command {
        self.command(&["agent", "flush", "--session", "s1", "--transcript", transcript.to_str().unwrap()])
    }

    /// A flush that has begun and waits for its transcript: what is written to the pipe, once the pipe is closed.
    fn reading_flush(&self) -> (Child, File) {
        let pipe = self.env.root.join("pipe");
        assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        let flush = self.flush(&pipe).spawn().unwrap();
        // the pipe can be opened without waiting only when the other side has it open
        let open = || std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe).ok();
        (flush, until("the flush reads its transcript", open))
    }

    fn spruce_dir(&self) -> PathBuf {
        self.app.join(".git/spruce")
    }

    fn state(&self) -> Value {
        let text = std::fs::read_to_string(self.spruce_dir().join("journal-s1.json")).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// Nobody can write to the journal until the file is removed.
    fn hold_the_store(&self) -> PathBuf {
        let lock = self.spruce_dir().join("journal-local/prune.lock");
        std::fs::write(&lock, std::process::id().to_string()).unwrap();
        lock
    }

    /// How many steps say `text`.
    fn count(&self, text: &str) -> usize {
        let v = self.ok(&["journal", "list", "--session", "s1"]);
        v["events"].as_array().unwrap().iter().filter(|e| e["summary"] == text).count()
    }

    fn requests(&self) -> Value {
        self.ok(&["usage", "--session", "s1"])["total"]["requests"].clone()
    }
}

#[test]
fn a_resync_beside_a_running_flush_reads_the_whole_transcript() {
    let w = World::new();
    let t = w.file("t.jsonl", &reply("first"));
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!(w.state()["transcript_lines"], 1);
    // the prompt is before the place the session was read up to
    let whole = user(EARLY) + &reply("first") + &reply(REPLY);
    std::fs::write(&t, &whole).unwrap();

    let (mut flush, mut pipe) = w.reading_flush();
    let said = w.env.root.join("said");
    let out = w.env.root.join("out");
    let resync = ["--json", "journal", "resync", "--session", "s1", "--transcript", t.to_str().unwrap()];
    let mut resync =
        w.command(&resync).stdout(File::create(&out).unwrap()).stderr(File::create(&said).unwrap()).spawn().unwrap();
    // it has begun, and the flush is in its way (a spruce that says nothing has set the place back by then)
    until("the resync waits for the flush", || {
        let waits = std::fs::read_to_string(&said).unwrap().contains("waiting");
        (waits || w.state()["transcript_lines"] == 0).then_some(())
    });
    pipe.write_all(whole.as_bytes()).unwrap();
    drop(pipe);
    assert!(flush.wait().unwrap().success());
    assert!(resync.wait().unwrap().success());

    let v: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!((w.count(EARLY), w.count(REPLY)), (1, 1), "the resync said {v:#}");
    assert_eq!(v["added"], 1, "the flush had the reply, the resync the prompt: {v:#}");
}

#[test]
fn a_killed_flush_is_in_nobodys_way() {
    let w = World::new();
    let t = w.file("t.jsonl", &(user(EARLY) + &reply(REPLY)));
    let (mut flush, _pipe) = w.reading_flush();
    flush.kill().unwrap();
    flush.wait().unwrap();
    let v = w.ok(&["journal", "resync", "--session", "s1", "--transcript", t.to_str().unwrap()]);
    assert_eq!(v["added"], 2, "{v:#}");
    assert_eq!((w.count(EARLY), w.count(REPLY)), (1, 1));
}

#[test]
fn a_flush_killed_before_or_after_it_writes_a_token_count_loses_and_doubles_nothing() {
    let w = World::new();
    let t = w.file("t.jsonl", &tokens("m1"));
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!(w.requests(), 1);

    let files = ["journal-s1.json", "usage-s1.json"].map(|f| w.spruce_dir().join(f));
    let read = || files.each_ref().map(|f| std::fs::read(f).unwrap());
    // stopped between its note of what it counts and the event
    let stopped = |w: &World| {
        let (before, held) = (read(), w.hold_the_store());
        let flush = w.flush(&t).spawn().unwrap();
        until("the flush has counted", || (read()[1] != before[1]).then_some(()));
        (flush, held)
    };
    std::fs::write(&t, tokens("m1") + &tokens("m2")).unwrap();
    let (mut flush, held) = stopped(&w);
    flush.kill().unwrap();
    flush.wait().unwrap();
    std::fs::remove_file(held).unwrap();
    assert_eq!(w.requests(), 1);
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!(w.requests(), 2, "killed before the event");

    // the same, but the event is written: what a kill right after it leaves is the files as they were before it
    // (more messages than are remembered by their ids)
    let all: String = (1..=200).map(|i| tokens(&format!("m{i}"))).collect();
    std::fs::write(&t, all).unwrap();
    let (mut flush, held) = stopped(&w);
    let then = read();
    std::fs::remove_file(held).unwrap();
    assert!(flush.wait().unwrap().success());
    assert_eq!(w.requests(), 200);
    let done = read();
    files.iter().zip(&then).for_each(|(f, text)| std::fs::write(f, text).unwrap());
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!(w.requests(), 200, "killed after the event");
    // or between its last two files
    std::fs::write(&files[0], &then[0]).unwrap();
    std::fs::write(&files[1], &done[1]).unwrap();
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!(w.requests(), 200, "killed before it noted its place");
}

#[test]
fn a_prompt_is_not_lost_when_its_hook_is_killed() {
    let w = World::new();
    // the transcript has the prompt already when the hook begins
    let t = w.file("t.jsonl", &user(EARLY));
    let held = w.hold_the_store();
    let hook = json!({ "session_id": "s1", "cwd": w.app, "transcript_path": t,
                       "hook_event_name": "UserPromptSubmit", "prompt": EARLY });
    let mut child = w.command(&["agent", "hook", "claude"]).stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(hook.to_string().as_bytes()).unwrap();
    // the transcript is read, the prompt comes next, and the store is held
    until("the hook is about to record the prompt", || w.state()["pending_start"].as_str().map(|_| ()));
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::remove_file(held).unwrap();
    assert_eq!(w.count(EARLY), 0);
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!(w.count(EARLY), 1);
    // a hook that lives records it once
    std::fs::write(&t, user(EARLY) + &user("The next prompt")).unwrap();
    let mut hook = hook;
    hook["prompt"] = json!("The next prompt");
    w.env.hook(&w.app, hook);
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!((w.count(EARLY), w.count("The next prompt")), (1, 1));
}

#[test]
fn a_flush_of_another_agents_history_killed_anywhere_loses_and_doubles_nothing() {
    let w = World::of("local", "codex");
    let t = w.file("t.jsonl", &rollout());
    let steps = || w.ok(&["journal", "list", "--session", "s1"])["events"].as_array().unwrap().len();
    // before it has read anything
    let (mut flush, _pipe) = w.reading_flush();
    flush.kill().unwrap();
    flush.wait().unwrap();
    assert_eq!(steps(), 1);
    // after each of its first events
    for n in 2..6 {
        let mut flush = w.flush(&t).spawn().unwrap();
        until("a step is written", || (steps() >= n).then_some(()));
        let _ = flush.kill();
        flush.wait().unwrap();
    }
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!((steps(), w.requests()), (14, json!(6)), "the note, 12 steps and the tokens");
    assert_eq!(w.ok(&["journal", "resync", "--session", "s1"])["added"], 0);
}

fn pruned_meanwhile(mode: &str) {
    pruned_meanwhile_of(mode, "claude-code", user(EARLY) + &reply(REPLY));
    pruned_meanwhile_of(mode, "codex", rollout());
}

fn pruned_meanwhile_of(mode: &str, agent: &str, transcript: String) {
    let w = World::of(mode, agent);
    let t = w.file("t.jsonl", &transcript);
    // two turns have ended, so two flushes are on their way; the first finds nothing to add
    let (mut first, pipe) = w.reading_flush();
    let v = w.ok(&["journal", "prune", "--older-than", "0s"]);
    assert_eq!(v["pruned"].as_array().unwrap().len(), 1, "{v:#}");
    drop(pipe);
    first.wait().unwrap();
    assert!(!w.spruce_dir().join("journal-s1.json").exists(), "{mode}: the state of the pruned session is back");
    assert!(w.flush(&t).status().unwrap().success());
    assert_eq!(w.ok(&["journal", "sessions"])["sessions"], json!([]), "{mode}");
}

#[test]
fn a_flush_leaves_nothing_of_a_session_pruned_while_it_ran() {
    pruned_meanwhile("local");
}

#[test]
fn a_flush_leaves_nothing_of_a_session_pruned_while_it_ran_in_the_other_modes() {
    pruned_meanwhile("normal");
    pruned_meanwhile("remote");
}

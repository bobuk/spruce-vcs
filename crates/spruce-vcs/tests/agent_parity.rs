//! Codex, Antigravity, Pi and Cursor as far as Claude Code: sessions recorded from the real clients (see
//! `fixtures/agent_parity/README.md`) are played back as they went, with the history growing under the hooks. What the
//! reference (docs/privacy.md) promises of each agent is `capabilities.json`, checked here against both.
mod common;
use common::*;
use std::collections::HashSet;

const SID: &str = "00000001-0000-4000-8000-000000000000";
const PROMPT: &str = "Add a greeting file";
const FIRST: &str = "Looking around first.";
const LAST: &str = "Added greet.txt.";
/// The agents with a history spruce reads.
const NATIVE: [&str; 3] = ["codex", "antigravity", "pi"];
const ALL: [&str; 4] = ["codex", "antigravity", "pi", "cursor"];

fn fixture(agent: &str, file: &str) -> &'static str {
    match (agent, file) {
        ("codex", "hooks") => include_str!("fixtures/agent_parity/codex/hooks.jsonl"),
        ("codex", _) => include_str!("fixtures/agent_parity/codex/history.jsonl"),
        ("antigravity", "hooks") => include_str!("fixtures/agent_parity/antigravity/hooks.jsonl"),
        ("antigravity", _) => include_str!("fixtures/agent_parity/antigravity/history.jsonl"),
        ("pi", "hooks") => include_str!("fixtures/agent_parity/pi/hooks.jsonl"),
        ("pi", _) => include_str!("fixtures/agent_parity/pi/history.jsonl"),
        ("cursor", "hooks") => include_str!("fixtures/agent_parity/cursor/hooks.jsonl"),
        _ => "",
    }
}

macro_rules! each {
    ($($check:ident: $($agent:ident)*;)*) => { $(mod $check { $(
        #[test]
        fn $agent() {
            super::$check(stringify!($agent));
        }
    )* })* };
}

each! {
    a_session_is_recorded_in_order_with_its_branch_edits_and_tokens: codex antigravity pi cursor;
    a_hook_delivered_twice_counts_once: codex antigravity pi cursor;
    steps_whose_hooks_did_not_run_come_from_the_history_at_their_place: codex antigravity pi;
    resync_restores_a_session_and_its_tokens: codex antigravity pi;
    doctor_counts_what_resync_adds: codex antigravity pi;
    a_line_still_being_written_is_read_when_it_is_whole: codex antigravity pi;
    an_import_that_was_stopped_goes_on: codex antigravity pi;
    hooks_flushes_and_resyncs_at_once_record_every_step_once: codex antigravity pi;
    a_step_the_journal_cannot_take_waits_or_comes_from_the_history: codex antigravity pi;
    global_hooks_leave_other_repositories_alone: codex antigravity pi cursor;
}

fn capabilities() -> Value {
    serde_json::from_str(include_str!("fixtures/agent_parity/capabilities.json")).unwrap()
}

/// A project of an agent, its session's history file, and what its hooks said.
struct Session {
    env: Env,
    repo: PathBuf,
    agent: &'static str,
    history: PathBuf,
    /// The history as it is in the end.
    lines: Vec<String>,
    /// (lines of the history at that moment, payload)
    hooks: Vec<(usize, Value)>,
}

impl Session {
    fn new(agent: &'static str) -> Session {
        let env = Env::new();
        let repo = env.root.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        env.ok(&repo, &["init", "--create-remote", env.root.join("origin.git").to_str().unwrap()]);
        Session::of(env, repo, agent)
    }

    fn of(env: Env, repo: PathBuf, agent: &'static str) -> Session {
        let history = env.root.join(match agent {
            "codex" => format!(".codex/sessions/2026/12/23/rollout-{SID}.jsonl"),
            "antigravity" => {
                format!(".gemini/antigravity-cli/brain/{SID}/.system_generated/logs/transcript_full.jsonl")
            }
            _ => format!(".pi/agent/sessions/app/{SID}.jsonl"),
        });
        std::fs::create_dir_all(history.parent().unwrap()).unwrap();
        let real = |t: &str| {
            t.replace("@REPO@", repo.to_str().unwrap())
                .replace("@HISTORY@", history.to_str().unwrap())
                .replace("@HOME@", env.root.to_str().unwrap())
        };
        let lines = real(fixture(agent, "history")).lines().map(String::from).collect();
        let hooks = real(fixture(agent, "hooks"))
            .lines()
            .map(|l| {
                let v: Value = serde_json::from_str(l).unwrap();
                (v["lines"].as_u64().unwrap() as usize, v["hook"].clone())
            })
            .collect();
        Session { env, repo, agent, history, lines, hooks }
    }

    fn grow(&self, lines: usize) {
        if lines > 0 {
            std::fs::write(&self.history, self.lines[..lines].join("\n") + "\n").unwrap();
        }
    }

    fn name(hook: &Value) -> &str {
        ["hook_event_name", "hookEventName", "event"].iter().find_map(|k| hook[*k].as_str()).unwrap()
    }

    /// A hook while the disk is full: for the journal, or (`all`) also for its queue.
    fn hook_on_a_full_disk(&self, payload: &Value, all: bool) {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.repo, &["agent", "hook", self.agent]);
        c.env("SPRUCE_TEST_JOURNAL", if all { "queue=enospc;publish=enospc" } else { "publish=enospc" });
        let mut c = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        std::io::Write::write_all(&mut c.stdin.take().unwrap(), payload.to_string().as_bytes()).unwrap();
        assert!(c.wait().unwrap().success(), "{}: the agent goes on", self.agent);
    }

    fn hook(&self, payload: &Value) -> Value {
        let (code, out) = self.env.spruce_in(&self.repo, &["agent", "hook", self.agent], Some(&payload.to_string()));
        assert_eq!(code, 0, "{} {payload}", self.agent);
        out
    }

    /// The edit a tool call made, made.
    fn act(&self, payload: &Value) {
        let text = payload.to_string();
        if text.contains("hello from the agent") {
            std::fs::write(self.repo.join("greet.txt"), "hello from the agent\n").unwrap();
        }
    }

    /// Play the session back with the hooks `deliver` lets through (by number and name), each so many times.
    fn play(&self, times: impl Fn(usize, &str) -> usize) {
        for (n, (lines, payload)) in self.hooks.iter().enumerate() {
            self.grow(*lines);
            self.act(payload);
            for _ in 0..times(n, Session::name(payload)) {
                self.hook(payload);
            }
        }
    }

    fn events(&self) -> Vec<Value> {
        self.events_of(SID)
    }

    fn events_of(&self, session: &str) -> Vec<Value> {
        let log =
            ["log", "--first-parent", "--reverse", "--format=%H:event.json", &format!("refs/spruce/journal/{session}")];
        let names = self.env.git(&self.repo, &log);
        let mut c = self.env.cmd("git", &self.repo, &["cat-file", "--batch=%(objectsize)"]);
        let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut c.stdin.take().unwrap(), (names + "\n").as_bytes()).unwrap();
        let out = c.wait_with_output().unwrap().stdout;
        let (mut rest, mut events) = (&out[..], vec![]);
        // `<size>\n<event>\n`, or a line that says a commit has none: the snapshot the first event stands on
        while let Some(n) = rest.iter().position(|b| *b == b'\n') {
            let head = std::str::from_utf8(&rest[..n]).unwrap();
            rest = &rest[n + 1..];
            if let Ok(size) = head.parse::<usize>() {
                events.push(serde_json::from_slice(&rest[..size]).unwrap());
                rest = &rest[size + 1..];
            }
        }
        events
    }

    /// The steps in order: what was said, else the type; without usage and the bounds of the session.
    fn steps(&self) -> Vec<String> {
        steps(&self.events())
    }

    fn flush(&self) {
        let (code, _) = self.env.spruce(&self.repo, &["agent", "flush", "--session", SID]);
        assert_eq!(code, 0);
    }

    fn usage(&self) -> Value {
        self.env.ok(&self.repo, &["usage", "--session", SID])
    }
}

fn steps(events: &[Value]) -> Vec<String> {
    let said = |e: &Value| e["data"]["prompt"].as_str().or(e["data"]["text"].as_str()).map(String::from);
    events
        .iter()
        .filter(|e| !matches!(e["type"].as_str(), Some("usage" | "session.start" | "session.end")))
        .map(|e| said(e).unwrap_or_else(|| e["type"].as_str().unwrap().to_string()))
        .collect()
}

fn whole_session() -> Vec<&'static str> {
    let turn = [PROMPT, FIRST, "tool", "tool", LAST, "stop"];
    [turn, turn].concat()
}

/// What the recorded session used: (input, output, cache read, cost, tokens without a price).
fn used(agent: &str) -> (u64, u64, u64, f64, Value) {
    match agent {
        // gpt-6-astra: 1806 x $10 + 1200 x $1 + 150 x $50; the model of the second turn has no price
        "codex" => (3621, 300, 2400, 0.0268, json!(3165)),
        // gemini-4-neon: 3621 x $3 + 2400 x $0.15 + 300 x $15
        "antigravity" => (3621, 300, 2400, 0.0157, Value::Null),
        // the second turn, gpt-5.5: 1815 x $5 + 1200 x $0.50 + 150 x $30
        _ => (3621, 300, 2400, 0.0142, json!(3156)),
    }
}

fn check_usage(s: &Session) {
    let v = s.usage();
    let t = &v["total"];
    let (input, output, read, cost, unpriced) = used(s.agent);
    assert_eq!((&t["input"], &t["output"], &t["cache_read"]), (&json!(input), &json!(output), &json!(read)), "{v:#}");
    assert_eq!((&t["requests"], &t["total_tokens"]), (&json!(6), &json!(6321)), "{v:#}");
    assert_eq!((&t["cost_usd"], &t["unpriced_tokens"]), (&json!(cost), &unpriced), "{v:#}");
    assert_eq!(t["tokens_status"], "complete", "{v:#}");
    assert_eq!(t["cost_status"], if unpriced.is_null() { "complete" } else { "partial" }, "{v:#}");
}

fn a_session_is_recorded_in_order_with_its_branch_edits_and_tokens(agent: &'static str) {
    let s = Session::new(agent);
    s.play(|_, _| 1);
    let evs = s.events();
    assert_eq!(steps(&evs), whole_session(), "{agent}");
    assert_eq!(evs[0]["type"], "session.start");
    assert!(evs.iter().all(|e| e["session"] == SID), "{agent}");

    // who is who: no two steps have one name, both turns have their own
    let ids: Vec<&str> = evs.iter().filter_map(|e| e["data"]["source_id"].as_str()).collect();
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "{agent}: {ids:?}");
    let prompts: Vec<&Value> = evs.iter().filter(|e| e["type"] == "prompt").collect();
    assert_ne!(prompts[0]["data"]["turn"], prompts[1]["data"]["turn"], "{agent}");
    assert!(prompts.iter().all(|p| p["data"]["turn"].is_string() && p["snapshot"].is_string()), "{agent}");

    // the edit began a branch, and everything after it is of that branch
    let edit = evs.iter().position(|e| e["type"] == "tool" && e["branch"] == "add-a-greeting-file").unwrap();
    assert!(evs[edit]["snapshot"].is_string() && evs[edit]["changed"] == true, "{agent}: {:#}", evs[edit]);
    assert!(evs[edit..].iter().all(|e| e["branch"] == "add-a-greeting-file"), "{agent}");
    assert_eq!(s.env.ok(&s.repo, &["status"])["changes"], json!([]), "{agent}: the turn ended with a checkpoint");

    let why = s.env.ok(&s.repo, &["why", "greet.txt:1"]).to_string();
    assert!(why.contains(PROMPT) && why.contains("add-a-greeting-file"), "{agent}: {why}");
    for said in [PROMPT, FIRST] {
        let found = s.env.ok(&s.repo, &["search", &format!("\"{said}\"")]);
        assert_eq!(found["results"].as_array().unwrap().len(), 2, "{agent}: {found:#}");
    }
    if NATIVE.contains(&agent) {
        check_usage(&s);
        let v = s.env.ok(&s.repo, &["journal", "resync", "--session", SID]);
        assert_eq!(v["added"], 0, "{agent}: nothing is left to import: {v:#}");
    }
}

fn a_hook_delivered_twice_counts_once(agent: &'static str) {
    let s = Session::new(agent);
    s.play(|_, _| 2);
    let evs = s.events();
    assert_eq!(steps(&evs), whole_session(), "{agent}");
    for kind in ["session.start", "session.end"] {
        let hooks = s.hooks.iter().filter(|(_, h)| {
            Session::name(h).replace("_shutdown", "end").replace('_', "").to_lowercase() == kind.replace('.', "")
        });
        assert_eq!(evs.iter().filter(|e| e["type"] == kind).count(), hooks.count(), "{agent}: {kind}");
    }
    if NATIVE.contains(&agent) {
        check_usage(&s);
    }
}

fn steps_whose_hooks_did_not_run_come_from_the_history_at_their_place(agent: &'static str) {
    let end = if agent == "pi" { "stop" } else { "Stop" };
    let begin = ["SessionStart", "session_start", "UserPromptSubmit", "PreInvocation", "prompt"];
    let s = Session::new(agent);
    s.play(|_, name| usize::from(name == end || begin.contains(&name)));
    let evs = s.events();
    assert_eq!(steps(&evs), whole_session(), "{agent}");
    check_usage(&s);
    // what the history tells says so, and has no snapshot: nobody saw the tree then
    for e in evs.iter().filter(|e| e["type"] == "tool" || e["type"] == "message") {
        assert_eq!(e["data"]["source"], "transcript", "{agent}: {e:#}");
        assert!(e["snapshot"].is_null(), "{agent}: {e:#}");
    }
    // one hook of the last: every step again, from the history alone
    let s = Session::new(agent);
    let last = s.hooks.iter().rposition(|(_, h)| Session::name(h) == end).unwrap();
    s.play(|n, _| usize::from(n == last));
    assert_eq!(s.steps(), whole_session(), "{agent}");
    check_usage(&s);
}

fn resync_restores_a_session_and_its_tokens(agent: &'static str) {
    for all in [false, true] {
        let s = Session::new(agent);
        // only its beginning was recorded
        s.play(|n, _| usize::from(n == 0));
        s.grow(s.lines.len());
        assert_eq!(s.steps(), Vec::<String>::new(), "{agent}");
        let v = if all {
            // the journal knows the file of a session once a hook found it there
            s.hook(&s.hooks[0].1);
            s.env.ok(&s.repo, &["journal", "resync", "--session", SID, "--transcript", s.history.to_str().unwrap()]);
            s.env.ok(&s.repo, &["journal", "resync", "--all"])["sessions"][0].clone()
        } else {
            s.env.ok(&s.repo, &["journal", "resync", "--session", SID, "--transcript", s.history.to_str().unwrap()])
        };
        assert_eq!(v["agent"], agent, "{v:#}");
        assert_eq!(v["added"], if all { 0 } else { 13 }, "{agent}: 12 steps and the tokens: {v:#}");
        let evs = s.events();
        assert_eq!(steps(&evs), whole_session(), "{agent}");
        assert!(evs.iter().skip(1).all(|e| e["snapshot"].is_null()), "{agent}: no snapshots are made up");
        check_usage(&s);
        // the times are those of the steps
        assert!(evs.last().unwrap()["time"].as_str().unwrap().starts_with("2026-12-23T06:2"), "{agent}");
        let v = s.env.ok(&s.repo, &["journal", "resync", "--all"]);
        assert_eq!((&v["added"], &v["sessions"][0]["skipped"]), (&json!(0), &json!(false)), "{agent}: {v:#}");
    }
}

/// `spruce doctor` counts the steps `journal resync --all` would add, and adds none.
fn doctor_counts_what_resync_adds(agent: &'static str) {
    let s = Session::new(agent);
    // the journal knows the file, which goes on without a hook
    s.play(|n, _| usize::from(n == 0));
    s.grow(1);
    s.env.ok(&s.repo, &["journal", "resync", "--session", SID, "--transcript", s.history.to_str().unwrap()]);
    s.hook(&s.hooks[0].1);
    s.grow(s.lines.len());
    let count = || {
        // (what else is wrong on the machine of the test makes its exit code)
        let (_, v) = s.env.spruce(&s.repo, &["doctor"]);
        let j = &v["journal"];
        assert_eq!(j["unchecked_sessions"], 0, "{agent}: {j:#}");
        (j["unrecorded_steps"].as_u64().unwrap(), j["affected_sessions"].as_u64().unwrap())
    };
    let before = s.steps();
    // (the first line of a history may be the prompt already)
    let left = (whole_session().len() - before.len()) as u64;
    assert!(left >= 11, "{agent}");
    assert_eq!((count(), count(), s.steps()), ((left, 1), (left, 1), before), "{agent}");
    let v = s.env.ok(&s.repo, &["journal", "resync", "--all"]);
    assert_eq!(v["added"], left + 1, "{agent}: the steps and the tokens: {v:#}");
    assert_eq!(count(), (0, 0), "{agent}");
}

fn a_line_still_being_written_is_read_when_it_is_whole(agent: &'static str) {
    let s = Session::new(agent);
    s.play(|n, _| usize::from(n == 0));
    let whole = s.lines.join("\n") + "\n";
    // cut in every line that says something, in the middle of the file as at its end
    let mut size = 0;
    for l in &s.lines {
        std::fs::write(&s.history, &whole[..size + l.len() / 2]).unwrap();
        size += l.len() + 1;
        if l.contains("greet") || l.contains("usage") || l.contains("_tokens") {
            s.env
                .spruce(&s.repo, &["journal", "resync", "--session", SID, "--transcript", s.history.to_str().unwrap()]);
        }
    }
    std::fs::write(&s.history, &whole).unwrap();
    s.env.ok(&s.repo, &["journal", "resync", "--session", SID, "--transcript", s.history.to_str().unwrap()]);
    assert_eq!(s.steps(), whole_session(), "{agent}");
    check_usage(&s);
}

fn an_import_that_was_stopped_goes_on(agent: &'static str) {
    let s = Session::new(agent);
    s.play(|n, _| usize::from(n < 4));
    s.grow(s.lines.len());
    let state = s.repo.join(format!(".git/spruce/journal-{SID}.json"));
    let before = std::fs::read(&state).unwrap();
    s.flush();
    assert_eq!(s.steps(), whole_session(), "{agent}");
    // the events are written, and the note of how far it read is not
    std::fs::write(&state, before).unwrap();
    s.flush();
    std::fs::remove_file(&state).unwrap();
    s.env.ok(&s.repo, &["journal", "resync", "--session", SID, "--transcript", s.history.to_str().unwrap()]);
    assert_eq!(s.steps(), whole_session(), "{agent}");
    check_usage(&s);
}

fn hooks_flushes_and_resyncs_at_once_record_every_step_once(agent: &'static str) {
    let s = Session::new(agent);
    s.play(|n, _| usize::from(n < 2));
    s.grow(s.lines.len());
    s.act(&json!("hello from the agent"));
    let run = |args: &[&str], input: &str| {
        use std::io::Write;
        let mut c = s.env.cmd(env!("CARGO_BIN_EXE_spruce"), &s.repo, args);
        let mut c = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        c
    };
    let path = s.history.to_str().unwrap();
    let mut all = vec![
        run(&["agent", "flush", "--session", SID, "--transcript", path], ""),
        run(&["journal", "resync", "--session", SID, "--transcript", path], ""),
    ];
    let tools = s.hooks.iter().map(|(_, h)| h).filter(|h| h.to_string().contains("README.md"));
    all.extend(tools.map(|h| run(&["agent", "hook", agent], &h.to_string())));
    all.push(run(&["agent", "flush", "--session", SID, "--transcript", path], ""));
    for c in &mut all {
        assert!(c.wait().unwrap().success(), "{agent}");
    }
    let mut got = s.steps();
    let mut want = whole_session();
    got.sort();
    want.sort();
    assert_eq!(got, want, "{agent}");
    check_usage(&s);
}

fn a_step_the_journal_cannot_take_waits_or_comes_from_the_history(agent: &'static str) {
    for lost in [false, true] {
        // every hook of the first turn after the prompt, then none
        let s = Session::new(agent);
        let end = s.hooks.iter().position(|(_, h)| Session::name(h).to_lowercase() == "stop").unwrap();
        for (n, (lines, payload)) in s.hooks.iter().enumerate() {
            s.grow(*lines);
            s.act(payload);
            if (2..=end).contains(&n) {
                s.hook_on_a_full_disk(payload, lost);
            } else {
                s.hook(payload);
            }
        }
        let evs = s.events();
        assert_eq!(steps(&evs), whole_session(), "{agent}, lost: {lost}");
        // what waited is what the hook saw; what was lost has only the words of the history
        let edit = evs.iter().find(|e| e["type"] == "tool" && e.to_string().contains("hello from the agent")).unwrap();
        assert_eq!((edit["snapshot"].is_null(), edit["data"]["source"] == "transcript"), (lost, lost), "{edit:#}");
        check_usage(&s);
        let v = s.env.ok(&s.repo, &["journal", "resync", "--session", SID]);
        assert_eq!(v["added"], 0, "{agent}, lost: {lost}: {v:#}");
    }
}

fn global_hooks_leave_other_repositories_alone(agent: &'static str) {
    let env = Env::new();
    let repo = env.root.join("plain");
    std::fs::create_dir_all(&repo).unwrap();
    env.git(&repo, &["init", "-q"]);
    let s = Session::of(env, repo, agent);
    s.play(|_, _| 1);
    assert_eq!(s.env.git(&s.repo, &["for-each-ref"]), "", "{agent}");
    assert!(!s.repo.join(".git/spruce").exists(), "{agent}");
    assert_eq!(s.env.git(&s.repo, &["status", "--porcelain"]), "?? greet.txt", "{agent}");
}

// ---- what cannot be read ----

#[test]
fn a_history_that_cannot_be_read_is_explained_and_harms_nothing() {
    let s = Session::new("codex");
    s.play(|_, _| 1);
    let c = Session::of(Env::new(), s.repo.clone(), "cursor");
    let cursor = |h: &Value| {
        let mut h = h.clone();
        h["conversation_id"] = json!("cur-1");
        s.env.spruce_in(&s.repo, &["agent", "hook", "cursor"], Some(&h.to_string()));
    };
    c.hooks.iter().for_each(|(_, h)| cursor(h));
    let before = (s.events(), s.events_of("cur-1"), s.usage());

    let refused = |session: &str, file: &Path, slug: &str, says: &str| {
        let args = ["journal", "resync", "--session", session, "--transcript", file.to_str().unwrap()];
        let (code, v) = s.env.spruce(&s.repo, &args);
        assert_eq!((code, v["error"]["kind"].as_str()), (2, Some(slug)), "{v:#}");
        assert!(v.to_string().contains(says), "{v:#}");
    };
    let file = |name: &str, text: &str| {
        let p = s.env.root.join(name);
        std::fs::write(&p, text).unwrap();
        p
    };
    refused("cur-1", &s.history, "unsupported_transcript", "does not read");
    refused(
        SID,
        &file("notes.txt", "some\nnotes\n"),
        "unsupported_transcript",
        "Claude Code, Codex, Antigravity and Pi",
    );
    refused(SID, &file("pi.jsonl", fixture("pi", "history")), "wrong_transcript", "recorded by codex");
    let other = fixture("codex", "history").replace(SID, "00000099-0000-4000-8000-000000000000");
    refused(SID, &file("other.jsonl", &other), "wrong_transcript", "00000099");
    refused(SID, &s.env.root.join("gone.jsonl"), "no_transcript", "not here");

    let v = s.env.ok(&s.repo, &["journal", "resync", "--all"]);
    let row = |id: &str| v["sessions"].as_array().unwrap().iter().find(|r| r["session"] == id).unwrap().clone();
    assert_eq!((&row(SID)["skipped"], &row(SID)["added"]), (&json!(false), &json!(0)), "{v:#}");
    assert_eq!((&row("cur-1")["skipped"], &row("cur-1")["reason"]), (&json!(true), &json!("unsupported_transcript")));
    assert_eq!((s.events(), s.events_of("cur-1"), s.usage()), before);
}

#[test]
fn what_an_agent_does_not_report_is_unknown_not_zero() {
    // Cursor reports no tokens at all
    let s = Session::new("cursor");
    s.play(|_, _| 1);
    let v = s.usage();
    let t = &v["total"];
    assert_eq!((&t["tokens_status"], &t["cost_status"]), (&json!("unknown"), &json!("unknown")), "{v:#}");
    assert!(t["input"].is_null() && t["output"].is_null() && t["cache_read"].is_null(), "{v:#}");
    assert_eq!((&t["unmeasured_sessions"], &v["unmeasured_sessions"]), (&json!(1), &json!([SID])));
    let human = |args: &[&str]| {
        let out = s.env.cmd(env!("CARGO_BIN_EXE_spruce"), &s.repo, args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let text = human(&["usage"]);
    assert!(
        text.contains("tokens  ?") && text.contains("cost    ?") && text.contains("1 session(s) without"),
        "{text}"
    );

    // next to a session with counts, the sum is a part, and the measured session is whole
    let p = Session::of(Env::new(), s.repo.clone(), "antigravity");
    for (lines, h) in &p.hooks {
        p.grow(*lines);
        let (code, _) =
            s.env.spruce_in(&s.repo, &["agent", "hook", "antigravity"], Some(&h.to_string().replace(SID, "agy-1")));
        assert_eq!(code, 0);
        let moved = PathBuf::from(p.history.to_str().unwrap().replace(SID, "agy-1"));
        std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
        std::fs::copy(&p.history, &moved).unwrap();
    }
    s.env.spruce(&s.repo, &["agent", "flush", "--session", "agy-1"]);
    let v = s.env.ok(&s.repo, &["usage"]);
    let t = &v["total"];
    assert_eq!((&t["tokens_status"], &t["cost_status"]), (&json!("partial"), &json!("partial")), "{v:#}");
    assert_eq!((&t["total_tokens"], &t["cost_usd"]), (&json!(6321), &json!(0.0157)), "{v:#}");
    let of = |id: &str| v["by_session"].as_array().unwrap().iter().find(|g| g["session"] == id).unwrap().clone();
    assert_eq!((&of("agy-1")["tokens_status"], &of(SID)["tokens_status"]), (&json!("complete"), &json!("unknown")));
    // it does not tell what it wrote to the cache; what it read there it does
    assert_eq!((&of("agy-1")["cache_write"], &of("agy-1")["cache_read"]), (&Value::Null, &json!(2400)));
    assert_eq!(of("agy-1")["missing_counters"], json!(["cache_write"]));
    let text = human(&["usage"]);
    assert!(text.contains("tokens  6.3k+") && text.contains("cost    ~$0.02+"), "{text}");
}

// ---- tokens: exact sums ----

/// Lines of a history made up for a test, a second apart.
fn stamped(rows: &[Value], key: &str) -> Vec<String> {
    let at = |n: usize| format!("2026-12-23T10:{:02}:{:02}.000Z", n / 60, n % 60);
    let line = |(n, v): (usize, &Value)| {
        let mut v = v.clone();
        v[key] = json!(at(n));
        v.to_string()
    };
    rows.iter().enumerate().map(line).collect()
}

fn group<'a>(v: &'a Value, list: &str, key: &str, name: &str) -> &'a Value {
    v[list].as_array().unwrap().iter().find(|g| g[key] == name).unwrap_or_else(|| panic!("no {name} in {v:#}"))
}

#[test]
fn codex_counters_are_cumulative_and_change_model_tier_and_begin_anew() {
    let mut s = Session::new("codex");
    let ev = |v: Value| json!({ "type": "event_msg", "payload": v });
    let context =
        |turn: &str, model: &str| json!({ "type": "turn_context", "payload": { "turn_id": turn, "model": model } });
    let count = |total: Value, last: Value| {
        ev(json!({ "type": "token_count", "info": { "total_token_usage": total, "last_token_usage": last } }))
    };
    // an older Codex does not say what it wrote to the cache
    let old = |i: u64, c: u64, o: u64| json!({ "input_tokens": i, "cached_input_tokens": c, "output_tokens": o });
    let new = |i: u64, c: u64, w: u64, o: u64| json!({ "input_tokens": i, "cached_input_tokens": c, "cache_write_input_tokens": w, "output_tokens": o });
    let record = |turn: &str, total: Value, last: Value| {
        json!({ "type": "token_usage_record", "payload": { "thread_id": SID, "turn_id": turn, "response_id": format!("r{total}"),
                "model": "gpt-6.3-astra", "usage": last, "thread_token_usage": total } })
    };
    let rows = [
        json!({ "type": "session_meta", "payload": { "id": SID } }),
        context("t1", "gpt-5.5"),
        ev(json!({ "type": "user_message", "message": "First question" })),
        ev(json!({ "type": "token_count", "info": null })),
        count(old(100_000, 40_000, 1_000), old(100_000, 40_000, 1_000)),
        // the same again: a new limit, not a new request
        count(old(100_000, 40_000, 1_000), old(100_000, 40_000, 1_000)),
        ev(json!({ "type": "agent_message", "message": "First answer" })),
        ev(json!({ "type": "task_complete", "turn_id": "t1" })),
        // another model, in fast mode, with a prompt longer than 272k tokens; two records tell of one request
        context("t2", "gpt-6.3-astra"),
        ev(json!({ "type": "thread_settings_applied", "thread_settings": { "service_tier": "priority" } })),
        ev(json!({ "type": "user_message", "message": "Second question" })),
        record("t2", new(400_000, 140_000, 50_000, 3_000), new(300_000, 100_000, 50_000, 2_000)),
        count(new(400_000, 140_000, 50_000, 3_000), new(300_000, 100_000, 50_000, 2_000)),
        // the counter begins anew
        record("t2", new(10_000, 0, 0, 100), new(10_000, 0, 0, 100)),
        ev(json!({ "type": "task_complete", "turn_id": "t2" })),
    ];
    s.lines = stamped(&rows, "timestamp");
    let base = json!({ "session_id": SID, "transcript_path": s.history, "cwd": s.repo });
    let hook = |s: &Session, lines: usize, more: Value| {
        s.grow(lines);
        let mut v = base.clone();
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s.hook(&v);
    };
    hook(&s, 2, json!({ "hook_event_name": "UserPromptSubmit", "turn_id": "t1", "prompt": "First question" }));
    hook(&s, 7, json!({ "hook_event_name": "Stop", "turn_id": "t1", "last_assistant_message": "First answer" }));
    s.env.ok(&s.repo, &["start", "--name", "feature-x", "Feature X"]);
    hook(&s, 10, json!({ "hook_event_name": "UserPromptSubmit", "turn_id": "t2", "prompt": "Second question" }));
    // in the middle of the turn and at its end
    hook(&s, 13, json!({ "hook_event_name": "PreCompact", "turn_id": "t2", "trigger": "auto" }));
    hook(&s, 14, json!({ "hook_event_name": "Stop", "turn_id": "t2", "last_assistant_message": null }));

    let check = |s: &Session| {
        let v = s.usage();
        let t = &v["total"];
        assert_eq!((&t["requests"], &t["total_tokens"]), (&json!(3), &json!(413_100)), "{v:#}");
        assert_eq!((&t["input"], &t["cache_read"]), (&json!(220_000), &json!(140_000)), "{v:#}");
        assert_eq!((&t["cache_write"], &t["output"]), (&json!(50_000), &json!(3_100)), "{v:#}");
        // 60k x $5 + 40k x $0.50 + 1k x $30
        let first = group(&v, "by_model", "model", "gpt-5.5");
        assert_eq!((&first["cost_usd"], &first["cache_write"]), (&json!(0.35), &Value::Null), "{v:#}");
        // twice the long price: 150k x $32 + 50k x $40 + 100k x $1.60 + 2k x $120
        assert_eq!(group(&v, "by_model", "model", "gpt-6.3-astra (fast+long)")["cost_usd"], 7.2, "{v:#}");
        // 10k x $16 + 100 x $80
        assert_eq!(group(&v, "by_model", "model", "gpt-6.3-astra (fast)")["cost_usd"], 0.168, "{v:#}");
        assert_eq!((&t["cost_usd"], &t["cost_status"]), (&json!(7.718), &json!("complete")), "{v:#}");
        assert_eq!(t["missing_counters"], json!(["cache_write"]), "a part of the requests: {v:#}");
        assert_eq!(group(&v, "by_branch", "branch", "feature-x")["cost_usd"], 7.368, "{v:#}");
        assert_eq!(group(&v, "by_branch", "branch", "(no branch)")["requests"], 1, "{v:#}");
        assert_eq!(group(&v, "by_session", "session", SID)["total_tokens"], 413_100, "{v:#}");
    };
    check(&s);
    // what was counted in parts is the same counted at once
    s.grow(s.lines.len());
    assert_eq!(s.env.ok(&s.repo, &["journal", "resync", "--session", SID])["added"], 0);
    check(&s);
    // a price of one's own
    std::fs::write(s.repo.join(".git/spruce/config.toml"), "[pricing.\"gpt-5.5\"]\ninput = 10.0\n").unwrap();
    assert_eq!(group(&s.usage(), "by_model", "model", "gpt-5.5")["cost_usd"], 0.65);
}

#[test]
fn pi_counts_every_request_of_its_session_file() {
    let mut s = Session::new("pi");
    let usage = |i: u64, o: u64, r: u64, w: u64| json!({ "input": i, "output": o, "cacheRead": r, "cacheWrite": w });
    let reply = |at: u64, text: &str, stop: &str, u: Value| {
        json!({ "type": "message", "id": format!("e{at}"), "message": { "role": "assistant", "model": "claude-opus-5-5",
                "content": [{ "type": "text", "text": text }], "usage": u, "stopReason": stop, "timestamp": at } })
    };
    let mut hour = usage(1_000, 200, 5_000, 1_000);
    hour["cacheWrite1h"] = json!(400);
    let rows = [
        json!({ "type": "session", "version": 3, "id": SID }),
        json!({ "type": "model_change", "id": "m1", "modelId": "claude-opus-5-5" }),
        json!({ "type": "message", "id": "u1", "message": { "role": "user", "content": "Question", "timestamp": 1 } }),
        reply(2, "Answer", "toolUse", hour),
        json!({ "type": "message", "id": "t1", "message": { "role": "toolResult", "toolCallId": "c1", "toolName": "ask",
                "content": [], "isError": false, "usage": usage(10, 5, 0, 0) } }),
        json!({ "type": "compaction", "id": "k1", "usage": usage(2_000, 100, 0, 0) }),
        // a provider that reports nothing: Pi writes zeros
        reply(3, "Done", "stop", usage(0, 0, 0, 0)),
    ];
    s.lines = stamped(&rows, "timestamp");
    s.grow(s.lines.len());
    s.hook(&json!({ "event": "stop", "session": SID, "file": s.history, "cwd": s.repo, "turn": 1, "last": 3, "status": "stop" }));
    assert_eq!(s.steps(), ["Question", "Answer", "tool", "Done", "stop"]);
    let v = s.usage();
    let t = &v["total"];
    assert_eq!((&t["requests"], &t["input"], &t["output"]), (&json!(4), &json!(3_010), &json!(305)), "{v:#}");
    assert_eq!((&t["cache_write"], &t["cache_write_1h"], &t["cache_read"]), (&json!(600), &json!(400), &json!(5_000)));
    // 3k x $4 + 300 x $20 + 600 x $5 + 400 x $8 + 5k x $0.20; the model a tool asked is not named
    assert_eq!((&t["cost_usd"], &t["unpriced_tokens"]), (&json!(0.0252), &json!(15)), "{v:#}");
    assert_eq!(v["unpriced_models"], json!(["unknown"]));
    assert_eq!((&t["tokens_status"], &t["cost_status"]), (&json!("partial"), &json!("partial")), "{v:#}");
}

// ---- what differs between the clients ----

#[test]
fn codex_subagents_and_forks_do_not_count_what_was_copied() {
    let s = Session::new("codex");
    s.play(|_, _| 1);
    let child = "00000050-0000-4000-8000-000000000000";
    // a forked thread: the parent's history, copied, then its own
    let meta: Value = serde_json::from_str(&s.lines[0]).unwrap();
    let mut own = meta.clone();
    own["payload"] = json!({ "id": child, "session_id": SID, "forked_from_id": SID, "parent_thread_id": SID,
                             "history_mode": "paginated" });
    let total =
        json!({ "input_tokens": 700, "cached_input_tokens": 200, "cache_write_input_tokens": 0, "output_tokens": 30 });
    let tail = [
        json!({ "type": "event_msg", "payload": { "type": "thread_settings_applied", "thread_id": child,
                "thread_settings": { "model": "gpt-6-luna" } } }),
        json!({ "type": "token_usage_record", "payload": { "thread_id": child, "turn_id": "c1", "response_id": "r1",
                "usage": total, "thread_token_usage": total } }),
    ];
    let copied = s.lines.iter().filter(|l| !l.contains("thread_id"));
    let mut lines = vec![own.to_string()];
    lines.extend(copied.cloned());
    lines.extend(stamped(&tail, "timestamp"));
    let path = s.env.root.join(format!(".codex/sessions/rollout-{child}.jsonl"));
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let stop = json!({ "hook_event_name": "SubagentStop", "session_id": SID, "turn_id": "x", "cwd": s.repo,
                       "transcript_path": s.history, "agent_transcript_path": path });
    s.hook(&stop);
    s.hook(&stop);
    let v = s.usage();
    assert_eq!((&v["total"]["requests"], &v["total"]["total_tokens"]), (&json!(7), &json!(6321 + 730)), "{v:#}");
    let luna = group(&v, "by_model", "model", "gpt-6-luna");
    assert_eq!((&luna["input"], &luna["output"]), (&json!(500), &json!(30)), "{v:#}");
    // a hook inside the subagent names its file: that is not the history of the session
    s.hook(&json!({ "hook_event_name": "PostToolUse", "session_id": SID, "turn_id": "c1", "cwd": s.repo,
                    "transcript_path": path, "tool_name": "Bash", "tool_use_id": "child-1",
                    "tool_input": { "command": "true" }, "tool_response": "" }));
    assert_eq!(s.steps().len(), whole_session().len() + 2, "one stop of the subagent, one call: {:?}", s.steps());
    assert_eq!(s.env.ok(&s.repo, &["journal", "resync", "--session", SID])["added"], 0);
}

#[test]
fn an_older_codex_rollout_without_items_is_read() {
    let mut s = Session::new("codex");
    let ev = |v: Value| json!({ "type": "event_msg", "payload": v });
    let item = |v: Value| json!({ "type": "response_item", "payload": v });
    let rows = [
        json!({ "type": "session_meta", "payload": { "id": SID, "cli_version": "0.137.0" } }),
        json!({ "type": "turn_context", "payload": { "turn_id": "t1", "model": "gpt-5.4" } }),
        ev(json!({ "type": "user_message", "message": "Do it" })),
        ev(json!({ "type": "agent_message", "message": "On it" })),
        item(
            json!({ "type": "function_call", "name": "exec_command", "call_id": "c1", "arguments": "{\"cmd\":\"ls\"}" }),
        ),
        item(json!({ "type": "function_call_output", "call_id": "c1", "output": "README.md" })),
        item(json!({ "type": "custom_tool_call", "name": "apply_patch", "call_id": "c2",
                     "input": "*** Begin Patch\n*** Add File: a.txt\n+a\n*** End Patch" })),
        ev(json!({ "type": "patch_apply_end", "call_id": "c2", "changes": {}, "stdout": "ok" })),
        item(json!({ "type": "custom_tool_call_output", "call_id": "c2", "output": "ok" })),
        ev(json!({ "type": "agent_message", "message": "On it" })),
        item(
            json!({ "type": "function_call", "name": "exec_command", "call_id": "c3", "arguments": "{\"cmd\":\"sleep 9\"}" }),
        ),
        ev(json!({ "type": "turn_aborted", "turn_id": "t1", "reason": "interrupted" })),
    ];
    s.lines = stamped(&rows, "timestamp");
    s.grow(s.lines.len());
    s.hook(&json!({ "hook_event_name": "SessionStart", "session_id": SID, "cwd": s.repo, "source": "startup" }));
    s.env.ok(&s.repo, &["journal", "resync", "--session", SID, "--transcript", s.history.to_str().unwrap()]);
    assert_eq!(s.steps(), ["Do it", "On it", "tool", "tool", "On it", "tool", "stop"]);
    let evs = s.events();
    let said: Vec<&str> = evs.iter().filter(|e| e["type"] == "tool").map(|e| e["summary"].as_str().unwrap()).collect();
    assert_eq!(said, ["Bash ls", "apply_patch a.txt", "Bash sleep 9"]);
    assert_eq!(evs.last().unwrap()["data"]["status"], "interrupted");
    assert!(evs[6]["data"]["output"].is_null(), "a call without a result has none: {:#}", evs[6]);
}

#[test]
fn a_fork_of_a_pi_session_has_only_its_own_steps() {
    let mut s = Session::new("pi");
    let mut head: Value = serde_json::from_str(&s.lines[0]).unwrap();
    head["parentSession"] = json!("/elsewhere.jsonl");
    // made after the first turn
    let second = s.lines.iter().rposition(|l| l.contains("\"role\":\"user\"")).unwrap();
    let asked: Value = serde_json::from_str(&s.lines[second]).unwrap();
    head["timestamp"] = asked["timestamp"].clone();
    s.lines[0] = head.to_string();
    s.grow(s.lines.len());
    let last = s.hooks.iter().rfind(|(_, h)| h["event"] == "stop").unwrap().1.clone();
    s.hook(&last);
    assert_eq!(s.steps(), whole_session()[6..]);
    assert_eq!(s.usage()["total"]["requests"], 3);
}

#[test]
fn an_antigravity_subagent_goes_to_the_session_of_its_root() {
    let s = Session::new("antigravity");
    s.play(|_, _| 1);
    let child = "00000077-0000-4000-8000-000000000000";
    let path = PathBuf::from(s.history.to_str().unwrap().replace(SID, child));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, s.lines[..6].join("\n") + "\n").unwrap();
    let from = |n: usize| {
        let mut h = s.hooks[n].1.clone();
        h["conversationId"] = json!(child);
        h["transcriptPath"] = json!(path);
        h
    };
    let names: Vec<&str> = s.hooks.iter().map(|(_, h)| Session::name(h)).collect();
    let first = |name: &str| names.iter().position(|n| *n == name).unwrap();
    for name in ["SessionStart", "PreInvocation", "PostToolUse", "Stop"] {
        s.hook(&from(first(name)));
        s.hook(&from(first(name)));
    }
    let more = [whole_session(), vec!["tool", "subagent.stop"]].concat();
    assert_eq!(s.steps(), more);
    assert_eq!(s.usage()["total"]["requests"], 9);
    assert_eq!(s.env.ok(&s.repo, &["journal", "sessions"])["sessions"].as_array().unwrap().len(), 1);
}

#[test]
fn the_same_words_in_one_turn_of_cursor_are_two_replies_unless_nothing_came_between() {
    let s = Session::new("cursor");
    s.play(|n, _| usize::from(n < 3));
    let (reply, tool) = (s.hooks[2].1.clone(), s.hooks[3].1.clone());
    s.hook(&reply);
    s.hook(&tool);
    s.hook(&reply);
    assert_eq!(s.steps(), [PROMPT, FIRST, "tool", FIRST]);
}

// ---- safe recording, pruning, sources ----

#[test]
fn a_secret_in_the_history_is_refused_once_and_the_rest_is_recorded() {
    let mut s = Session::new("codex");
    std::fs::create_dir_all(s.repo.join(".git/spruce")).unwrap();
    std::fs::write(
        s.repo.join(".git/spruce/config.toml"),
        "safe = true\n[journal]\nredact = false\nattach_transcript = false\n",
    )
    .unwrap();
    let key = format!("ghp_{}", "0123456789abcdefghijABCDEFGHIJ0123");
    // the first reply of the first turn
    let n = s.lines.iter().position(|l| l.contains(FIRST)).unwrap();
    s.lines[n] = s.lines[n].replace(FIRST, &key);
    let deliver = |s: &Session, n: usize| {
        let (lines, h) = &s.hooks[n];
        s.grow(*lines);
        s.act(h);
        s.env.spruce_in(&s.repo, &["agent", "hook", "codex"], Some(&h.to_string())).0
    };
    let codes: Vec<i32> = (0..s.hooks.len()).map(|n| deliver(&s, n)).collect();
    assert_eq!(codes.iter().filter(|c| **c != 0).count(), 1, "told once: {codes:?}");
    let mut want = whole_session();
    want.remove(1);
    assert_eq!(s.steps(), want);
    assert!(!serde_json::to_string(&s.events()).unwrap().contains(&key));
    check_usage(&s);
}

#[test]
fn an_env_file_an_agent_writes_is_masked() {
    let env_file = "PORT=8080\nDB_HOST=db.internal\n";
    let s = Session::new("codex");
    s.hook(&json!({ "hook_event_name": "PostToolUse", "session_id": SID, "turn_id": "t", "cwd": s.repo, "tool_name": "apply_patch",
                    "tool_use_id": "c", "tool_input": { "changes": { ".env": { "type": "add", "content": env_file } } },
                    "tool_response": "" }));
    let a = Session::new("antigravity");
    a.hook(&json!({ "hookEventName": "PostToolUse", "conversationId": SID, "cwd": a.repo, "stepIdx": 2, "result": "",
                    "toolCall": { "id": "c", "name": "write_file", "args": { "Path": "/x/.env", "Content": env_file } } }));
    for s in [s, a] {
        let evs = serde_json::to_string(&s.events()).unwrap();
        assert!(evs.contains("PORT=[REDACTED]") && !evs.contains("db.internal") && !evs.contains("8080"), "{evs}");
    }
}

#[test]
fn a_pruned_session_does_not_come_back() {
    let s = Session::new("codex");
    s.play(|_, _| 1);
    s.env.ok(&s.repo, &["close", "add-a-greeting-file"]);
    s.env.ok(&s.repo, &["journal", "prune", "--older-than", "0s"]);
    let left = |s: &Session| s.env.ok(&s.repo, &["journal", "sessions"])["sessions"].as_array().unwrap().len();
    assert_eq!(left(&s), 0);
    let path = s.history.to_str().unwrap();
    s.env.spruce(&s.repo, &["agent", "flush", "--session", SID, "--transcript", path]);
    assert_eq!(left(&s), 0);
    let (code, _) = s.env.spruce(&s.repo, &["journal", "resync", "--session", SID, "--transcript", path]);
    assert_eq!((code, left(&s)), (2, 0));
}

#[test]
fn a_session_stays_in_the_source_it_began_in() {
    let s = Session::new("pi");
    let config = s.repo.join(".git/spruce/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "[journal]\nmode = \"local\"\n").unwrap();
    s.play(|_, _| 1);
    assert_eq!(s.env.git(&s.repo, &["for-each-ref", "refs/spruce/journal"]), "");
    check_usage(&s);
    let v = s.env.ok(&s.repo, &["journal", "resync", "--all"]);
    assert_eq!((&v["sessions"][0]["source"], &v["added"]), (&json!("local"), &json!(0)), "{v:#}");
    // with journals in the project again, it is left as it is
    std::fs::write(&config, "").unwrap();
    let v = s.env.ok(&s.repo, &["journal", "resync", "--all"]);
    assert_eq!((&v["sessions"][0]["skipped"], &v["sessions"][0]["reason"]), (&json!(true), &json!("other_source")));
}

// ---- installation ----

#[test]
fn pi_gets_an_extension() {
    let s = Session::new("pi");
    let project = s.repo.join(".pi/extensions/spruce.ts");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    std::fs::write(project.with_file_name("mine.ts"), "export default () => {};\n").unwrap();
    let v = s.env.ok(&s.repo, &["agent", "install", "pi"]);
    assert_eq!(v["settings"], json!(project));
    let text = std::fs::read_to_string(&project).unwrap();
    assert!(text.contains("const SPRUCE = \"spruce\";") && !text.contains("__SPRUCE__"));
    assert!(s.repo.join(".agents/skills/spruce/SKILL.md").exists());
    let v = s.env.ok(&s.repo, &["agent", "install", "pi"]);
    assert_eq!((&v["added"], &v["backup"], &v["skill_written"]), (&json!([]), &Value::Null, &json!(false)));

    // another binary: the file changes, and the one before is kept
    let v = s.env.ok(&s.repo, &["agent", "install", "pi", "--absolute"]);
    let backup = PathBuf::from(v["backup"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(backup).unwrap(), text);
    let exe = serde_json::to_string(env!("CARGO_BIN_EXE_spruce")).unwrap();
    assert!(std::fs::read_to_string(&project).unwrap().contains(&format!("const SPRUCE = {exe};")));

    // the user's level, moved by Pi's own variable
    let dir = s.env.root.join("pi agent");
    let global = |verb: &str| {
        let args = ["--json", "agent", verb, "pi", "--global"];
        let mut c = s.env.cmd(env!("CARGO_BIN_EXE_spruce"), &s.repo, &args);
        let out = c.env("PI_CODING_AGENT_DIR", &dir).output().unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let v = global("install");
    assert_eq!((&v["settings"], &v["duplicate"]), (&json!(dir.join("extensions/spruce.ts")), &json!(project)), "{v:#}");
    assert!(s.env.root.join(".agents/skills/spruce/SKILL.md").exists());
    global("uninstall");
    assert!(!dir.join("extensions/spruce.ts").exists());

    let v = s.env.ok(&s.repo, &["agent", "uninstall", "pi"]);
    assert!(!project.exists() && project.with_file_name("mine.ts").exists() && v["backup"].is_null(), "{v:#}");
    assert!(!s.repo.join(".agents/skills/spruce").exists());

    // a file of that name that is somebody else's stays
    std::fs::write(&project, "export default () => {};\n").unwrap();
    let (code, v) = s.env.spruce(&s.repo, &["agent", "install", "pi"]);
    assert_eq!((code, &v["error"]["kind"]), (2, &json!("not_ours")));
    assert_eq!(s.env.ok(&s.repo, &["agent", "uninstall", "pi"])["removed"], 0);
    assert!(project.exists());
}

#[test]
fn antigravity_gets_a_named_hook_next_to_others() {
    let s = Session::new("antigravity");
    for global in [false, true] {
        let dir = if global { s.env.root.join(".gemini/config") } else { s.repo.join(".agents") };
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hooks.json");
        let mine = json!({ "lint": { "enabled": false, "PostToolUse": [{ "matcher": "write_file",
                           "hooks": [{ "type": "command", "command": "lint.sh" }] }] } });
        std::fs::write(&path, mine.to_string()).unwrap();
        let args = |verb: &'static str| {
            if global { vec!["agent", verb, "antigravity", "--global"] } else { vec!["agent", verb, "antigravity"] }
        };
        let v = s.env.ok(&s.repo, &args("install"));
        assert_eq!(v["added"].as_array().unwrap().len(), 4, "{v:#}");
        let read = || serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let (now, ours) = (read(), read()["spruce-journal"].clone());
        assert_eq!(now["lint"], mine["lint"]);
        // tool events have matchers, the others are plain lists
        assert_eq!(ours["PostToolUse"][0]["matcher"], "*");
        assert!(ours["PostToolUse"][0]["hooks"][0]["command"].as_str().unwrap().ends_with("agent hook antigravity"));
        assert!(ours["Stop"][0]["command"].as_str().unwrap().ends_with("agent hook antigravity"));
        assert!(dir.join("skills/spruce/SKILL.md").exists(), "where Antigravity reads skills");
        assert_eq!(s.env.ok(&s.repo, &args("install"))["added"], json!([]));
        assert_eq!(read(), now);
        assert_eq!(s.env.ok(&s.repo, &args("uninstall"))["removed"], 4);
        assert_eq!(read(), mine);
        assert!(!dir.join("skills/spruce").exists());
    }
}

// ---- what is promised ----

/// The rows of the table of agents in docs/privacy.md: (what, one cell for each agent).
fn table() -> Vec<(String, Vec<String>)> {
    let page = include_str!("../../../docs/privacy.md");
    let part = page.split("\n## What is recorded of each agent\n").nth(1).expect("the page has the table");
    let cells = |l: &str| -> Vec<String> { l.trim_matches('|').split('|').map(|c| c.trim().to_string()).collect() };
    let rows = part.lines().skip_while(|l| !l.starts_with('|')).take_while(|l| l.starts_with('|')).map(cells);
    rows.map(|mut c| (c.remove(0), c)).collect()
}

#[test]
fn the_reference_says_what_the_tests_expect() {
    let (rows, caps) = (table(), capabilities());
    let row =
        |name: &str| rows.iter().find(|(r, _)| r.to_lowercase() == name).unwrap_or_else(|| panic!("no row {name}"));
    let columns = &rows[0].1;
    for agent in ALL {
        let cap = caps[agent].as_object().unwrap();
        let n = columns.iter().position(|c| *c == cap["client"]).unwrap_or_else(|| panic!("no column {agent}"));
        let cell = |name: &str| row(name).1[n].clone();
        match cap["tested"].as_str() {
            Some(v) => assert!(cell("tested version").starts_with(v), "{agent}: {}", cell("tested version")),
            None => assert!(cell("tested version").contains("documentation only"), "{agent}"),
        }
        for (name, key) in [("project", "project"), ("`--global`", "global"), ("activation", "activation")] {
            assert!(cell(name).contains(cap[key].as_str().unwrap()), "{agent} {name}: {}", cell(name));
        }
        let words = ["yes", "unsupported", "unverified"];
        for (name, want) in cap.iter().filter(|(_, v)| v.as_str().is_some_and(|v| words.contains(&v))) {
            let said = cell(name);
            let word = said.split([' ', ',', ':', ';', '(']).next().unwrap().trim_matches('*').to_string();
            assert_eq!(word, want.as_str().unwrap(), "{agent}, {name}: {said}");
        }
    }
}

#[test]
fn what_is_expected_of_each_agent_is_what_it_does() {
    let caps = capabilities();
    for agent in ALL {
        let s = Session::new(agent);
        let v = s.env.ok(&s.repo, &["agent", "install", agent]);
        assert_eq!(v["settings"], json!(s.repo.join(caps[agent]["project"].as_str().unwrap())), "{agent}");
        assert!(v["activation"].as_str().unwrap().contains(caps[agent]["activation"].as_str().unwrap()), "{v:#}");
        s.play(|_, _| 1);
        let t = s.usage()["total"].clone();
        let can = |what: &str| caps[agent][what] != "unsupported";
        assert_eq!(t["tokens_status"] != "unknown", can("tokens"), "{agent}: {t:#}");
        assert_eq!(!t["cache_write"].is_null(), can("cache write tokens"), "{agent}: {t:#}");
        assert_eq!(t["cost_status"] != "unknown", can("cost"), "{agent}: {t:#}");
        let (code, _) = s.env.spruce(&s.repo, &["journal", "resync", "--session", SID]);
        assert_eq!(code == 0, can("resync"), "{agent}");
    }
}

#[test]
fn the_help_names_the_agents() {
    let env = Env::new();
    for args in [["agent", "install", "--help"], ["agent", "hook", "--help"]] {
        let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &env.root, &args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(ALL.iter().chain(&["claude", "gemini"]).all(|a| text.contains(a)), "{text}");
    }
    let (code, v) = env.spruce(&env.root, &["agent", "install", "aider"]);
    assert_eq!(code, 2);
    assert!(ALL.iter().all(|a| v["error"]["message"].as_str().unwrap().contains(a)), "{v:#}");
}

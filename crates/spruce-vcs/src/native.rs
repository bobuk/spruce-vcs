//! The journal of an agent whose hooks name their steps and whose own session history spruce reads (Codex,
//! Antigravity, Pi); of one with such hooks alone (Cursor), what comes twice is still recorded once.
//!
//! Hooks and history tell of the same steps, and each knows some the other does not. The history has their order and
//! every reply; a hook runs when the step was just made, so only it can have the working tree. A step a hook delivers
//! therefore goes where the history has it: what the history has before it and the journal lacks is recorded first.
//!
//! What the journal has already is worked out anew every time, over the whole history and under the session's lock:
//! first by what the source calls the step (`data.source_id`, a tool call's id), then, for steps recorded without that,
//! by the same words in the same turn, one event for one step, in order. So nothing depends on how far an earlier
//! import got, and the same words said twice are two steps. Steps that wait to be written ([`journal_spool`]) count as
//! recorded; one that not even waits stays unread, and those after it with it. The read position ([`journal::State::transcript_lines`])
//! only keeps what safe mode refused from being tried with every hook.

use crate::agent::{Lock, passing, put_off, so_far};
use crate::agents::antigravity::{self, BEFORE};
use crate::agents::history::{Format, History, Item, What, best_file};
use serde_json::{Value, json};
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::journal::{self, Event, Rec, is_system_text, record_step};
use spruce_vcs_core::journal_spool::{self, StepId, StepOutcome};
use spruce_vcs_core::journal_store;
use spruce_vcs_core::redact::Redactor;
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::usage::{self, MAIN_STREAM, Row, canon, merge_row, record_rows, rows_beyond, stream_rows};
use spruce_vcs_core::util::ts_ms;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a tool's step waits for that of a call before it in the same reply: their hooks run at the same time, and
/// each has the working tree of its own. A call that has no hook is then recorded from the history.
const SIBLINGS: Duration = Duration::from_millis(600);

type Events = [(String, Event)];

/// A step a hook delivers.
#[derive(Default, Clone)]
pub struct Live {
    pub kind: &'static str,
    pub source_id: Option<String>,
    /// The id of a tool call, which tells it where there is no `source_id`.
    pub call: Option<String>,
    pub turn: Option<String>,
    /// What was said (prompts and replies), or what else tells two such events apart.
    pub text: String,
}

/// The session's history, held: nobody else imports it until this is dropped.
struct Held {
    session: String,
    /// The file, with its number of whole lines (`None`: there is none, or not one of this session).
    file: Option<(PathBuf, usize)>,
    /// The first line that was not read before.
    start: usize,
    history: Option<(Format, History)>,
    _lock: Lock,
}

/// The whole lines of a file: the last piece is either empty or a line still being written.
fn whole_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    lines.pop();
    lines
}

fn hold(repo: &Repo, session: &str, path: Option<&Path>, say: bool) -> Result<Held> {
    let session = journal::bind_session(repo, session)?;
    let bare = journal_store::split(&session).1.to_string();
    let lock = Lock::acquire(repo.spruce_dir()?.join(format!("journal-{bare}.flush.lock")), || {
        if say {
            crate::safe::say(&format!("waiting: another process is importing the transcript of session {bare}"));
        }
    })?;
    let st = journal::load_state(repo, &session);
    let mut held = Held { session, file: None, start: 0, history: None, _lock: lock };
    let Some(path) = path.map(best_file).or_else(|| st.transcript.as_ref().map(PathBuf::from)) else {
        return Ok(held);
    };
    let Ok(bytes) = std::fs::read(&path) else { return Ok(held) };
    let text = String::from_utf8_lossy(&bytes);
    let lines = whole_lines(&text);
    let read = Format::of(&lines).and_then(|f| Some((f, f.read(&path, &lines)?)));
    let Some((format, history)) = read else { return Ok(held) };
    // a hook of a subagent may name the subagent's history
    if history.session.as_deref().is_some_and(|s| journal::sanitize_session(s) != bare) {
        return Ok(held);
    }
    let same = st.transcript.as_deref() == Some(&*path.to_string_lossy());
    held.start = if same && st.transcript_lines <= lines.len() { st.transcript_lines } else { 0 };
    held.file = Some((path.clone(), lines.len()));
    held.history = Some((format, history));
    Ok(held)
}

impl Held {
    fn items(&self) -> &[Item] {
        self.history.as_ref().map_or(&[], |(_, h)| &h.items)
    }

    /// The next reader begins at this line.
    fn settle(&self, repo: &Repo, line: usize) -> Result<()> {
        let Some((path, _)) = &self.file else { return Ok(()) };
        let mut st = journal::load_state(repo, &self.session);
        st.transcript_lines = line;
        st.transcript = Some(path.to_string_lossy().into_owned());
        journal::save_state(repo, &self.session, &st)
    }
}

/// The words of an event, or what else tells it from another one of its kind.
fn text_of(e: &Event) -> &str {
    let key = match e.kind.as_str() {
        "prompt" => "prompt",
        "session.start" => "source",
        "session.end" => "reason",
        "subagent.stop" => "transcript",
        "compact" => "trigger",
        _ => "text",
    };
    e.data[key].as_str().unwrap_or("").trim()
}

fn id_of(e: &Event) -> Option<&str> {
    e.data["source_id"].as_str()
}

fn turn_of(e: &Event) -> Option<&str> {
    e.data["turn"].as_str()
}

/// Texts as the journal has them.
struct Words(Option<Redactor>);

impl Words {
    fn new(repo: &Repo) -> Result<Words> {
        let cfg = &repo.config.journal;
        Ok(Words(if cfg.redact { Some(Redactor::new(&cfg.redact_patterns)?) } else { None }))
    }

    fn of(&self, text: &str) -> String {
        self.0.as_ref().map_or_else(|| text.to_string(), |r| r.redact(text)).trim().to_string()
    }

    fn of_item(&self, i: &Item) -> String {
        match &i.what {
            What::Prompt(t) | What::Message { text: t, .. } | What::Thinking { text: t, .. } => self.of(t),
            _ => String::new(),
        }
    }
}

/// Which event (its index) is which step of the history.
fn matched(evs: &Events, items: &[Item], words: &Words) -> Vec<Option<usize>> {
    let mut by_id: HashMap<(&str, &str), usize> = HashMap::new();
    // events that do not say which step they are, by their words
    let mut by_text: HashMap<(&str, String), Vec<usize>> = HashMap::new();
    for (n, (_, e)) in evs.iter().enumerate() {
        // (a call's id alone may come again in another turn)
        let call = || e.data["id"].as_str().filter(|_| e.kind == "tool");
        if let Some(id) = id_of(e).or_else(call) {
            by_id.entry((&e.kind, id)).or_insert(n);
        }
        if id_of(e).is_none() && e.kind != "tool" {
            by_text.entry((&e.kind, text_of(e).to_string())).or_default().push(n);
        }
    }
    let mut out: Vec<Option<usize>> = items
        .iter()
        .map(|i| {
            let kind = i.what.kind()?;
            let call = match &i.what {
                What::Tool { call, .. } => call.as_deref(),
                _ => None,
            };
            let by = |id: &str| by_id.get(&(kind, id)).copied();
            by(&i.id).or_else(|| call.and_then(by))
        })
        .collect();
    // prompts bound the turns for events that name none
    let ms = |i: &Item| i.time.as_deref().map_or(0, ts_ms);
    let prompts: Vec<i64> = items.iter().filter(|i| matches!(i.what, What::Prompt(_))).map(ms).collect();
    let mut left: Vec<usize> = vec![];
    for (n, i) in items.iter().enumerate() {
        let (None, Some(kind)) = (out[n], i.what.kind()) else { continue };
        if kind == "tool" {
            continue;
        }
        let same_turn = |e: &Event| match (turn_of(e), i.turn.as_deref()) {
            (Some(a), Some(b)) => a == b,
            (None, _) if kind == "stop" => {
                let (from, at) = (prompts.iter().rfind(|p| **p <= ms(i)), ts_ms(&e.time));
                let to = prompts.iter().find(|p| **p > ms(i));
                from.is_none_or(|f| at >= *f) && to.is_none_or(|t| at < *t)
            }
            _ => true,
        };
        if let Some(c) = by_text.get_mut(&(kind, words.of_item(i)))
            && let Some(k) = c.iter().position(|e| same_turn(&evs[*e].1))
        {
            out[n] = Some(c.remove(k));
        } else if kind == "prompt" {
            left.push(n);
        }
    }
    // a prompt whose hook and history put its parts together in different ways
    let mut free: Vec<usize> =
        by_text.iter().filter(|((k, _), _)| *k == "prompt").flat_map(|(_, v)| v).copied().collect();
    free.sort_unstable();
    for n in left {
        let turn = items[n].turn.as_deref();
        if let Some(k) = free.iter().position(|e| turn.is_some() && turn_of(&evs[*e].1) == turn) {
            out[n] = Some(free.remove(k));
        }
    }
    out
}

/// The event of a step, unless it is not one to record.
fn event_of(repo: &Repo, i: &Item) -> Option<Rec> {
    let cfg = &repo.config.journal;
    let said = |t: &str| !t.trim().is_empty();
    let mut r = match &i.what {
        What::Prompt(t) if said(t) && !is_system_text(t) => Rec::new("prompt", t, json!({ "prompt": t })),
        What::Message { text, model } if said(text) && cfg.record_messages => {
            Rec::new("message", text, json!({ "text": text, "model": model }))
        }
        What::Thinking { text, model } if said(text) && cfg.record_thinking => {
            Rec::new("thinking", text, json!({ "text": text, "model": model }))
        }
        What::Tool { tool, input, output, call, summary } => {
            let mut data = json!({ "tool": tool, "input": input, "id": call });
            if cfg.record_tool_output {
                data["output"] = output.clone();
            }
            Rec::new("tool", summary, data)
        }
        What::Stop { status } => Rec::new("stop", "", status.as_ref().map_or(json!({}), |s| json!({ "status": s }))),
        _ => return None,
    };
    r.data["source"] = json!("transcript");
    r.data["source_id"] = json!(i.id);
    if let Some(t) = &i.turn {
        r.data["turn"] = json!(t);
    }
    r.time = i.time.clone();
    Some(r)
}

/// Which branch the steps of the history were made on: the history does not say, the steps recorded by hooks do.
struct Branches<'a> {
    repo: &'a Repo,
    evs: &'a Events,
    marks: Vec<(i64, String)>,
    /// (turn, its first time)
    turns: Vec<(Option<&'a str>, i64)>,
}

impl<'a> Branches<'a> {
    fn new(repo: &'a Repo, evs: &'a Events, items: &'a [Item]) -> Branches<'a> {
        let mut turns: Vec<(Option<&str>, i64)> = vec![];
        for i in items {
            if turns.last().is_none_or(|(t, _)| *t != i.turn.as_deref()) {
                turns.push((i.turn.as_deref(), i.time.as_deref().map_or(0, ts_ms)));
            }
        }
        Branches { repo, evs, marks: crate::transcripts::journal_branches(evs, &repo.main), turns }
    }

    /// The task branch of a turn: what was asked on main belongs to the branch the turn went on to start.
    fn of_turn(&self, turn: Option<&str>) -> Option<String> {
        let named = |e: &&Event| turn.is_some() && turn_of(e) == turn;
        let work = |e: &Event| e.branch.clone().filter(|b| *b != self.repo.main);
        if let Some(b) = self.evs.iter().map(|(_, e)| e).filter(named).find_map(work) {
            return Some(b);
        }
        let n = self.turns.iter().position(|(t, _)| *t == turn)?;
        crate::transcripts::branch_in(&self.marks, self.turns[n].1, self.turns.get(n + 1).map(|(_, t)| *t))
    }

    /// The branch for the event of a step: `None` is the one checked out, which it is for a step of just now.
    fn of(&self, i: &Item, just_now: bool) -> Option<String> {
        self.of_turn(i.turn.as_deref()).or_else(|| {
            if just_now {
                return None;
            }
            let at = i.time.as_deref().map_or(0, ts_ms);
            let before = self.evs.iter().rfind(|(_, e)| ts_ms(&e.time) <= at).or(self.evs.first());
            Some(before.and_then(|(_, e)| e.branch.clone()).unwrap_or_else(|| self.repo.main.clone()))
        })
    }
}

/// What was imported.
#[derive(Default)]
struct Added {
    events: usize,
    /// What safe mode refused first of it.
    refused: Option<Error>,
    /// Why a step was lost (a full disk): it and the ones after it are left to the next reader.
    stuck: Option<Error>,
}

/// The id of a step of the history in the journal's queue: the same whenever it is read.
fn step_id(session: &str, r: &Rec) -> String {
    let id = format!("{session}\n{}\n{}", r.kind, r.data["source_id"]);
    format!("transcript-{}", journal_spool::digest(id.as_bytes()))
}

/// Record the steps of the history in `range` that the journal lacks.
fn complete(
    repo: &Repo,
    held: &Held,
    evs: &Events,
    known: &[Option<usize>],
    range: std::ops::Range<usize>,
    just_now: bool,
) -> Result<Added> {
    let mut added = Added::default();
    let Some((format, h)) = &held.history else { return Ok(added) };
    let branches = Branches::new(repo, evs, &h.items);
    for n in range {
        let i = &h.items[n];
        if known[n].is_some() || i.line < held.start {
            continue;
        }
        let Some(mut r) = event_of(repo, i) else { continue };
        r.branch = branches.of(i, just_now);
        let id = step_id(&held.session, &r);
        let done = record_step(repo, StepId::Unseen(&id), &held.session, format.agent(), r).and_then(StepOutcome::kept);
        match put_off(done.map(|()| 1), &mut added.refused) {
            Err(e) if passing(&e) => {
                added.stuck = Some(e);
                break;
            }
            n => added.events += n?,
        }
    }
    Ok(added)
}

/// The line of the first step from `from` on that is still to be recorded, else the end of the file.
fn next_line(repo: &Repo, held: &Held, known: &[Option<usize>], from: usize) -> usize {
    let open = |n: &usize| known[*n].is_none() && event_of(repo, &held.items()[*n]).is_some();
    let end = held.file.as_ref().map_or(0, |(_, lines)| *lines);
    (from..known.len()).find(open).map_or(end, |n| held.items()[n].line).max(held.start.min(end))
}

/// A step a hook delivers, at its place: what comes before it is in the journal. The session is held until this is
/// dropped; the hook records its step, then calls [`Placed::settle`].
pub struct Placed {
    /// `None`: its place could not be found out (a full disk, a lock nobody gives back). It is recorded without.
    held: Option<Held>,
    /// The journal has it already.
    pub known: bool,
    pub source_id: Option<String>,
    pub turn: Option<String>,
    /// What safe mode refused of what came before.
    pub refused: Option<Error>,
    /// Where the next reader begins once the step is recorded.
    next: usize,
}

/// Nothing but usage came after the last event, which is this one.
fn repeated(evs: &Events, live: &Live, text: &str) -> bool {
    let Some((_, e)) = evs.iter().rfind(|(_, e)| e.kind != "usage") else { return false };
    let both = |a: Option<&str>, b: Option<&str>| a.is_none() || b.is_none() || a == b;
    // without a turn, the same words may as well have been said again
    let named = live.turn.is_some() || !matches!(live.kind, "prompt" | "message" | "thinking" | "stop" | "system");
    named
        && live.kind != "tool"
        && e.kind == live.kind
        && (turn_of(e) == live.turn.as_deref() || matches!(live.kind, "session.start" | "session.end"))
        && text_of(e) == text
        && both(id_of(e), live.source_id.as_deref())
}

impl Placed {
    /// A step whose place is not known. What it lacks before it comes with the next one.
    fn nowhere(live: Live) -> Placed {
        let source_id = live.source_id.map(|id| match asked_before(&id) {
            Some(n) => antigravity::step_id(n.saturating_sub(1)),
            None => id,
        });
        Placed { held: None, known: false, source_id, turn: live.turn, refused: None, next: 0 }
    }
}

/// The step of the history a prompt comes right before, where the hook tells no more.
fn asked_before(id: &str) -> Option<u64> {
    id.strip_prefix(BEFORE)?.parse().ok()
}

/// Find the place of `live` and complete the journal up to it. When the journal cannot be read or written now, the
/// step is recorded all the same; the reason goes to `log`.
pub fn place(repo: &Repo, session: &str, path: Option<&Path>, live: Live, log: impl Fn(&Error)) -> Result<Placed> {
    match find_place(repo, session, path, live.clone(), &log) {
        Err(e) if passing(&e) => {
            log(&e);
            Ok(Placed::nowhere(live))
        }
        r => r,
    }
}

fn find_place(
    repo: &Repo,
    session: &str,
    path: Option<&Path>,
    mut live: Live,
    log: &impl Fn(&Error),
) -> Result<Placed> {
    let words = Words::new(repo)?;
    let text = words.of(&live.text);
    let until = Instant::now() + SIBLINGS;
    loop {
        let held = hold(repo, session, path, false)?;
        let evs = so_far(repo, &held.session)?;
        let items = held.items();
        let known = matched(&evs, items, &words);
        let of_kind = |i: &&Item| i.what.kind() == Some(live.kind);
        if let Some(n) = live.source_id.as_deref().and_then(asked_before) {
            let asked = items.iter().filter(of_kind).rfind(|i| i.at < n).map(|i| i.id.clone());
            live.source_id = asked.or_else(|| Some(antigravity::step_id(n.saturating_sub(1))));
        }
        let last_prompt = items.iter().rposition(|i| matches!(i.what, What::Prompt(_)));
        if live.kind == "stop" && live.source_id.is_none() {
            let ended =
                items.iter().rposition(|i| matches!(i.what, What::Stop { .. })).filter(|n| last_prompt < Some(*n));
            live.source_id = ended.map(|n| items[n].id.clone());
        }
        // its place in the history
        let same = |i: &Item| {
            let call = match &i.what {
                What::Tool { call, .. } => call.is_some() && *call == live.call,
                _ => false,
            };
            let named = live.source_id.as_ref() == Some(&i.id);
            i.what.kind() == Some(live.kind) && (named || live.source_id.is_none() && call)
        };
        let said = |n: &usize| {
            let i = &items[*n];
            matches!(live.kind, "prompt" | "message")
                && live.source_id.is_none()
                && i.what.kind() == Some(live.kind)
                && live.turn.is_some()
                && i.turn == live.turn
                && words.of_item(i) == text
        };
        let at = items.iter().position(same).or_else(|| {
            let all: Vec<usize> = (0..items.len()).filter(said).collect();
            all.iter().find(|n| known[**n].is_none()).or(all.last()).copied()
        });
        // Antigravity's hook runs before the result is written: the step's number tells where it will be
        let step = live.source_id.as_deref().and_then(antigravity::step_of);
        let before =
            at.unwrap_or_else(|| step.and_then(|s| items.iter().position(|i| i.at > s)).unwrap_or(items.len()));
        // the prompt that began the session may be there already: it comes with a hook of its own
        let before = if live.kind == "session.start" { ended(items) } else { before };
        if live.turn.is_none() && live.kind != "session.start" {
            let of = |n: usize| items[n].turn.clone();
            live.turn = at.or(items[..before].iter().rposition(|i| i.turn.is_some())).and_then(of);
        }
        let has_id = |(_, e): &(String, Event)| {
            let named = match &live.source_id {
                Some(id) => id_of(e) == Some(id),
                None => live.kind == "tool" && live.call.is_some() && e.data["id"].as_str() == live.call.as_deref(),
            };
            e.kind == live.kind && named
        };
        let is_known = match live.kind {
            // a turn that went on after its end ends again
            "stop" => evs.iter().rfind(|(_, e)| e.kind != "usage").is_some_and(has_id) || repeated(&evs, &live, &text),
            _ => evs.iter().any(has_id) || at.is_some_and(|n| known[n].is_some()) || repeated(&evs, &live, &text),
        };
        let sibling =
            |n: usize| matches!(items[n].what, What::Tool { .. }) && known[n].is_none() && items[n].line >= held.start;
        let same_reply = (0..before).rev().take_while(|n| matches!(items[*n].what, What::Tool { .. }));
        if live.kind == "tool" && !is_known && Instant::now() < until && same_reply.into_iter().any(sibling) {
            drop(held);
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let added = complete(repo, &held, &evs, &known, 0..before, true)?;
        let next = match &added.stuck {
            Some(e) => {
                log(e);
                held.start
            }
            None => next_line(repo, &held, &known, at.map_or(before, |n| n + 1)),
        };
        return Ok(Placed {
            next,
            known: is_known,
            source_id: live.source_id,
            turn: live.turn,
            refused: added.refused,
            held: Some(held),
        });
    }
}

impl Placed {
    /// `data` with what the source calls the step.
    pub fn tag(&self, mut data: Value) -> Value {
        for (k, v) in [("source_id", &self.source_id), ("turn", &self.turn)] {
            if let Some(v) = v {
                data[k] = json!(v);
            }
        }
        data
    }

    pub fn settle(&self, repo: &Repo) -> Result<()> {
        self.held.as_ref().map_or(Ok(()), |h| h.settle(repo, self.next))
    }

    /// Count the tokens of the history so far; those of the turn that is going on belong to the branch checked out.
    pub fn count(&self, repo: &Repo) -> Result<usize> {
        let Some(held) = &self.held else { return Ok(0) };
        let evs = so_far(repo, &held.session)?;
        count_main(repo, held, &evs, held.items(), true)
    }

    /// The agent's reply is in the journal since the last prompt.
    pub fn has_reply(&self, repo: &Repo, session: &str, text: &str) -> Result<bool> {
        let text = Words::new(repo)?.of(text);
        let evs = so_far(repo, session)?;
        let turn = evs.iter().rev().take_while(|(_, e)| e.kind != "prompt");
        Ok(turn.into_iter().any(|(_, e)| e.kind == "message" && text_of(e) == text))
    }
}

/// How many of the steps are of turns that ended.
fn ended(items: &[Item]) -> usize {
    let last = |f: fn(&What) -> bool| items.iter().rposition(|i| f(&i.what));
    let stop = last(|w| matches!(w, What::Stop { .. }));
    match (stop, last(|w| matches!(w, What::Prompt(_)))) {
        (Some(s), p) if p < Some(s) => items.len(),
        (Some(s), _) => s + 1,
        (None, _) => 0,
    }
}

/// How many steps of turns that ended the history in `path` has and the journal (`evs`) lacks, from line `start` on: what
/// `spruce journal resync` would add. The session is not held and nothing is written. `None`: not a history read here.
pub fn missing_steps(repo: &Repo, evs: &Events, path: &Path, text: &str, start: usize) -> Result<Option<usize>> {
    let lines = whole_lines(text);
    let Some(history) = Format::of(&lines).and_then(|f| f.read(path, &lines)) else { return Ok(None) };
    let known = matched(evs, &history.items, &Words::new(repo)?);
    let there = known.iter().zip(&history.items).take(ended(&history.items));
    let missing = |(k, i): &(&Option<usize>, &Item)| k.is_none() && i.line >= start && event_of(repo, i).is_some();
    Ok(Some(there.filter(missing).count()))
}

/// What to import.
#[derive(Clone, Copy, PartialEq)]
pub enum Part {
    /// All that is new; the hook that asks is of a step after it.
    New,
    /// What is new of the turns that ended: the steps of the one that is going on come with their hooks.
    Ended,
    /// Also what was read before (`spruce journal resync`).
    Whole,
}

/// Complete the journal from the session's history and count its tokens; returns the number of events added.
pub fn import(repo: &Repo, session: &str, path: Option<&Path>, part: Part) -> Result<usize> {
    let mut held = hold(repo, session, path, part == Part::Whole)?;
    if held.history.is_none() {
        return Ok(0);
    }
    if part == Part::Whole {
        held.start = 0;
    }
    let evs = so_far(repo, &held.session)?;
    let items = held.items();
    let known = matched(&evs, items, &Words::new(repo)?);
    let end = match part {
        Part::Ended => ended(items),
        _ => items.len(),
    };
    let mut added = complete(repo, &held, &evs, &known, 0..end, part == Part::New)?;
    let evs = so_far(repo, &held.session)?;
    added.events += count_main(repo, &held, &evs, &items[..end], part == Part::New)?;
    if let Some(e) = added.stuck {
        return Err(e);
    }
    held.settle(repo, next_line(repo, &held, &vec![None; items.len()], end))?;
    added.refused.map_or(Ok(added.events), Err)
}

fn count_main(repo: &Repo, held: &Held, evs: &Events, items: &[Item], just_now: bool) -> Result<usize> {
    let Some((format, _)) = &held.history else { return Ok(0) };
    let branches = Branches::new(repo, evs, items);
    let current = repo.current_branch().filter(|b| just_now && *b != repo.main);
    let last = items.iter().rfind(|i| i.turn.is_some()).and_then(|i| i.turn.clone());
    let mut known: HashMap<Option<String>, Option<String>> = HashMap::new();
    let mut branch = |i: &Item| {
        let of = || branches.of_turn(i.turn.as_deref()).or(current.clone().filter(|_| i.turn == last));
        known.entry(i.turn.clone()).or_insert_with(of).clone()
    };
    count(repo, &held.session, format.agent(), MAIN_STREAM, evs, items, &mut branch)
}

/// Record what the history used beyond what the journal has of this stream; when what the journal has is not a part of
/// it (a turn found its branch since, or was counted by an older spruce), the whole of it anew.
fn count(
    repo: &Repo,
    session: &str,
    agent: &str,
    stream: &str,
    evs: &Events,
    items: &[Item],
    branch: &mut dyn FnMut(&Item) -> Option<String>,
) -> Result<usize> {
    let pricing = crate::pricing::of(repo);
    let (mut rows, mut last): (Vec<Row>, Option<String>) = (vec![], None);
    for i in items {
        let What::Usage(u) = &i.what else { continue };
        let tier = pricing.tier(&u.model, &json!({ "speed": u.fast.then_some("fast") }), &u.request);
        let row = Row { model: u.model.clone(), tier, branch: branch(i), tokens: u.tokens, missing: u.missing.clone() };
        merge_row(&mut rows, row);
        last = i.time.clone().or(last);
    }
    let counted = stream_rows(evs, stream).unwrap_or_default();
    // a history with no counts at all is no reason to forget those there are
    if rows.is_empty() || canon(&rows) == canon(&counted) {
        return Ok(0);
    }
    let (reset, rows) = match rows_beyond(&rows, &counted) {
        // (what a prune took was counted: this is all of it once more, not something new)
        Some(new) => (counted.is_empty() && usage::was_pruned(repo, session, stream), new),
        None => (true, rows),
    };
    let on = rows.iter().rev().find_map(|r| r.branch.clone()).unwrap_or_else(|| repo.main.clone());
    record_rows(repo, agent, session, stream, reset, rows, last, Some(on))
}

/// Count the history of a subagent as a stream of its own; `None`: not a history read here.
pub fn count_subagent(repo: &Repo, session: &str, path: &Path, live: bool) -> Result<Option<usize>> {
    let path = best_file(path);
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(Some(0)) };
    let lines = whole_lines(&text);
    let Some((format, h)) = Format::of(&lines).and_then(|f| Some((f, f.read(&path, &lines)?))) else {
        return Ok(None);
    };
    let evs = so_far(repo, session)?;
    let stream = path.to_string_lossy();
    // later, the branch it worked for is the one it was counted for first, or that of the turn it ran in
    let before = stream_rows(&evs, &stream).unwrap_or_default().into_iter().find_map(|r| r.branch);
    let current = repo.current_branch().filter(|b| live && *b != repo.main);
    let told = evs.iter().find(|(_, e)| e.kind == "subagent.stop" && e.data["transcript"] == *stream);
    let turn = told.and_then(|(_, e)| e.branch.clone()).filter(|b| *b != repo.main);
    let on = before.or(current).or(turn);
    count(repo, session, format.agent(), &stream, &evs, &h.items, &mut |_| on.clone()).map(Some)
}

/// Whether `path` holds a history of this session that spruce reads: its format, else why not. `agent` is the one the
/// journal has the session of.
pub fn check(session: &str, agent: Option<&str>, path: &Path) -> Result<Option<Format>> {
    let path = best_file(path);
    let shown = path.display();
    let bytes = std::fs::read(&path)
        .map_err(|e| Error::new(USAGE, "no_transcript", format!("cannot read the transcript {shown}: {e}")))?;
    let text = String::from_utf8_lossy(&bytes);
    let lines = whole_lines(&text);
    let Some(format) = Format::of(&lines) else {
        if lines.is_empty() {
            return Ok(None);
        }
        let known = "Claude Code, Codex, Antigravity and Pi";
        let why = format!("{shown} is not a session history spruce can read (it reads those of {known})");
        return Err(Error::new(USAGE, "unsupported_transcript", why));
    };
    if let Some(agent) = agent.filter(|a| *a != format.agent()) {
        let why = format!("{shown} is a history of {}, and session {session} was recorded by {agent}", format.agent());
        return Err(Error::new(USAGE, "wrong_transcript", why));
    }
    let bare = journal_store::split(session).1;
    match format.read(&path, &lines).and_then(|h| h.session) {
        Some(s) if journal::sanitize_session(&s) != bare => {
            let why = format!("{shown} is the history of session {s}, not of {session}");
            Err(Error::new(USAGE, "wrong_transcript", why))
        }
        _ => Ok(Some(format)),
    }
}

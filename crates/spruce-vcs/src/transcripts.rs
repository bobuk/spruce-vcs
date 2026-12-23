//! Token usage read from Claude Code transcripts into the journal's `usage` events, and `journal resync` of every agent
//! (the histories of the others are read by `crate::native`).

use crate::agent;
use crate::agents::{self, history::Format};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::journal::{self, is_system_text, load_state as journal_state, sessions, try_push_journals};
use spruce_vcs_core::usage::{
    MAIN_STREAM, Pricing, Row, Tokens, canon, merge_row, record_rows, stream_of, stream_rows,
};
use spruce_vcs_core::{Out, Repo, journal_store};
use std::path::{Path, PathBuf};

const AGENT: &str = "claude-code";
/// Message ids remembered between flushes (one assistant message spans several transcript lines).
const SEEN_MAX: usize = 64;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
struct State {
    /// Tokens already counted per message id.
    seen: Vec<(String, Tokens)>,
    /// The task branch the current turn works on (it can start mid-turn).
    turn_branch: Option<String>,
    /// When the current turn's prompt was typed (ms).
    turn_start: Option<i64>,
    /// How many lines of the transcript are counted (`None`: an older spruce wrote this).
    lines: Option<usize>,
    /// An event with new counts was about to be written: whether the journal has it, only the journal knows.
    writing: bool,
}

impl State {
    /// What is counted ends where the lines from `start` on begin.
    fn goes_on_at(&self, start: usize) -> bool {
        !self.writing && self.lines.is_none_or(|n| n == start)
    }
}

fn state_path(repo: &Repo, session: &str) -> Result<PathBuf> {
    Ok(repo.spruce_dir()?.join(format!("usage-{}.json", journal_store::split(session).1)))
}

fn load_state(repo: &Repo, session: &str) -> Option<State> {
    let text = std::fs::read_to_string(state_path(repo, session).ok()?).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_state(repo: &Repo, session: &str, st: &State) -> Result<()> {
    journal::write_atomic(&state_path(repo, session)?, serde_json::to_string(st)?.as_bytes())?;
    Ok(())
}

fn git_branch(j: &Value) -> Option<String> {
    j["gitBranch"].as_str().filter(|b| !b.is_empty() && *b != "HEAD").map(String::from)
}

pub(crate) fn is_prompt_line(j: &Value) -> bool {
    j["type"] == "user"
        && !j["isSidechain"].as_bool().unwrap_or(false)
        && agent::user_text(j).is_some_and(|t| !t.trim().is_empty() && !is_system_text(&t))
}

/// The task branch the journal saw work on between two times (ms; `None`: open end), for turns whose transcript
/// lines carry no branch (`gitBranch: HEAD`, e.g. a detached worktree). Usage events are left out: they are
/// derived from transcripts.
type BranchAt<'a> = &'a dyn Fn(i64, Option<i64>) -> Option<String>;

pub(crate) fn journal_branches(evs: &[(String, journal::Event)], main: &str) -> Vec<(i64, String)> {
    evs.iter()
        .map(|(_, e)| e)
        .filter(|e| e.kind != "usage")
        .filter_map(|e| e.branch.clone().filter(|b| b != main).map(|b| (spruce_vcs_core::util::ts_ms(&e.time), b)))
        .collect()
}

pub(crate) fn branch_in(marks: &[(i64, String)], from: i64, to: Option<i64>) -> Option<String> {
    marks.iter().find(|(t, _)| *t >= from && to.is_none_or(|to| *t < to)).map(|(_, b)| b.clone())
}

/// Sum the usage of transcript lines into rows. A turn (prompt to prompt) is attributed to the first task
/// branch any of its lines was on: a prompt typed on main belongs to the branch its turn went on to start. A turn
/// with no branch in the transcript takes the branch the journal saw work on during the turn.
fn tally(
    lines: &[&str],
    st: &mut State,
    pricing: &Pricing,
    main: &str,
    turns: bool,
    branch_at: BranchAt,
) -> (Vec<Row>, Option<String>) {
    let (mut rows, mut pending, mut last): (Vec<Row>, Vec<Row>, Option<String>) = (vec![], vec![], None);
    let settle = |rows: &mut Vec<Row>, pending: &mut Vec<Row>, st: &State, end: Option<i64>| {
        let turn = st.turn_branch.clone().or_else(|| {
            let quiet = pending.iter().all(|r| r.branch.is_none());
            st.turn_start.filter(|_| quiet).and_then(|from| branch_at(from, end))
        });
        for mut r in pending.drain(..) {
            if turn.is_some() {
                r.branch = turn.clone();
            }
            merge_row(rows, r);
        }
    };
    for line in lines {
        let Ok(j) = serde_json::from_str::<Value>(line) else { continue };
        if turns && is_prompt_line(&j) {
            let at = j["timestamp"].as_str().map(spruce_vcs_core::util::ts_ms);
            settle(&mut rows, &mut pending, st, at);
            st.turn_branch = None;
            st.turn_start = at;
        }
        if st.turn_branch.is_none() {
            st.turn_branch = git_branch(&j).filter(|b| b != main);
        }
        let u = &j["message"]["usage"];
        let model = j["message"]["model"].as_str().unwrap_or("");
        if j["type"] != "assistant" || !u.is_object() || model.is_empty() || model.starts_with('<') {
            continue;
        }
        let now = Tokens::from_usage(u);
        let id = j["message"]["id"].as_str().or(j["requestId"].as_str()).unwrap_or("");
        let delta = match st.seen.iter_mut().find(|(k, _)| !id.is_empty() && k == id) {
            Some((_, seen)) => now.take_new(seen),
            None => {
                if !id.is_empty() {
                    st.seen.push((id.to_string(), now));
                    if st.seen.len() > SEEN_MAX {
                        st.seen.remove(0);
                    }
                }
                Tokens { requests: 1, ..now }
            }
        };
        if delta == Tokens::default() {
            continue;
        }
        let tier = pricing.tier(model, u, &now);
        let missing = Tokens::missing_in(u);
        pending.push(Row { model: model.to_string(), tier, branch: git_branch(&j), tokens: delta, missing });
        last = j["timestamp"].as_str().map(String::from).or(last);
    }
    settle(&mut rows, &mut pending, st, None);
    (rows, last)
}

/// Count the usage in new lines of the session transcript (`lines[start..]`); reading from the start recounts
/// the whole session. So does a count that does not go on where the last one ended, because that one was killed: the
/// new event then replaces what the journal has, and nothing is lost or counted twice. Called by `read_transcript` under
/// its lock. Returns the number of events added.
pub fn import_transcript(repo: &Repo, session: &str, lines: &[&str], start: usize) -> Result<usize> {
    let pricing = crate::pricing::of(repo);
    let known = load_state(repo, session).filter(|st| start > 0 && st.goes_on_at(start));
    let reset = known.is_none();
    let start = if reset { 0 } else { start.min(lines.len()) };
    let mut st = known.unwrap_or_default();
    let evs = agent::so_far(repo, session).unwrap_or_default();
    let marks = journal_branches(&evs, &repo.main);
    let at = |from: i64, to: Option<i64>| branch_in(&marks, from, to);
    let (rows, last) = tally(&lines[start..], &mut st, &pricing, &repo.main, true, &at);
    st.lines = Some(lines.len());
    let nothing_new = if reset {
        canon(&rows) == canon(stream_rows(&evs, MAIN_STREAM).as_deref().unwrap_or_default())
    } else {
        rows.is_empty()
    };
    let mut added = 0;
    if !nothing_new {
        save_state(repo, session, &State { writing: true, ..State::default() })?;
        added = record_rows(repo, AGENT, session, MAIN_STREAM, reset, rows, last, st.turn_branch.clone())?;
    }
    save_state(repo, session, &st)?;
    Ok(added)
}

/// Count a subagent transcript as a whole (its stream replaces what it recorded before). `live`: called from
/// the hook, so the current branch is the one the subagent worked for.
pub fn import_subagent(repo: &Repo, session: &str, path: &Path, live: bool) -> Result<usize> {
    if let Some(added) = crate::native::count_subagent(repo, session, path, live)? {
        return Ok(added);
    }
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(0) };
    let lines: Vec<&str> = text.lines().collect();
    let mut st = State::default();
    let (mut rows, last) = tally(&lines, &mut st, &crate::pricing::of(repo), &repo.main, false, &|_, _| None);
    let current = repo.current_branch().filter(|b| live && *b != repo.main);
    if let Some(b) = &current {
        rows.iter_mut().filter(|r| r.branch.as_deref().is_none_or(|x| x == repo.main)).for_each(|r| {
            r.branch = Some(b.clone());
        });
    }
    let stream = path.to_string_lossy().into_owned();
    let evs = agent::so_far(repo, session).unwrap_or_default();
    let before = stream_rows(&evs, &stream);
    if canon(&rows) == canon(before.as_deref().unwrap_or_default()) {
        return Ok(0);
    }
    record_rows(repo, AGENT, session, &stream, true, rows, last, current)
}

/// The subagent transcripts a session's events mention.
fn subagent_paths(evs: &[(String, journal::Event)]) -> Vec<String> {
    let mut paths: Vec<String> = vec![];
    for (_, e) in evs {
        let p = match e.kind.as_str() {
            "subagent.stop" => e.data["transcript"].as_str(),
            "usage" => Some(stream_of(e)).filter(|s| *s != MAIN_STREAM),
            _ => None,
        };
        if let Some(p) = p
            && !paths.iter().any(|x| x == p)
        {
            paths.push(p.to_string());
        }
    }
    paths
}

/// Recount every subagent transcript a session mentions (for `spruce journal resync`).
pub fn resync_subagents(repo: &Repo, session: &str) -> Result<usize> {
    let paths = subagent_paths(&journal::read_events(repo, session)?);
    let mut added = 0;
    for p in paths {
        added += import_subagent(repo, session, Path::new(&p), false)?;
    }
    Ok(added)
}

/// What `journal resync` can do for a session.
enum Source {
    /// The history is here and spruce reads it.
    Known(PathBuf),
    /// Not: (a word for programs, why).
    Not(String, String),
}

/// The transcript of a session the journal knows of, checked before anything is changed.
fn source(repo: &Repo, session: &str, given: Option<&Path>) -> Result<Source> {
    let agent = agent::agent_of(repo, session)?;
    let adapter = agent.as_deref().and_then(agents::of_journal);
    if let Some(a) = adapter.filter(|a| !a.history) {
        let why = format!("spruce does not read the session history of {}", a.title);
        return Ok(Source::Not("unsupported_transcript".into(), why));
    }
    let Some(path) = given.map(Path::to_path_buf).or(journal_state(repo, session).transcript.map(PathBuf::from)) else {
        return Ok(Source::Not(
            "no_transcript".into(),
            "this session's transcript path is unknown; pass --transcript".into(),
        ));
    };
    if !path.exists() {
        return Ok(Source::Not("no_transcript".into(), format!("the transcript is not here: {}", path.display())));
    }
    match crate::native::check(session, agent.as_deref(), &path) {
        Ok(_) => Ok(Source::Known(path)),
        Err(e) => Ok(Source::Not(e.slug.clone(), e.message.clone())),
    }
}

/// Re-read a session's transcript from the start and add the steps the journal lacks; recount the session's token usage
/// (main transcript and subagent transcripts).
pub fn resync_cmd(repo: &Repo, session: Option<String>, transcript: Option<PathBuf>, all: bool) -> Result<Out> {
    if all {
        let (mut rows, mut human, mut total) = (vec![], String::new(), 0);
        for (s, _) in sessions(repo)? {
            // a session of another journal source stays as it is
            let closed = journal_store::appendable(repo, &s).is_err();
            let from = if closed {
                Source::Not("other_source".into(), "not in the active journal source".into())
            } else {
                source(repo, &s, None)?
            };
            let mut row = json!({ "session": s, "source": journal_store::source_of(repo, &s), "added": 0,
                                  "skipped": true, "agent": agent::agent_of(repo, &s)? });
            let told = match from {
                Source::Known(path) => {
                    let added = resync_one(repo, &s, &path)?;
                    total += added;
                    row["added"] = json!(added);
                    row["skipped"] = json!(false);
                    format!("{added} added")
                }
                Source::Not(reason, why) => {
                    row["reason"] = json!(reason);
                    row["message"] = json!(why);
                    why
                }
            };
            human.push_str(&format!("{s}  {told}\n"));
            rows.push(row);
        }
        let pushed = try_push_journals(repo)?;
        return Ok(Out::new(
            human + &format!("added {total} event(s)"),
            json!({ "sessions": rows, "added": total, "journal": pushed }),
        )
        .next("spruce usage"));
    }
    let s = journal::resolve_session(repo, session)?;
    journal_store::appendable(repo, &s)?;
    let path = match source(repo, &s, transcript.as_deref())? {
        Source::Known(path) => path,
        Source::Not(slug, why) => return Err(Error::new(USAGE, &slug, why)),
    };
    let added = resync_one(repo, &s, &path)?;
    let pushed = try_push_journals(repo)?;
    Ok(Out::new(
        format!("added {added} event(s) to {s}"),
        json!({ "session": s, "source": journal_store::source_of(repo, &s), "added": added, "journal": pushed,
                "agent": agent::agent_of(repo, &s)?, "transcript": path }),
    )
    .next(format!("spruce usage --session {s}")))
}

fn resync_one(repo: &Repo, s: &str, path: &Path) -> Result<usize> {
    let agent = agent::agent_of(repo, s)?;
    let native = match crate::native::check(s, agent.as_deref(), path)? {
        Some(f) => f != Format::Claude,
        None => agent.is_some_and(|a| a != AGENT),
    };
    let added = if native {
        crate::native::import(repo, s, Some(path), crate::native::Part::Whole)?
    } else {
        agent::reread_transcript(repo, s, Some(path))?
    };
    Ok(added + resync_subagents(repo, s)?)
}

/// What the transcripts have that the journal lacks, for `spruce doctor`.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Missing {
    /// Steps of turns that ended.
    pub steps: usize,
    /// Subagents that finished and whose work is not counted, or not all of it.
    pub subagents: usize,
    /// Sessions with either.
    pub sessions: usize,
    /// Sessions that were looked at.
    pub checked: usize,
    /// Sessions of this worktree that could not be: their history is gone or not one spruce reads, or time ran out.
    pub unavailable: usize,
    /// Sessions of other worktrees and clones, and of other journal sources: nothing is known of them here.
    pub elsewhere: usize,
}

/// Count what `spruce journal resync --all` would add, by the same rules and without adding it: only sessions this
/// worktree knows the history of. After `until` the rest counts as unavailable.
pub fn missing(repo: &Repo, until: std::time::Instant) -> Result<Missing> {
    let mut out = Missing::default();
    let mut ours = vec![];
    for (s, _) in sessions(repo)? {
        let st = journal_state(repo, &s);
        // (a session is bound to its source by its first hook here)
        if st.source.is_none() && st.transcript.is_none() || journal_store::appendable(repo, &s).is_err() {
            out.elsewhere += 1;
        } else {
            ours.push((s, st));
        }
    }
    let names: std::collections::HashSet<&str> = ours.iter().map(|(s, _)| s.as_str()).collect();
    let all = journal::all_events_where(repo, |s, _| names.contains(s))?;
    for (s, st) in &ours {
        let found = all.iter().find(|(name, _)| name == s);
        let one = match found {
            Some((_, evs)) if std::time::Instant::now() < until => missing_in(repo, s, st, evs),
            _ => None,
        };
        let Some((steps, subagents, whole)) = one else {
            out.unavailable += 1;
            continue;
        };
        if whole {
            out.checked += 1;
        } else {
            out.unavailable += 1;
        }
        out.steps += steps;
        out.subagents += subagents;
        out.sessions += usize::from(steps + subagents > 0);
    }
    Ok(out)
}

/// (steps, subagents, everything could be read) of one session; `None`: its history cannot be read.
fn missing_in(
    repo: &Repo,
    session: &str,
    st: &journal::State,
    evs: &[(String, journal::Event)],
) -> Option<(usize, usize, bool)> {
    let mut evs = evs.to_vec();
    evs.extend(spruce_vcs_core::journal_spool::waiting(repo, session).into_iter().map(|e| (String::new(), e)));
    let hooked = |a: &&str| *a == AGENT || agents::of_journal(a).is_some();
    let agent = evs.iter().map(|(_, e)| e.agent.as_str()).find(hooked);
    if agent.and_then(agents::of_journal).is_some_and(|a| !a.history) {
        return None;
    }
    let path = agents::history::best_file(Path::new(st.transcript.as_deref()?));
    let format = crate::native::check(session, agent, &path).ok()?;
    let text = String::from_utf8_lossy(&std::fs::read(&path).ok()?).into_owned();
    // what safe mode refused before this line would be refused again: it is not something resync adds
    let start = if repo.is_safe() { st.transcript_lines } else { 0 };
    let steps = match format {
        Some(Format::Claude) | None if agent.is_none_or(|a| a == AGENT) => {
            agent::missing_steps(repo, &evs, &text, start).ok()?
        }
        _ => crate::native::missing_steps(repo, &evs, &path, &text, start).ok()??,
    };
    let (mut subagents, mut whole) = (0, true);
    for p in subagent_paths(&evs) {
        match subagent_tokens(repo, Path::new(&p)) {
            // (which branch it was for may be told anew later: the tokens say whether all of it is counted)
            Some(used) => {
                let rows = stream_rows(&evs, &p).unwrap_or_default();
                subagents += usize::from(used > rows.iter().map(|r| r.tokens.total()).sum());
            }
            None => whole = false,
        }
    }
    Some((steps, subagents, whole))
}

/// All tokens in the transcript of a subagent.
fn subagent_tokens(repo: &Repo, path: &Path) -> Option<u64> {
    let path = agents::history::best_file(path);
    let text = std::fs::read_to_string(&path).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    if let Some(h) = Format::of(&lines).and_then(|f| f.read(&path, &lines)) {
        let used = |i: &agents::history::Item| match &i.what {
            agents::history::What::Usage(u) => u.tokens.total(),
            _ => 0,
        };
        return Some(h.items.iter().map(used).sum());
    }
    let pricing = crate::pricing::of(repo);
    let (rows, _) = tally(&lines, &mut State::default(), &pricing, &repo.main, false, &|_, _| None);
    Some(rows.iter().map(|r| r.tokens.total()).sum())
}

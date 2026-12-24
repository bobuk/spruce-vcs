//! Trajectory metrics of agent Runs from the journal (decision "trajectory events"): what an agent did with its
//! tool calls, never what the calls said.
//!
//! A program that runs an agent writes two kinds of events into the Run's session, with no snapshot:
//! - `call`: one tool call, written once when it ends (or when its turn ends without it);
//! - `model`: one model request the agent reported, with its fixed tokens (system prompt + tool schemas) when the
//!   agent gives them apart.
//!
//! Both carry `data.trajectory` (see [`Call`] and [`Request`]): the format, the actual agent family and model, and
//! only counts, kinds, flags and a hash of the file. No prompt, argument, path, output or file content goes in, so
//! the statistics computed here carry none either. Other event kinds are not touched: history, step numbers and
//! restore stay as they are. Older journals have no such events; their sessions count as not covered, nothing is
//! guessed for them.
//!
//! Metrics of a group of Runs (one family and model):
//! - edit → read: successful edits of a known file followed, as the very next call in start order within the same
//!   Run, by a read of the same file; `n` is the number of such successful edits, `hits` the pairs;
//! - timeouts: calls that timed out, calls with an explicit limit, explicitly unlimited calls, calls whose limit is
//!   unknown (a missing limit is unknown);
//! - result bytes: median and p90 of the UTF-8 size of each call's result, empty results as 0, unknown sizes left
//!   out; quantiles over the pooled calls, index `round((n - 1) * q)` of the sorted values;
//! - fixed tokens: median over the model requests that reported them apart, never derived from totals or cache reads.

use crate::journal::Event;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The format of `data.trajectory` this build writes and reads; newer events are skipped as unreadable.
pub const FORMAT: u32 = 1;
/// Event kind of one tool call.
pub const CALL: &str = "call";
/// Event kind of one model request.
pub const MODEL: &str = "model";
/// The family of events that name none.
pub const UNKNOWN_FAMILY: &str = "unknown";

/// The time limit a call ran under.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    /// The call named a time limit.
    Limited,
    /// The call said it has no time limit.
    Unlimited,
    /// Nothing said: a missing limit alone is unknown.
    #[default]
    Unknown,
}

/// `data.trajectory` of a `call` event.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub format: u32,
    pub family: String,
    /// `None`: the model is not known (its own group).
    #[serde(default)]
    pub model: Option<String>,
    /// The call's id from the agent: repeated events of one id are one call.
    pub id: String,
    /// The order the call started in its session, from 1.
    pub start: u64,
    /// The kind of the call: `read`, `edit`, `delete`, `move`, `search`, `execute`, `fetch`, `think`, `other`.
    pub op: String,
    /// [`file_identity`] of the file it works on, when it names one.
    #[serde(default)]
    pub file: Option<String>,
    /// The call ended (completed or failed); `false` when its turn ended first.
    #[serde(default)]
    pub done: bool,
    /// It succeeded; `None` when it did not end.
    #[serde(default)]
    pub ok: Option<bool>,
    /// It ended by its time limit; `None` when not known.
    #[serde(default)]
    pub timed_out: Option<bool>,
    #[serde(default)]
    pub limit: Limit,
    /// UTF-8 bytes of its result; `None` when not known.
    #[serde(default)]
    pub bytes: Option<u64>,
}

/// `data.trajectory` of a `model` event.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub format: u32,
    pub family: String,
    #[serde(default)]
    pub model: Option<String>,
    /// System prompt plus tool schema tokens, only when the agent reported them apart.
    #[serde(default)]
    pub fixed_tokens: Option<u64>,
}

/// The identity of a file a call works on: the first 16 hex digits of the SHA-256 of its path relative to `root`,
/// with `.` and `..` resolved and `/` as the separator. The path itself never goes into the journal.
pub fn file_identity(root: &std::path::Path, path: &std::path::Path) -> String {
    use sha2::Digest;
    let rel = path.strip_prefix(root).unwrap_or(path);
    let mut parts: Vec<String> = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::CurDir | std::path::Component::RootDir | std::path::Component::Prefix(_) => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(p) => parts.push(p.to_string_lossy().replace('\\', "/")),
        }
    }
    let digest = sha2::Sha256::digest(parts.join("/").as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// The trajectory statistics of one Run's session: the counts and the samples a pooled quantile needs.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct RunStats {
    pub session: String,
    /// `data.run` of its events.
    #[serde(default)]
    pub run: Option<u64>,
    pub family: String,
    #[serde(default)]
    pub model: Option<String>,
    /// The time of the session's first event.
    pub started: String,
    /// Distinct calls.
    pub calls: u64,
    /// Successful edits of a known file: the edit → read denominator.
    pub edits: u64,
    /// Of them, followed at once by a read of the same file.
    pub edit_reads: u64,
    pub timed_out: u64,
    pub limited: u64,
    pub unlimited: u64,
    pub limit_unknown: u64,
    /// Result sizes of the calls that reported one, sorted.
    pub result_bytes: Vec<u64>,
    /// Model requests reported.
    pub requests: u64,
    /// Fixed tokens of the requests that reported them apart, sorted.
    pub fixed_tokens: Vec<u64>,
    /// Trajectory events that could not be read (bad data, a newer format): left out.
    pub skipped: u64,
}

fn trajectory_of<T: serde::de::DeserializeOwned>(e: &Event) -> Option<T> {
    let v = e.data.get("trajectory")?;
    let format = v.get("format").and_then(Value::as_u64)?;
    if format == 0 || format > u64::from(FORMAT) {
        return None;
    }
    serde_json::from_value(v.clone()).ok()
}

/// The statistics of one session's events, oldest first; `None` when it has no trajectory event (an older journal,
/// or a family that reports no calls).
pub fn run_stats(session: &str, events: &[Event]) -> Option<RunStats> {
    let mut calls: BTreeMap<String, Call> = BTreeMap::new();
    let mut s = RunStats { session: session.to_string(), ..Default::default() };
    let mut who: Option<(String, Option<String>)> = None;
    let mut any = false;
    for e in events {
        if e.kind != CALL && e.kind != MODEL {
            continue;
        }
        if e.data.get("trajectory").is_none() {
            continue;
        }
        any = true;
        if s.run.is_none() {
            s.run = e.data.get("run").and_then(Value::as_u64);
        }
        if e.kind == CALL {
            let Some(c) = trajectory_of::<Call>(e).filter(|c| !c.id.is_empty() && c.start > 0) else {
                s.skipped += 1;
                continue;
            };
            who.get_or_insert_with(|| (c.family.clone(), c.model.clone()));
            match calls.get_mut(&c.id) {
                Some(old) => merge(old, c),
                None => {
                    calls.insert(c.id.clone(), c);
                }
            }
        } else {
            let Some(r) = trajectory_of::<Request>(e) else {
                s.skipped += 1;
                continue;
            };
            who.get_or_insert_with(|| (r.family.clone(), r.model.clone()));
            s.requests += 1;
            s.fixed_tokens.extend(r.fixed_tokens);
        }
    }
    if !any {
        return None;
    }
    s.started = events.first().map(|e| e.time.clone()).unwrap_or_default();
    let (family, model) = who.unwrap_or_default();
    s.family = if family.trim().is_empty() { UNKNOWN_FAMILY.to_string() } else { family };
    s.model = model.filter(|m| !m.trim().is_empty());
    let mut ordered: Vec<&Call> = calls.values().collect();
    ordered.sort_by(|a, b| a.start.cmp(&b.start).then(a.id.cmp(&b.id)));
    s.calls = ordered.len() as u64;
    for (i, c) in ordered.iter().enumerate() {
        if c.timed_out == Some(true) {
            s.timed_out += 1;
        }
        match c.limit {
            Limit::Limited => s.limited += 1,
            Limit::Unlimited => s.unlimited += 1,
            Limit::Unknown => s.limit_unknown += 1,
        }
        s.result_bytes.extend(c.bytes);
        if c.op == "edit" && c.done && c.ok == Some(true) && c.file.is_some() {
            s.edits += 1;
            if let Some(next) = ordered.get(i + 1)
                && next.op == "read"
                && next.file == c.file
            {
                s.edit_reads += 1;
            }
        }
    }
    s.result_bytes.sort_unstable();
    s.fixed_tokens.sort_unstable();
    Some(s)
}

/// A repeated event of one call: the earliest start, the end once it ended, the newest known facts.
fn merge(old: &mut Call, new: Call) {
    old.start = old.start.min(new.start);
    if new.op != "other" && !new.op.is_empty() {
        old.op = new.op;
    }
    if new.file.is_some() {
        old.file = new.file;
    }
    if new.done || !old.done {
        old.done |= new.done;
        if new.ok.is_some() {
            old.ok = new.ok;
        }
        if new.timed_out.is_some() {
            old.timed_out = new.timed_out;
        }
        if new.bytes.is_some() {
            old.bytes = new.bytes;
        }
    }
    if new.limit != Limit::Unknown {
        old.limit = new.limit;
    }
}

/// The value at index `round((n - 1) * q)` of sorted `values` (as `cm_api::speed::quantile`); `None` when empty.
pub fn quantile(sorted: &[u64], q: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let i = ((sorted.len() - 1) as f64 * q).round() as usize;
    Some(sorted[i.min(sorted.len() - 1)])
}

/// The median and p90 of pooled samples, with their number.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Spread {
    pub n: u64,
    pub median: Option<u64>,
    pub p90: Option<u64>,
}

impl Spread {
    fn of(mut v: Vec<u64>) -> Spread {
        v.sort_unstable();
        Spread { n: v.len() as u64, median: quantile(&v, 0.5), p90: quantile(&v, 0.9) }
    }
}

/// The metrics of one family and model over a set of Runs.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub family: String,
    /// `None`: the model is not known.
    pub model: Option<String>,
    /// Runs with trajectory events.
    pub runs: u64,
    pub calls: u64,
    /// Successful edits of a known file (the sample of `edit_read_rate`).
    pub edits: u64,
    pub edit_reads: u64,
    /// `edit_reads / edits`; `None` with no such edit.
    pub edit_read_rate: Option<f64>,
    pub timed_out: u64,
    pub limited: u64,
    pub unlimited: u64,
    pub limit_unknown: u64,
    pub result_bytes: Spread,
    pub requests: u64,
    /// Over the requests that reported fixed tokens (`n` of them).
    pub fixed_tokens: Spread,
}

/// One group per family and model of `runs`, by family then model (unknown model last).
pub fn summarize<'a>(runs: impl IntoIterator<Item = &'a RunStats>) -> Vec<Group> {
    type Key = (String, bool, String);
    let mut by: BTreeMap<Key, (Group, Vec<u64>, Vec<u64>)> = BTreeMap::new();
    for r in runs {
        let key = (r.family.clone(), r.model.is_none(), r.model.clone().unwrap_or_default());
        let (g, bytes, fixed) = by.entry(key).or_insert_with(|| {
            (Group { family: r.family.clone(), model: r.model.clone(), ..Default::default() }, vec![], vec![])
        });
        g.runs += 1;
        g.calls += r.calls;
        g.edits += r.edits;
        g.edit_reads += r.edit_reads;
        g.timed_out += r.timed_out;
        g.limited += r.limited;
        g.unlimited += r.unlimited;
        g.limit_unknown += r.limit_unknown;
        g.requests += r.requests;
        bytes.extend_from_slice(&r.result_bytes);
        fixed.extend_from_slice(&r.fixed_tokens);
    }
    by.into_values()
        .map(|(mut g, bytes, fixed)| {
            g.edit_read_rate = (g.edits > 0).then_some(g.edit_reads as f64 / g.edits as f64);
            g.result_bytes = Spread::of(bytes);
            g.fixed_tokens = Spread::of(fixed);
            g
        })
        .collect()
}

/// How a group changed from the previous period to the current one; each `None` when a side has no value.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Delta {
    pub runs: i64,
    pub calls: i64,
    /// Percentage points.
    pub edit_read_pp: Option<f64>,
    pub timed_out: i64,
    pub unlimited: i64,
    pub limit_unknown: i64,
    pub result_bytes_median: Option<i64>,
    pub result_bytes_p90: Option<i64>,
    pub fixed_tokens_median: Option<i64>,
}

/// One family and model in both periods.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Compared {
    pub family: String,
    pub model: Option<String>,
    pub current: Option<Group>,
    pub previous: Option<Group>,
    /// `None` when the group is missing in one period.
    pub delta: Option<Delta>,
}

fn diff(a: Option<u64>, b: Option<u64>) -> Option<i64> {
    Some(a? as i64 - b? as i64)
}

/// The delta of `cur` against `prev`.
pub fn delta(cur: &Group, prev: &Group) -> Delta {
    let d = |a: u64, b: u64| a as i64 - b as i64;
    Delta {
        runs: d(cur.runs, prev.runs),
        calls: d(cur.calls, prev.calls),
        // as one fraction, so 2/5 against 0/1 is 40 points exactly
        edit_read_pp: (cur.edits > 0 && prev.edits > 0).then(|| {
            let num = cur.edit_reads as f64 * prev.edits as f64 - prev.edit_reads as f64 * cur.edits as f64;
            num * 100.0 / (cur.edits as f64 * prev.edits as f64)
        }),
        timed_out: d(cur.timed_out, prev.timed_out),
        unlimited: d(cur.unlimited, prev.unlimited),
        limit_unknown: d(cur.limit_unknown, prev.limit_unknown),
        result_bytes_median: diff(cur.result_bytes.median, prev.result_bytes.median),
        result_bytes_p90: diff(cur.result_bytes.p90, prev.result_bytes.p90),
        fixed_tokens_median: diff(cur.fixed_tokens.median, prev.fixed_tokens.median),
    }
}

/// The groups of both periods side by side, in [`summarize`]'s order (the current period's groups first).
pub fn compare(current: Vec<Group>, previous: Vec<Group>) -> Vec<Compared> {
    let key = |g: &Group| (g.family.clone(), g.model.is_none(), g.model.clone().unwrap_or_default());
    let mut by: BTreeMap<(String, bool, String), Compared> = BTreeMap::new();
    for (g, cur) in current.into_iter().map(|g| (g, true)).chain(previous.into_iter().map(|g| (g, false))) {
        let e = by.entry(key(&g)).or_insert_with(|| Compared {
            family: g.family.clone(),
            model: g.model.clone(),
            ..Default::default()
        });
        if cur { e.current = Some(g) } else { e.previous = Some(g) }
    }
    by.into_values()
        .map(|mut c| {
            c.delta = match (&c.current, &c.previous) {
                (Some(a), Some(b)) => Some(delta(a, b)),
                _ => None,
            };
            c
        })
        .collect()
}

#[cfg(test)]
#[path = "journal_trajectory_tests.rs"]
mod tests;

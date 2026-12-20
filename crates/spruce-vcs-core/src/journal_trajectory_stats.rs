//! The trajectory part of `spruce journal stats` ([`crate::journal_trajectory`]): the statistics of every session
//! with trajectory events, and the two periods of `days` days before now, side by side.

use crate::error::Result;
use crate::journal;
use crate::journal_trajectory::{self as t, Compared, RunStats};
use crate::repo::Repo;
use crate::util::ts_ms;
use serde::{Deserialize, Serialize};

/// The period length when none is given.
pub const DEFAULT_DAYS: u32 = 7;

/// One period: `[from, to)` by the time of a session's first event.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Period {
    pub from: String,
    pub to: String,
    /// Sessions that started in it.
    pub sessions: u64,
    /// Of them, with trajectory events.
    pub runs: u64,
}

/// `[now - 2·days, now - days)` and `[now - days, now)`, with their groups compared.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Periods {
    pub days: u32,
    pub current: Period,
    pub previous: Period,
    pub groups: Vec<Compared>,
}

/// The `trajectory` object of `spruce journal stats --json`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Trajectory {
    pub format: u32,
    /// Every session.
    pub sessions: u64,
    /// The sessions with trajectory events, oldest first.
    pub runs: Vec<RunStats>,
    pub periods: Periods,
}

/// The statistics of every session of `repo`, as `(session, first event time in ms, stats)`; a session whose
/// events cannot be read is left out, the others still count.
pub fn sessions(repo: &Repo) -> Result<Vec<(String, i64, Option<RunStats>)>> {
    let all = journal::all_events(repo)?;
    let mut out: Vec<(String, i64, Option<RunStats>)> = all
        .iter()
        .map(|(s, evs)| {
            let events: Vec<journal::Event> = evs.iter().map(|(_, e)| e.clone()).collect();
            let start = events.first().map(|e| ts_ms(&e.time)).unwrap_or(0);
            (s.clone(), start, t::run_stats(s, &events))
        })
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    Ok(out)
}

/// The `trajectory` object of `repo` for periods of `days` before `now_ms`.
pub fn of_repo(repo: &Repo, days: u32, now_ms: i64) -> Result<Trajectory> {
    Ok(of_sessions(&sessions(repo)?, days, now_ms))
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// [`of_repo`] over sessions read already.
pub fn of_sessions(all: &[(String, i64, Option<RunStats>)], days: u32, now_ms: i64) -> Trajectory {
    let span = i64::from(days) * 86_400_000;
    let (mid, from) = (now_ms - span, now_ms - 2 * span);
    let period = |a: i64, b: i64| {
        let inside: Vec<&(String, i64, Option<RunStats>)> = all.iter().filter(|s| s.1 >= a && s.1 < b).collect();
        let runs: Vec<&RunStats> = inside.iter().filter_map(|s| s.2.as_ref()).collect();
        let p = Period { from: iso(a), to: iso(b), sessions: inside.len() as u64, runs: runs.len() as u64 };
        (p, t::summarize(runs))
    };
    let (current, cur) = period(mid, now_ms);
    let (previous, prev) = period(from, mid);
    Trajectory {
        format: t::FORMAT,
        sessions: all.len() as u64,
        runs: all.iter().filter_map(|s| s.2.clone()).collect(),
        periods: Periods { days, current, previous, groups: t::compare(cur, prev) },
    }
}

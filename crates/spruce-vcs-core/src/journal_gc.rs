//! Journals of finished tasks go away by themselves.
//!
//! `[journal]` has two limits for the journals of this clone (`prune_after`, `prune_max_bytes`) and two of their own for
//! the server's (`prune_remote_after`, `prune_remote_max_bytes`, both off until they are set). `spruce status`, `start`,
//! `commit` and `serve` look at most once an hour in all worktrees together ([`due`], [`claim`]: the configuration and
//! one small file) and hand the work to a detached `spruce journal prune --auto`. Everything that takes time (reading
//! journals, weighing them, asking the server) is done there, by one process at a time.
//!
//! The rules are those of [`crate::journal_prune`]. By itself, spruce deletes only sessions with a task, and from this
//! clone only where full journals are sent, and only what the active source's own server has whole at that moment; with
//! `journal.mode = "local"`, which has no server, only with `prune_local = true`. When the server does not answer, nothing
//! goes.
//!
//! ```text
//! <common git dir>/spruce/journal-prune       when the commands last looked (unix seconds)
//! <common git dir>/spruce/journal-prune.lock  held by the prune that runs
//! <common git dir>/spruce/journal-prune.log   what was pruned, one JSON object a line
//! ```

use crate::error::{Error, Result, USAGE};
use crate::journal_prune::{self as prune, Deleted, Keep, Limits, Rules, Side, Space, Verdict};
use crate::journal_store::{self as store, Mode, Store};
use crate::journal_sync::{self as sync, Ask};
use crate::ops::worktree_gc::due_at;
use crate::output::Out;
use crate::repo::Repo;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read as _, Seek as _, Write as _};
use std::path::PathBuf;

const STAMP: &str = "journal-prune";
const LOG: &str = "journal-prune.log";
/// The log is cut to its newer half when it grows past this.
const LOG_MAX: u64 = 512 * 1024;

// ---- settings ----

/// The `prune_*` keys of `[journal]`, read on their own: a bad one stops the background prune and nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Settings {
    here: Limits,
    server: Limits,
    local: bool,
}

impl Settings {
    fn of(config: &toml::Table) -> Result<Settings> {
        let table = config.get("journal").and_then(|j| j.as_table());
        let get = |key: &str| table.and_then(|t| t.get(key));
        let bad = |key: &str, want: &str| {
            Error::new(USAGE, "bad_journal_prune", format!("journal.{key} is not valid: use {want}; nothing is pruned"))
        };
        let age = |key: &str, default: &str| -> Result<Option<i64>> {
            let bad = || bad(key, "an age like \"30d\", or 0 to turn it off");
            let ms = match get(key) {
                None => prune::parse_age(default)?,
                Some(toml::Value::String(s)) => prune::parse_age(s).map_err(|_| bad())?,
                Some(toml::Value::Integer(days)) if *days >= 0 => days.saturating_mul(86_400_000),
                Some(_) => return Err(bad()),
            };
            Ok(Some(ms).filter(|ms| *ms > 0))
        };
        let bytes = |key: &str| match get(key) {
            None => Ok(None),
            Some(v) => match v.as_integer().and_then(|n| u64::try_from(n).ok()) {
                Some(n) => Ok(Some(n).filter(|n| *n > 0)),
                None => Err(bad(key, "a whole number of bytes, or 0 to turn it off")),
            },
        };
        let local = match get("prune_local") {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| bad("prune_local", "true or false"))?,
        };
        Ok(Settings {
            here: Limits { age_ms: age("prune_after", prune::DEFAULT_AGE)?, max_bytes: bytes("prune_max_bytes")? },
            server: Limits { age_ms: age("prune_remote_after", "0")?, max_bytes: bytes("prune_remote_max_bytes")? },
            local,
        })
    }

    /// Some limit applies to where journals go in `mode`.
    fn on(&self, mode: Mode) -> bool {
        match mode {
            Mode::Local => self.local && self.here != Limits::default(),
            _ => self.here != Limits::default() || self.server != Limits::default(),
        }
    }

    fn json(&self) -> Value {
        let secs = |l: &Limits| l.age_ms.unwrap_or(0) / 1000;
        json!({ "prune_after_secs": secs(&self.here), "prune_max_bytes": self.here.max_bytes.unwrap_or(0),
                "prune_local": self.local, "prune_remote_after_secs": secs(&self.server),
                "prune_remote_max_bytes": self.server.max_bytes.unwrap_or(0) })
    }
}

fn spruce_dir(repo: &Repo) -> PathBuf {
    repo.common_dir.join("spruce")
}

// ---- the schedule ----

fn stamp(repo: &Repo) -> std::io::Result<Option<i64>> {
    match std::fs::read_to_string(spruce_dir(repo).join(STAMP)) {
        Ok(s) => Ok(s.trim().parse().ok()),
        Err(e) => Err(e),
    }
}

/// Should a command hand a prune to the background now (`now`: unix seconds)? Cheap: the configuration and one small
/// file; no git process and no look at a journal. The first command in a clone only starts the clock.
pub fn due(repo: &Repo, now: i64) -> bool {
    let on = || Settings::of(&repo.config.raw).is_ok_and(|s| store::mode(repo).is_ok_and(|m| s.on(m)));
    match stamp(repo) {
        Ok(at) => due_at(at, now) && on(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if spruce_dir(repo).is_dir() && on() {
                claim(repo, now);
            }
            false
        }
        Err(_) => false,
    }
}

/// Take this hour's look: `true` for one command only, of all that ask at once in any worktree.
pub fn claim(repo: &Repo, now: i64) -> bool {
    let take = || -> std::io::Result<bool> {
        let path = spruce_dir(repo).join(STAMP);
        let mut f = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(path)?;
        if !crate::safe::hold::try_lock(&f) {
            return Ok(false);
        }
        let mut text = String::new();
        f.read_to_string(&mut text)?;
        if !due_at(text.trim().parse().ok(), now) {
            return Ok(false);
        }
        f.set_len(0)?;
        f.rewind()?;
        f.write_all(format!("{now}\n").as_bytes())?;
        Ok(true)
    };
    take().unwrap_or(false)
}

/// The background prune begins: a point for tests (`gc`, see [`crate::journal_spool::set_faults`]).
#[doc(hidden)]
pub fn started() {
    let _ = crate::journal_spool::fault("gc");
}

// ---- the prune ----

/// How `spruce journal prune --auto` runs.
#[derive(Clone, Copy, Debug, Default)]
pub struct AutoOpts {
    /// Say what would go and why, and change nothing: no journal, no summary, no log and no schedule.
    pub dry_run: bool,
    /// Epoch ms; default: the clock.
    pub now: Option<i64>,
}

/// What became of one side.
#[derive(Default)]
struct Part {
    enabled: bool,
    all: Vec<Verdict>,
    space: Option<Space>,
    /// The server answered (`None`: it was not asked).
    checked: Option<bool>,
    error: Option<Error>,
    done: Deleted,
    /// Something was to be deleted.
    tried: bool,
}

impl Part {
    fn json(&self) -> Value {
        let mut v = self.space.map(|s| s.json()).unwrap_or_else(|| json!({}));
        v["enabled"] = json!(self.enabled);
        v["server_checked"] = json!(self.checked);
        v["error"] = json!(self.error.as_ref().map(|e| json!({ "code": e.slug, "message": e.message })));
        v
    }

    fn outcome(&self) -> String {
        match &self.error {
            Some(e) => format!("failed: {}", e.slug),
            None => prune::outcome(&Ok(()), &self.done),
        }
    }

    fn bytes(&self) -> u64 {
        self.all.iter().filter(|v| v.gone).filter_map(|v| v.bytes).sum()
    }
}

/// `spruce journal prune --auto [--dry-run]`: what the background does.
pub fn auto_cmd(repo: &Repo, o: AutoOpts) -> Result<Out> {
    let now = o.now.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    let settings = Settings::of(&repo.config.raw)?;
    let from = store::active(repo)?;
    let _one = match o.dry_run {
        true => None,
        false => match prune::only_one(repo, std::time::Duration::ZERO)? {
            Some(l) => Some(l),
            None => {
                return Ok(Out::new(
                    "another prune of the journals is running",
                    json!({ "auto": true, "busy": true, "source": from.id(), "dry_run": o.dry_run,
                            "pruned": [], "kept": [] }),
                ));
            }
        },
    };
    let here = prune_here(repo, &from, &settings, o.dry_run, now);
    let server = prune_server(repo, &from, &settings, o.dry_run, now);
    if !o.dry_run && [&here, &server].iter().any(|p| p.tried || p.error.is_some()) {
        let outcome = match (&here.error, &server.error) {
            (None, Some(_)) => server.outcome(),
            (None, None) if here.outcome() == "done" => server.outcome(),
            _ => here.outcome(),
        };
        let sides = [("here", here.all.as_slice()), ("server", server.all.as_slice())];
        note(repo, now, "auto", from.id(), &sides, here.bytes() + server.bytes(), &outcome);
    }
    if !here.done.left.is_empty() {
        return Err(prune::incomplete(&here.done.left).next("spruce journal prune"));
    }
    Ok(report(&from, &settings, &here, &server, o.dry_run))
}

/// The journals of this clone.
fn prune_here(repo: &Repo, from: &Store, s: &Settings, dry_run: bool, now: i64) -> Part {
    let mut p = Part { enabled: s.here != Limits::default(), ..Part::default() };
    let local = matches!(from, Store::Local(_));
    if local && !s.local {
        p.enabled = false;
    }
    if !p.enabled && !dry_run {
        return p;
    }
    let result = (|| -> Result<()> {
        let sends = sync::sends(repo, from, Ask::No);
        p.all = prune::evaluate(repo, from, Rules { side: Side::Here, auto: true, sends });
        let exact = dry_run || s.here.max_bytes.is_some();
        p.space = prune::choose(repo, from, Side::Here, &mut p.all, s.here, now, exact)?;
        // (what an earlier prune began is finished in any case)
        let unfinished = !dry_run && from.unfinished(repo).is_some();
        if !p.all.iter().any(Verdict::goes) {
            p.tried = unfinished;
            return if unfinished { prune::delete_here(repo, from, &mut p.all, &mut p.done) } else { Ok(()) };
        }
        if local && !s.local {
            hold(&mut p.all, "permission", "journal.prune_local is not set");
        } else if !local {
            // only now, and only then: the network is asked when something would go
            let judged: Vec<_> = p.all.iter().map(|v| (v.keep.clone(), v.because, v.bytes)).collect();
            for v in p.all.iter_mut() {
                if v.keep.as_ref().is_some_and(|k| k.kind == "recent") {
                    v.keep = None;
                }
                (v.because, v.bytes) = (None, None);
            }
            match prune::confirm(repo, from, &mut p.all) {
                Ok(asked) => p.checked = asked.then_some(true),
                Err(e) => {
                    for (v, was) in p.all.iter_mut().zip(judged) {
                        (v.keep, v.because, v.bytes) = was;
                    }
                    p.checked = Some(false);
                    hold(&mut p.all, "server_unavailable", "the server that should have it did not answer");
                    p.error = Some(e);
                }
            }
        }
        p.space = prune::choose(repo, from, Side::Here, &mut p.all, s.here, now, true)?;
        p.tried = unfinished || p.all.iter().any(Verdict::goes);
        if dry_run || !p.tried {
            return Ok(());
        }
        prune::save_summaries(repo, from, &mut p.all, now, &mut p.done);
        prune::delete_here(repo, from, &mut p.all, &mut p.done)
    })();
    fail_closed(&mut p, result);
    p
}

/// The journals of the active source's own server.
fn prune_server(repo: &Repo, from: &Store, s: &Settings, dry_run: bool, now: i64) -> Part {
    let mut p = Part { enabled: s.server != Limits::default() && !matches!(from, Store::Local(_)), ..Part::default() };
    if !p.enabled {
        return p;
    }
    let kept_here = match from {
        Store::Project => repo.local_records() || !repo.has_remote(),
        _ => repo.opts.local_records,
    };
    if kept_here {
        // (nothing is exchanged with a server: there is nothing of it to prune)
        p.enabled = false;
        return p;
    }
    let _publication = repo.publication();
    let result = (|| -> Result<()> {
        p.checked = Some(false);
        // (the records of the tasks too: `fetch_server` goes on without them)
        if !from.is_project() && repo.has_remote() {
            repo.fetch()?;
        }
        prune::fetch_server(repo, from)?;
        p.checked = Some(true);
        let sends = sync::sends(repo, from, if dry_run { Ask::Yes } else { Ask::Publishing });
        p.all = prune::evaluate(repo, from, Rules { side: Side::Server, auto: true, sends });
        p.space = prune::choose(repo, from, Side::Server, &mut p.all, s.server, now, true)?;
        p.tried = p.all.iter().any(Verdict::goes);
        if dry_run || !p.tried {
            return Ok(());
        }
        prune::delete_there(repo, from, &mut p.all, now, &mut p.done)
    })();
    fail_closed(&mut p, result);
    p
}

/// Keep what would have gone.
fn hold(all: &mut [Verdict], kind: &'static str, why: &str) {
    all.iter_mut().filter(|v| v.goes()).for_each(|v| v.keep = Some(Keep::new(kind, why)));
}

/// An error: what is not deleted stays, and says so.
fn fail_closed(p: &mut Part, result: Result<()>) {
    if let Err(e) = result {
        for v in p.all.iter_mut().filter(|v| v.goes() && !v.gone) {
            v.keep = Some(Keep::new("failed", format!("the prune failed: {}", e.slug)));
        }
        p.error = Some(e);
    }
}

fn report(from: &Store, s: &Settings, here: &Part, server: &Part, dry_run: bool) -> Out {
    let sides = [("here", here), ("server", server)];
    let verb = if dry_run { "would prune" } else { "pruned" };
    let (mut pruned, mut kept) = (vec![], vec![]);
    let mut human = String::new();
    for (place, p) in sides {
        if !p.enabled && p.all.is_empty() {
            continue;
        }
        let of = if place == "here" { "in this clone" } else { "on the server" };
        let n = p.all.iter().filter(|v| v.goes()).count();
        human.push_str(&format!("{verb} {n} journal session(s) of {} {of}, kept {}\n", from.id(), p.all.len() - n));
        for v in &p.all {
            let mut j = v.json_at(place);
            if v.goes() {
                j["outcome"] = json!(if dry_run { "would_prune" } else { "pruned" });
                human.push_str(&v.line(verb));
                pruned.push(j);
            } else {
                j["outcome"] = json!("kept");
                let why = v.keep.as_ref().map_or("", |k| &k.why);
                human.push_str(&format!("  {:<11} {}  {why}\n", "kept", v.session));
                kept.push(j);
            }
        }
        if let Some(space) = &p.space {
            human.push_str(&format!(
                "  size {}, {} after it{}\n",
                prune::human_size(space.size),
                prune::human_size(space.after),
                match (space.limit, space.excess()) {
                    (None, _) => String::new(),
                    (Some(l), 0) => format!(" (limit {})", prune::human_size(l)),
                    (Some(l), x) => format!(
                        " (limit {}: {} over it belong to sessions that stay)",
                        prune::human_size(l),
                        prune::human_size(x)
                    ),
                }
            ));
        }
        if let Some(e) = &p.error {
            human.push_str(&format!("  not pruned: {}\n", e.message.trim()));
        }
    }
    if human.is_empty() {
        human.push_str("journals are not pruned by themselves here: see journal.prune_after and journal.prune_local\n");
    }
    let still = here.all.iter().filter(|v| v.goes() && v.json()["on_remote"] == true).count();
    let age = s.here.age_ms.map_or("0".to_string(), |ms| format!("{}s", ms / 1000));
    Out::new(
        human,
        json!({ "auto": true, "source": from.id(), "dry_run": dry_run, "remote": server.enabled, "older_than": age,
                "settings": s.json(), "pruned": pruned, "kept": kept, "here": here.json(), "server": server.json(),
                "state_files_removed": here.done.state_files, "still_on_remote": still }),
    )
}

// ---- the record of what was done ----

/// Write down what a prune did: when, in which source, which sessions and why, how many bytes, and how it ended.
/// Nothing of what is in the journals.
pub(crate) fn note(
    repo: &Repo,
    now: i64,
    mode: &str,
    source: &str,
    sides: &[(&str, &[Verdict])],
    bytes: u64,
    outcome: &str,
) {
    let mut kept: BTreeMap<&str, usize> = BTreeMap::new();
    let mut sessions = vec![];
    for (place, all) in sides {
        for v in all.iter() {
            match &v.keep {
                _ if v.gone => sessions.push(v.noted(place)),
                Some(k) => *kept.entry(k.kind).or_default() += 1,
                None => *kept.entry("failed").or_default() += 1,
            }
        }
    }
    let line = json!({ "date": prune::iso(now), "mode": mode, "source": source, "sessions": sessions, "kept": kept,
                       "bytes": bytes, "outcome": outcome })
    .to_string();
    let line = if repo.is_safe() { crate::safe::scrub(&line) } else { line };
    let path = spruce_dir(repo).join(LOG);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX)
        && let Ok(old) = std::fs::read_to_string(&path)
    {
        let half: Vec<&str> = old.lines().collect();
        let _ = crate::journal::write_atomic(&path, (half[half.len() / 2..].join("\n") + "\n").as_bytes());
    }
    let mut open = std::fs::File::options();
    open.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    if let Ok(mut f) = open.open(path) {
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

/// The last line of the record.
fn last_note(repo: &Repo) -> Option<Value> {
    let text = std::fs::read_to_string(spruce_dir(repo).join(LOG)).ok()?;
    text.lines().rev().find_map(|l| serde_json::from_str(l).ok())
}

/// `spruce doctor`: the space journals take (as `spruce journal stats` counts it), and how their pruning is.
pub fn doctor(repo: &Repo, out: &mut Out) {
    let active = store::active_id(repo);
    let mut sources = vec![];
    let (mut size, mut meta) = (0, 0);
    for from in store::all(repo) {
        let (bytes, meta_bytes) = prune::sizes(repo, &from);
        size += bytes;
        meta += meta_bytes;
        sources.push(json!({ "id": from.id(), "active": active.as_deref() == Some(from.id()), "size_bytes": bytes }));
    }
    let summaries = crate::journal_summary::size(repo);
    let settings = Settings::of(&repo.config.raw);
    let last = last_note(repo);
    let mut human = format!("\njournals: {} in journal objects not shared with code", prune::human_size(size));
    if let Some(max) = settings.as_ref().ok().and_then(|s| s.here.max_bytes) {
        human.push_str(&format!(" (limit {})", prune::human_size(max)));
    }
    if summaries > 0 {
        human.push_str(&format!(", {} in summaries of pruned ones", prune::human_size(summaries)));
    }
    if let Err(e) = &settings {
        human.push_str(&format!("\n{}", e.message));
    }
    if let Some(l) = &last {
        let n = l["sessions"].as_array().map_or(0, Vec::len);
        let (date, how) = (l["date"].as_str().unwrap_or(""), l["outcome"].as_str().unwrap_or(""));
        human.push_str(&format!("\nlast journal prune: {date}, {n} session(s), {how}"));
    }
    out.human.push_str(&human);
    if let Value::Object(m) = &mut out.data {
        m.insert(
            "journal_space".into(),
            json!({ "size_bytes": size, "metadata_size_bytes": meta, "summary_bytes": summaries, "sources": sources,
                    "settings": settings.as_ref().ok().map(|s| s.json()),
                    "settings_error": settings.as_ref().err().map(|e| &e.message),
                    "last_prune": last }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(text: &str) -> Result<Settings> {
        Settings::of(&toml::from_str(&format!("[journal]\n{text}\n")).unwrap())
    }

    #[test]
    fn defaults_and_off() {
        let s = Settings::of(&toml::Table::new()).unwrap();
        assert_eq!(s.here, Limits { age_ms: Some(30 * 86_400_000), max_bytes: None });
        assert_eq!((s.server, s.local), (Limits::default(), false));
        // what the documented defaults say is what holds without them
        assert_eq!(Settings::of(&toml::from_str(crate::config::DEFAULT_CONFIG).unwrap()).unwrap(), s);
        for off in ["prune_after = 0", "prune_after = \"0\"", "prune_after = \"0d\""] {
            assert_eq!(settings(off).unwrap().here, Limits::default(), "{off}");
        }
        assert!(!settings("prune_after = 0").unwrap().on(Mode::Normal));
        assert!(!s.on(Mode::Local) && settings("prune_local = true").unwrap().on(Mode::Local));
        assert_eq!(settings("prune_after = 2").unwrap().here.age_ms, Some(2 * 86_400_000));
    }

    #[test]
    fn bad_settings() {
        for bad in [
            "prune_after = \"soon\"",
            "prune_after = -1",
            "prune_after = true",
            "prune_max_bytes = -5",
            "prune_max_bytes = \"1GB\"",
            "prune_local = \"yes\"",
            "prune_remote_after = 1.5",
            "prune_remote_max_bytes = []",
        ] {
            let e = settings(bad).unwrap_err();
            assert_eq!(e.slug, "bad_journal_prune", "{bad}");
            assert!(e.message.contains(bad.split(' ').next().unwrap()), "{}", e.message);
        }
    }
}

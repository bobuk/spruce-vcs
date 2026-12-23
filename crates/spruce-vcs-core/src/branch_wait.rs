//! `spruce branch wait`: block until something happens to a task branch (for agents that finished a task).
//!
//! What is watched is a [`State`]: the branch's meta commit (`refs/spruce/branches/<name>`), its published head
//! and main's head. Every interval one `git ls-remote` asks the remote for those refs; only when one of them
//! differs from what this clone has does it fetch. The new state is then compared with the state the wait started
//! from: what this clone saw before the call (its refs as of the last fetch or push), or a state passed in as a
//! token (`--from`, printed by the previous wait), so that what happened between two waits is not missed.
//!
//! Events: `merged` and `closed` (the branch is in that state: also when it already was), `review` (new review
//! comments, change requests or approvals, and threads on lines that are new, were answered, resolved or reopened), `ready` (the ready flag changed), `pushed` (the branch head moved),
//! `main` (main moved).

use crate::error::{Error, LOCKED, NETWORK, Result, USAGE};
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::output::Out;
use crate::repo::Repo;
use crate::review::{self, Comment};
use crate::threads::ReviewThread;
use crate::util::{one_line, poll, short};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

/// Something that can happen to a branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Merged,
    Closed,
    Review,
    Ready,
    Pushed,
    Main,
}

impl Event {
    /// Every event, in the order they are reported (the first one that happened is the `event`).
    pub const ALL: [Event; 6] = [Event::Merged, Event::Closed, Event::Review, Event::Ready, Event::Pushed, Event::Main];
    /// What `branch wait` waits for without `--for`.
    pub const DEFAULT: [Event; 3] = [Event::Merged, Event::Closed, Event::Review];

    pub fn as_str(&self) -> &'static str {
        match self {
            Event::Merged => "merged",
            Event::Closed => "closed",
            Event::Review => "review",
            Event::Ready => "ready",
            Event::Pushed => "pushed",
            Event::Main => "main",
        }
    }

    pub fn parse(s: &str) -> Result<Event> {
        Event::ALL.into_iter().find(|e| e.as_str() == s).ok_or_else(|| {
            let all: Vec<&str> = Event::ALL.iter().map(Event::as_str).collect();
            Error::new(USAGE, "bad_event", format!("unknown event '{s}' (one of: {}, all)", all.join(", ")))
        })
    }

    /// Events from words, each a comma-separated list (`all`: every event); none: [`Event::DEFAULT`].
    pub fn parse_list<S: AsRef<str>>(words: &[S]) -> Result<Vec<Event>> {
        let mut want = vec![];
        for w in words.iter().flat_map(|w| w.as_ref().split(',')).map(str::trim).filter(|w| !w.is_empty()) {
            if w == "all" {
                want.extend(Event::ALL);
            } else {
                want.push(Event::parse(w)?);
            }
        }
        if want.is_empty() {
            want.extend(Event::DEFAULT);
        }
        Ok(Event::ALL.into_iter().filter(|e| want.contains(e)).collect())
    }
}

/// What a wait compares: the branch's meta commit, its head (the published one, else the last known), main's head.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub meta: Option<String>,
    pub head: Option<String>,
    pub main: Option<String>,
}

impl State {
    /// `META.HEAD.MAIN`, full commit ids, `-` for a missing one: what `--from` takes.
    pub fn token(&self) -> String {
        [&self.meta, &self.head, &self.main].map(|c| c.as_deref().unwrap_or("-")).join(".")
    }

    pub fn parse(token: &str) -> Result<State> {
        let bad = || {
            Error::new(
                USAGE,
                "bad_state",
                format!(
                    "'{token}' is not a wait state (META.HEAD.MAIN: full commit ids or -, as printed by `branch wait`)"
                ),
            )
        };
        let parts: Vec<&str> = token.trim().split('.').collect();
        let [meta, head, main] = parts[..] else { return Err(bad()) };
        let id = |s: &str| -> Result<Option<String>> {
            match s {
                "-" => Ok(None),
                s if matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    Ok(Some(s.to_ascii_lowercase()))
                }
                _ => Err(bad()),
            }
        };
        Ok(State { meta: id(meta)?, head: id(head)?, main: id(main)? })
    }
}

/// The state of `name` as this clone has it now (no fetch), with the branch's metadata.
pub fn observe(repo: &Repo, name: &str) -> Result<(State, Option<BranchMeta>)> {
    let meta = repo.git.rev(&meta_ref(name));
    let m = match &meta {
        Some(c) => Some(meta::read_commit(&repo.git, c)?),
        None => None,
    };
    let head = repo.remote_head(name).or_else(|| m.as_ref().map(|m| m.head.clone()));
    Ok((State { meta, head, main: repo.main_head() }, m))
}

/// Remote refs worth asking about, with where this clone keeps each.
fn watched(repo: &Repo, name: &str) -> Vec<(String, String)> {
    let mut refs = vec![format!("refs/heads/{name}")];
    if !repo.is_local_main() {
        refs.push(format!("refs/heads/{}", repo.main));
    }
    let mut pairs: Vec<(String, String)> = refs.into_iter().map(|r| (r.clone(), repo.local_ref_for(&r))).collect();
    if !repo.local_records() {
        // (the record here may be one the remote has not got yet)
        let r = meta_ref(name);
        pairs.push((r.clone(), crate::record_sync::tracking(repo, &r)));
        if let Some(copy) = crate::record_public::public_name(repo, &r) {
            let kept = crate::record_sync::tracking(repo, &copy);
            pairs.push((copy, kept));
        }
    }
    pairs
}

/// `ref → commit` for exactly these refs, from `out` lines `<commit> <ref>` (tab or space).
fn ref_map(out: &str, refs: &[&String]) -> HashMap<String, String> {
    out.lines()
        .filter_map(|l| l.split_once(['\t', ' ']))
        .filter(|(_, r)| refs.iter().any(|x| x.as_str() == r.trim()))
        .map(|(c, r)| (r.trim().to_string(), c.trim().to_string()))
        .collect()
}

/// Ask the remote for the watched refs (`git ls-remote`) and fetch when any differs from this clone's copy.
/// Offline is not an error: nothing is fetched then.
fn refresh(repo: &Repo, name: &str) -> Result<()> {
    let pairs = watched(repo, name);
    let remote_refs: Vec<&String> = pairs.iter().map(|(r, _)| r).collect();
    let local_refs: Vec<&String> = pairs.iter().map(|(_, l)| l).collect();
    let mut args = vec!["ls-remote".to_string(), repo.remote.clone()];
    args.extend(remote_refs.iter().map(|r| r.to_string()));
    let remote = match repo.git.run_owned(&args) {
        Ok(out) => ref_map(&out, &remote_refs),
        Err(e) if e.code() == NETWORK => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut args = vec!["for-each-ref".to_string(), "--format=%(objectname) %(refname)".into()];
    args.extend(local_refs.iter().map(|r| r.to_string()));
    let local = ref_map(&repo.git.run_owned(&args)?, &local_refs);
    if pairs.iter().any(|(r, l)| remote.get(r) != local.get(l)) {
        repo.fetch_soft()?;
    }
    Ok(())
}

/// Open and marked ready at `head`.
fn ready_at(m: &BranchMeta, head: Option<&str>) -> bool {
    m.status == Status::Open && head.is_some() && m.ready_head.as_deref() == head
}

/// What happened between `base` and `now` (of the events in `want`), the review comments made since, and the ids of the
/// threads that are new or changed.
fn happened(
    repo: &Repo,
    base: &State,
    now: &State,
    m: &BranchMeta,
    want: &[Event],
) -> Result<(Vec<Event>, Vec<Comment>, Vec<String>)> {
    // the meta commit of the base; unknown here (a state from elsewhere that was rewritten): no review/ready events
    let old: Option<Option<BranchMeta>> = match &base.meta {
        None => Some(None),
        Some(c) => meta::read_commit(&repo.git, c).ok().map(Some),
    };
    let mut events = vec![];
    let mut comments = vec![];
    let mut threads = vec![];
    for e in want {
        let hit = match e {
            Event::Merged => m.status == Status::Merged,
            Event::Closed => m.status == Status::Closed,
            Event::Review => {
                let seen = match (&old, &base.meta) {
                    (Some(None), _) => Some(Default::default()),
                    (Some(Some(_)), Some(c)) => Some(review::read_at(&repo.git, c)),
                    _ => None,
                };
                let all = now.meta.as_deref().map(|c| review::read_at(&repo.git, c)).unwrap_or_default();
                if let Some(seen) = seen {
                    comments = all.comments.get(seen.comments.len()..).unwrap_or_default().to_vec();
                    let new = all.threads.iter().filter(|t| seen.thread(&t.id) != Some(t));
                    threads = new.map(|t| t.id.clone()).collect();
                }
                !comments.is_empty() || !threads.is_empty()
            }
            Event::Ready => match &old {
                Some(Some(o)) => ready_at(o, base.head.as_deref()) != ready_at(m, now.head.as_deref()),
                _ => false,
            },
            Event::Pushed => base.head != now.head,
            Event::Main => base.main != now.main,
        };
        if hit {
            events.push(*e);
        }
    }
    Ok((events, comments, threads))
}

fn list(want: &[Event]) -> String {
    want.iter().map(Event::as_str).collect::<Vec<_>>().join(",")
}

/// `spruce branch wait NAME --from TOKEN [--for ...]`.
fn again(name: &str, state: &State, want: &[Event]) -> String {
    let mut cmd = format!("spruce branch wait {name} --from {}", state.token());
    if want != Event::DEFAULT {
        cmd.push_str(&format!(" --for {}", list(want)));
    }
    cmd
}

/// `spruce branch wait`: wait until one of `want` happens to branch `name` (default: the current branch), polling
/// every `interval`; give up after `timeout` (exit 3, `timeout`). `from`: a state token from an earlier wait to
/// compare with; without it, what this clone saw before the call. `merged` and `closed` are states: a branch that
/// already is merged (or closed) is reported at once.
pub fn wait_cmd(
    repo: &Repo,
    name: Option<String>,
    want: &[Event],
    timeout: Option<Duration>,
    interval: Duration,
    from: Option<&str>,
) -> Result<Out> {
    let name = match name {
        Some(n) => n,
        None => repo.require_branch()?,
    };
    let want = if want.is_empty() { &Event::DEFAULT[..] } else { want };
    let from = from.map(State::parse).transpose()?;
    let online = repo.has_remote();
    if repo.git.rev(&meta_ref(&name)).is_none() && online {
        repo.fetch_soft()?;
    }
    let (start, m) = observe(repo, &name)?;
    if m.is_none() {
        return Err(meta::not_found(&name));
    }
    let base = from.unwrap_or(start);
    let mut last = (base.clone(), m.expect("checked"));
    let found = poll(timeout, interval, || {
        if online {
            refresh(repo, &name)?;
        }
        let (now, m) = observe(repo, &name)?;
        let m = m.ok_or_else(|| meta::not_found(&name))?;
        let (events, comments, threads) = happened(repo, &base, &now, &m, want)?;
        last = (now.clone(), m.clone());
        Ok((!events.is_empty()).then_some((now, m, events, comments, threads)))
    })?;
    let Some((now, m, events, comments, threads)) = found else {
        let (now, m) = last;
        let secs = timeout.unwrap_or_default().as_secs();
        return Err(Error::new(
            LOCKED,
            "timeout",
            format!("nothing happened to {name} in {secs}s (waited for {})", list(want).replace(',', ", ")),
        )
        .data(json!({
            "name": name,
            "waited_for": want.iter().map(Event::as_str).collect::<Vec<_>>(),
            "state": now.token(),
            "before": base.token(),
            "branch": crate::ops::branch::meta_json(repo, &m),
            "main": now.main,
        }))
        .next(again(&name, &now, want)));
    };
    let threads: Vec<ReviewThread> = match &now.meta {
        Some(c) if !threads.is_empty() => {
            review::threads_at(repo, &m, c).into_iter().filter(|t| threads.contains(&t.id)).collect()
        }
        _ => vec![],
    };
    let mut human = vec![];
    let mut next: Vec<String> = vec![];
    let current = repo.current_branch().as_deref() == Some(name.as_str());
    for e in &events {
        match e {
            Event::Merged => {
                let by = m.merged_by.as_ref().map(|b| format!(" by {b}")).unwrap_or_default();
                let at = m.merged_as.as_deref().map(|c| format!(" as {}", short(c))).unwrap_or_default();
                human.push(format!("{name} was merged into {}{at}{by}", repo.main));
                next.push("spruce status".into());
            }
            Event::Closed => {
                let why = m.closed_reason.as_ref().map(|r| format!(": {r}")).unwrap_or_default();
                human.push(format!("{name} was closed{why}"));
                next.push(format!("spruce branch show {name}"));
            }
            Event::Review => {
                for c in &comments {
                    let text = if c.text.is_empty() { String::new() } else { format!(": {}", one_line(&c.text, 80)) };
                    human.push(format!("review of {name}: {} {}{text}", c.author, c.verdict.event()));
                }
                human.extend(threads.iter().map(|t| {
                    let (who, text) = t.replies.last().map_or((&t.author, &t.text), |r| (&r.author, &r.text));
                    let what = if t.blocking { "a fix requested" } else { t.state };
                    format!("review of {name}: thread {} at {}, {what}: {who}: {}", t.id, t.place(), one_line(text, 80))
                }));
                next.push(format!("spruce review {name}"));
            }
            Event::Ready => {
                let r = ready_at(&m, now.head.as_deref());
                human.push(format!("{name} is {}", if r { "ready now" } else { "no longer ready" }));
                next.push(format!("spruce branch show {name}"));
            }
            Event::Pushed => {
                let old = base.head.as_deref().map(short).unwrap_or("nothing");
                let new = now.head.as_deref().map(short).unwrap_or("nothing");
                human.push(format!("{name} moved {old}..{new}"));
                next.push(if current { "spruce pull".into() } else { format!("spruce branch show {name}") });
            }
            Event::Main => {
                let old = base.main.as_deref().map(short).unwrap_or("nothing");
                let new = now.main.as_deref().map(short).unwrap_or("nothing");
                human.push(format!("{} moved {old}..{new}", repo.main));
                if m.status == Status::Open {
                    next.push(if current { "spruce pull".into() } else { format!("spruce switch {name}") });
                }
            }
        }
    }
    if m.status == Status::Open {
        next.push(again(&name, &now, want));
    }
    let mut seen = std::collections::HashSet::new();
    next.retain(|c| seen.insert(c.clone()));
    let data: Value = json!({
        "name": name,
        "event": events[0].as_str(),
        "events": events.iter().map(Event::as_str).collect::<Vec<_>>(),
        "comments": comments,
        "threads": threads,
        "state": now.token(),
        "before": base.token(),
        "branch": crate::ops::branch::meta_json(repo, &m),
        "main": now.main,
    });
    let mut out = Out::new(human.join("\n"), data);
    out.next = next;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_round_trip() {
        let s = State { meta: Some("a".repeat(40)), head: None, main: Some("B".repeat(40)) };
        let t = s.token();
        assert_eq!(t, format!("{}.-.{}", "a".repeat(40), "B".repeat(40)));
        let p = State::parse(&t).unwrap();
        assert_eq!(p, State { main: Some("b".repeat(40)), ..s });
        for bad in ["", "-.-", "abc.-.-", "-.-.-.-", &format!("{}x.-.-", "a".repeat(39))] {
            assert_eq!(State::parse(bad).unwrap_err().slug, "bad_state", "{bad}");
        }
    }

    #[test]
    fn event_lists() {
        assert_eq!(Event::parse_list::<&str>(&[]).unwrap(), Event::DEFAULT);
        assert_eq!(Event::parse_list(&["main,merged", "pushed"]).unwrap(), [Event::Merged, Event::Pushed, Event::Main]);
        assert_eq!(Event::parse_list(&["all"]).unwrap(), Event::ALL);
        assert_eq!(Event::parse_list(&["nope"]).unwrap_err().slug, "bad_event");
    }
}

//! Where spruce's records live: branch records (with reviews and `pr.toml`), marks and the lock table.
//!
//! `records = "remote"` (default) mirrors them with the project's remote. With `records = "local"` (in
//! `.spruce/config.toml`, or in the personal config, which wins) this clone keeps them to itself, as
//! [`Options::local_records`](crate::Options) does for a program: only code is pushed, and no fetch touches a record.
//!
//! `<common dir>/spruce/records-local` says that this clone's records may differ from the remote's. It is written when
//! a repository is opened with `records = "local"` and when a fetch found the remote emptied, and only
//! `spruce records publish | discard` removes it: until then the clone stays local, whatever the config says by now
//! and in every worktree. So neither a switch of the setting nor a branch whose `.spruce/config.toml` is older
//! publishes or deletes anything by itself.

use crate::config::Config;
use crate::error::{CONFLICT, Error, LOCKED, NETWORK, Result, USAGE};
use crate::meta::{BranchMeta, Status};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

const BRANCHES: &str = "refs/spruce/branches/";
const MARKS: &str = "refs/spruce/marks/";
const LOCKS: &str = "refs/spruce/locks/";
/// Where each mark points: it goes with the mark's record.
const TARGETS: &str = "refs/marks/";
const KINDS: [&str; 3] = [BRANCHES, MARKS, LOCKS];
const ALL: [&str; 4] = [BRANCHES, MARKS, LOCKS, TARGETS];

/// Lost at once, and more than half of all: no ordinary command does that.
const MANY: usize = 10;

type Refs = BTreeMap<String, String>;

/// Why this clone keeps its records to itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Why {
    /// It does not.
    Shared = 0,
    /// `records = "local"`.
    Config = 1,
    /// A fetch found that the remote has none any more.
    Emptied = 2,
    /// They were local, `records` is `"remote"` now, and no one has published them yet.
    Switched = 3,
}

/// The state of an open repository; a fetch may change it.
#[derive(Default)]
pub(crate) struct State(AtomicU8);

fn marker(common_dir: &Path) -> PathBuf {
    common_dir.join("spruce/records-local")
}

impl State {
    /// What the config and the clone's own note say. Writes the note when the setting is `local`.
    pub(crate) fn read(config: &Config, common_dir: &Path) -> Result<State> {
        let local = match config.raw.get("records") {
            None => false,
            Some(toml::Value::String(s)) if s == "remote" => false,
            Some(toml::Value::String(s)) if s == "local" => true,
            Some(_) => {
                let why = "records in the spruce config is neither \"remote\" nor \"local\"";
                return Err(Error::new(USAGE, "bad_config", why));
            }
        };
        let file = marker(common_dir);
        let noted = std::fs::read_to_string(&file).ok();
        let why = match (local, noted.as_deref().map(str::trim)) {
            (true, noted) => {
                if noted != Some("config") {
                    // (a folder that cannot be written to: nothing else of the clone can change either)
                    let _ = crate::journal::write_atomic(&file, b"config\n");
                }
                Why::Config
            }
            (false, None) => Why::Shared,
            (false, Some("emptied")) => Why::Emptied,
            (false, Some(_)) => Why::Switched,
        };
        Ok(State(AtomicU8::new(why as u8)))
    }

    fn why(&self) -> Why {
        match self.0.load(Ordering::Relaxed) {
            0 => Why::Shared,
            1 => Why::Config,
            2 => Why::Emptied,
            _ => Why::Switched,
        }
    }

    fn set(&self, why: Why) {
        self.0.store(why as u8, Ordering::Relaxed);
    }

    /// The records stay in this clone, by its own config or note.
    pub(crate) fn kept_here(&self) -> bool {
        self.why() != Why::Shared
    }
}

// ---- what is said about it ----

/// The line of `status` and `doctor`: `None` when records go to the remote.
pub fn line(repo: &Repo) -> Option<String> {
    let s = match repo.records.why() {
        Why::Shared if repo.opts.local_records => {
            "records are local: tasks, reviews, marks and locks stay in this clone"
        }
        Why::Shared => return None,
        Why::Config => "records are local (records = \"local\"): tasks, reviews, marks and locks stay in this clone",
        Why::Emptied => {
            "records are local: the remote had none any more and the ones here were kept (what to do: spruce records)"
        }
        Why::Switched => {
            "records are still local: they were before, and nothing is published by itself (what to do: spruce records)"
        }
    };
    Some(s.into())
}

/// The `records` field of a command's JSON.
pub fn to_json(repo: &Repo) -> Value {
    let reason = match repo.records.why() {
        Why::Shared if repo.opts.local_records => Some("options"),
        Why::Shared => None,
        Why::Config => Some("config"),
        Why::Emptied => Some("remote_emptied"),
        Why::Switched => Some("not_published"),
    };
    json!({ "mode": if reason.is_some() { "local" } else { "remote" }, "reason": reason })
}

/// Say in the output of a command about something meant for others that nobody else gets it.
pub(crate) fn tell(repo: &Repo, mut out: Out, what: &str) -> Out {
    if repo.local_records() {
        out.human = format!("{}\nrecords are local: {what}", out.human.trim_end_matches('\n'));
        out.data["records"] = to_json(repo);
    }
    out
}

/// `spruce doctor`'s part.
pub fn doctor(repo: &Repo, out: &mut Out) {
    if let Some(l) = line(repo) {
        out.human.push_str(&format!("\n{l}"));
    }
    if let Value::Object(m) = &mut out.data {
        m.insert("records".into(), to_json(repo));
    }
}

// ---- fetch ----

/// Take the record refspecs an earlier `spruce init` or `clone` wrote out of `remote.<name>.fetch`: a plain
/// `git fetch --prune` would overwrite and delete records too. Every other value stays as it is.
pub(crate) fn stop_mirroring(repo: &Repo) {
    let key = format!("remote.{}.fetch", repo.remote);
    let ours = |v: &str| crate::ops::setup::REFSPECS.contains(&v);
    let there = match repo.git.config_cached() {
        Some(list) => list.iter().any(|(k, v)| *k == key && ours(v)),
        None => repo.git.run(&["config", "--get-all", &key]).is_ok_and(|out| out.lines().any(ours)),
    };
    for spec in crate::ops::setup::REFSPECS.iter().filter(|_| there) {
        // fails when there is no such value (any more): then there is nothing to remove
        let _ = repo.git.run(&["config", "--local", "--fixed-value", "--unset-all", &key, spec]);
    }
}

/// Every ref under `prefixes` with its id: from the ref files when they tell, else one git process. `None`: git
/// failed, which is not "there are none".
fn refs_under(repo: &Repo, prefixes: &[&str]) -> Option<Refs> {
    let from_files = || {
        let files = crate::git::Files::new(&repo.common_dir, &repo.common_dir, repo.git.envs())?;
        let mut found = Refs::new();
        for p in prefixes {
            found.extend(files.refs_under(p)?);
        }
        Some(found)
    };
    if !crate::journal::git_reads_forced()
        && let Some(found) = from_files()
    {
        return Some(found);
    }
    let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname)"];
    args.extend(prefixes);
    Some(parse(&repo.git.run(&args).ok()?, ' '))
}

/// Lines `<id><sep><ref>` of records.
fn parse(text: &str, sep: char) -> Refs {
    let refs = text.lines().filter_map(|l| l.split_once(sep));
    let good = |id: &str| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
    refs.filter(|(id, r)| good(id) && r.starts_with("refs/")).map(|(id, r)| (r.to_string(), id.to_string())).collect()
}

/// The records the remote has now.
fn on_remote(repo: &Repo) -> Result<Refs> {
    let patterns = ALL.map(|p| format!("{p}*"));
    let mut args = vec!["ls-remote", "--quiet", &repo.remote];
    args.extend(patterns.iter().map(String::as_str));
    let mut found = parse(&repo.git.run(&args)?, '\t');
    // (a pattern matches the end of a name)
    found.retain(|r, _| ALL.iter().any(|p| r.starts_with(p)));
    Ok(found)
}

/// The records of this clone before a fetch that prunes them. They are in a file too while it runs: git deletes them
/// before it asks for the new objects, and a fetch may be interrupted there. The next one finds the file.
pub(crate) struct Before {
    records: Refs,
}

fn note_file(repo: &Repo) -> PathBuf {
    repo.common_dir.join("spruce/records-fetching")
}

impl Before {
    /// `None`: too few of them for a loss of many.
    pub(crate) fn take(repo: &Repo) -> Option<Before> {
        let mut records = refs_under(repo, &ALL)?;
        for (r, id) in std::fs::read_to_string(note_file(repo)).map(|t| parse(&t, ' ')).unwrap_or_default() {
            records.entry(r).or_insert(id);
        }
        if records.len() < 2 {
            return None;
        }
        let text: String = records.iter().map(|(r, id)| format!("{id} {r}\n")).collect();
        let _ = crate::journal::write_atomic(&note_file(repo), text.as_bytes());
        Some(Before { records })
    }

    /// After the fetch, good or not: when it deleted records because the remote has none any more, put them back, and
    /// keep this clone's records local until a person decides. `whole`: it asked for every record, not for one
    /// branch's. Returns whether that happened.
    pub(crate) fn settle(self, repo: &Repo, whole: bool) -> bool {
        let kept = self.keep(repo, whole);
        let _ = std::fs::remove_file(note_file(repo));
        kept
    }

    fn keep(&self, repo: &Repo, whole: bool) -> bool {
        let Some(now) = refs_under(repo, &ALL) else { return false };
        let lost: Refs = self.records.iter().filter(|(r, _)| !now.contains_key(*r)).map(own).collect();
        if lost.is_empty() || Self::published(repo, &lost).is_empty() {
            return false;
        }
        // one branch's fetch says nothing of the other records: only then the remote is asked again
        let there = if whole { now } else { on_remote(repo).unwrap_or(now) };
        let gone: Refs = self.records.iter().filter(|(r, _)| !there.contains_key(*r)).map(own).collect();
        let gone = Self::published(repo, &gone);
        if !emptied(&gone, &there, count(self.records.keys())) {
            return false;
        }
        let back: Vec<String> = lost.iter().map(|(r, id)| format!("create {r} {id}")).collect();
        crate::journal_sync::apply_ref_cmds(repo, &back);
        let _ = crate::journal::write_atomic(&marker(&repo.common_dir), b"emptied\n");
        repo.records.set(Why::Emptied);
        stop_mirroring(repo);
        repo.journal_warning(format!(
            "the remote no longer has {} of the {} records of this clone (tasks, reviews, marks, locks). They were \
             kept, and records stay local from now on. {CHOICES}",
            gone.len(),
            count(self.records.keys()),
        ));
        true
    }

    /// Of `refs`, the records (without the marks' targets) that were on the remote: an open task that was never ready
    /// and whose branch is not on the remote may be one that was not published, and a fetch drops it as documented (`Adopt::push`).
    fn published(repo: &Repo, refs: &Refs) -> BTreeSet<String> {
        let refs: Vec<(&String, &String)> = refs.iter().filter(|(r, _)| !r.starts_with(TARGETS)).collect();
        let specs: Vec<String> = refs.iter().map(|(_, id)| format!("{id}:branch.toml")).collect();
        let files = repo.git.read_many(&specs).unwrap_or_default();
        let was = |i: usize, r: &str| {
            let Some(name) = r.strip_prefix(BRANCHES) else { return true };
            let text = files.get(i).cloned().flatten().unwrap_or_default();
            let m = toml::from_str::<BranchMeta>(&String::from_utf8_lossy(&text));
            m.map_or(true, |m| m.status != Status::Open || m.ready_head.is_some()) || repo.remote_head(name).is_some()
        };
        refs.iter().enumerate().filter(|(i, (r, _))| was(*i, r)).map(|(_, (r, _))| r.to_string()).collect()
    }
}

const CHOICES: &str = "Keep it so: records = \"local\" in .git/spruce/config.toml. Put them on the remote again: spruce \
                       records publish. Delete them here too: spruce records discard. (The last two show first what \
                       they would do.)";

fn own((r, id): (&String, &String)) -> (String, String) {
    (r.clone(), id.clone())
}

fn count<'a>(refs: impl Iterator<Item = &'a String>) -> usize {
    refs.filter(|r| !r.starts_with(TARGETS)).count()
}

/// The remote lost its records, rather than one of them: all of a kind or all there were (two or more), or many at
/// once. One record that went (an undone `start`, a deleted mark) is ordinary.
fn emptied(gone: &BTreeSet<String>, there: &Refs, had: usize) -> bool {
    let of = |kind: &str| gone.iter().filter(|r| r.starts_with(kind)).count();
    let all_of_a_kind = KINDS.iter().any(|k| of(k) >= 2 && !there.keys().any(|r| r.starts_with(k)));
    let all = gone.len() >= 2 && count(there.keys()) == 0;
    all_of_a_kind || all || (gone.len() >= MANY && gone.len() * 2 > had)
}

// ---- the way back ----

/// A record that is not the same here and on the remote.
struct Differs {
    name: String,
    here: Option<String>,
    there: Option<String>,
    /// What this clone has includes what the remote has.
    ahead: bool,
    /// The remote's includes this clone's.
    behind: bool,
}

impl Differs {
    /// Changed on both sides.
    fn diverged(&self) -> bool {
        self.here.is_some() && self.there.is_some() && !self.ahead && !self.behind
    }

    fn state(&self) -> &'static str {
        match (&self.here, &self.there) {
            (_, None) => "only_here",
            (None, _) => "only_on_remote",
            _ if self.ahead => "newer_here",
            _ if self.behind => "newer_on_remote",
            _ => "diverged",
        }
    }
}

/// `task x`, `mark x`, `the lock table`.
fn called(r: &str) -> String {
    match (r.strip_prefix(BRANCHES), r.strip_prefix(MARKS)) {
        (Some(b), _) => format!("task {b}"),
        (_, Some(m)) => format!("mark {m}"),
        _ => "the lock table".into(),
    }
}

/// The records that differ between this clone (`here`) and the remote (`there`), without the marks' targets.
fn compare(repo: &Repo, here: &Refs, there: &Refs) -> Result<Vec<Differs>> {
    let record = |r: &&String| !r.starts_with(TARGETS);
    // what the remote has and this clone has not seen: the objects only, no ref here moves
    let news: Vec<&String> =
        there.iter().filter(|(r, id)| record(r) && here.get(*r).is_some_and(|h| h != *id)).map(|(r, _)| r).collect();
    for some in news.chunks(400) {
        let mut args = vec!["fetch", "--quiet", "--no-prune", "--no-tags", "--no-write-fetch-head", "--refmap="];
        args.push(&repo.remote);
        args.extend(some.iter().map(|r| r.as_str()));
        repo.git.run(&args)?;
    }
    let names: BTreeSet<&String> = here.keys().chain(there.keys()).filter(record).collect();
    let mut found = vec![];
    for r in names {
        let (h, t) = (here.get(r).cloned(), there.get(r).cloned());
        if h == t {
            continue;
        }
        let includes = |a: &Option<String>, b: &Option<String>| match (a, b) {
            (Some(a), Some(b)) => repo.git.is_ancestor(a, b),
            _ => false,
        };
        let (ahead, behind) = (includes(&t, &h), includes(&h, &t));
        found.push(Differs { name: r.clone(), here: h, there: t, ahead, behind });
    }
    Ok(found)
}

fn titles(repo: &Repo, list: &[&Differs]) -> Vec<(String, String)> {
    let ids: Vec<&str> = list.iter().map(|d| d.here.as_deref().or(d.there.as_deref()).unwrap_or_default()).collect();
    let specs: Vec<String> =
        ids.iter().flat_map(|i| [format!("{i}:branch.toml"), format!("{i}:description.md")]).collect();
    let files = repo.git.read_many(&specs).unwrap_or_default();
    let text = |i: usize| files.get(i).cloned().flatten().map(|b| String::from_utf8_lossy(&b).into_owned());
    (0..list.len())
        .map(|i| {
            let m = text(2 * i).and_then(|t| toml::from_str::<BranchMeta>(&t).ok());
            let title = crate::util::first_line(&text(2 * i + 1).unwrap_or_default()).to_string();
            (m.map(|m| m.status.as_str().to_string()).unwrap_or_default(), title)
        })
        .collect()
}

fn list_of(repo: &Repo, list: &[&Differs]) -> (String, Value) {
    let (mut human, mut data) = (String::new(), vec![]);
    for (d, (status, title)) in list.iter().zip(titles(repo, list)) {
        let more: Vec<&str> = [status.as_str(), title.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
        human.push_str(&format!("\n  {:<32} {}", called(&d.name), more.join("  ")));
        data.push(json!({ "ref": d.name, "state": d.state(), "status": status, "title": title }));
    }
    (human, json!(data))
}

/// Refuses where there is nothing to decide, or the config decides.
fn decidable(repo: &Repo, what: &str) -> Result<()> {
    if repo.opts.local_records {
        return Err(Error::new(
            USAGE,
            "records_local",
            "the program that opened the repository keeps the records local",
        ));
    }
    if repo.records.why() == Why::Config {
        let why = format!("records = \"local\" is set: nothing to {what} while it is");
        return Err(Error::new(USAGE, "records_local", why)
            .next("set records = \"remote\" in .git/spruce/config.toml (it wins over .spruce/config.toml)"));
    }
    if !repo.has_remote() {
        return Err(Error::new(USAGE, "no_remote", format!("remote '{}' is not configured", repo.remote)));
    }
    Ok(())
}

fn here(repo: &Repo) -> Result<Refs> {
    let failed = || Error::new(crate::error::GENERAL, "refs", "the refs of this clone cannot be read");
    refs_under(repo, &ALL).ok_or_else(failed)
}

/// From now on records go to the remote again. `before`: the records the decision was about; when another command
/// changed one meanwhile, nothing is given free for the next fetch to overwrite.
fn share(repo: &Repo, before: &Refs) -> Result<()> {
    if here(repo)? != *before {
        let why = "records of this clone changed meanwhile: they stay local, run the command again";
        return Err(Error::new(LOCKED, "busy", why));
    }
    match std::fs::remove_file(marker(&repo.common_dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    repo.records.set(Why::Shared);
    crate::ops::setup::configure_refspecs(repo, &crate::journal_sync::fetch_refspecs(repo))?;
    match repo.fetch() {
        Err(e) if e.code() == NETWORK => Ok(()), // the next command does it
        done => done,
    }
}

/// `spruce records`: where the records are, and what can be done.
pub fn show_cmd(repo: &Repo) -> Result<Out> {
    let n = count(here(repo)?.keys());
    let mut human = line(repo).unwrap_or_else(|| "records go to the remote (records = \"remote\")".into());
    human.push_str(&format!("\n{n} record(s) in this clone"));
    let why = repo.records.why();
    let undecided = matches!(why, Why::Emptied | Why::Switched);
    if undecided {
        human.push_str(&format!("\n{CHOICES}"));
    }
    let out = Out::new(human, json!({ "records": to_json(repo), "count": n }));
    Ok(if undecided { out.next("spruce records publish").next("spruce records discard") } else { out })
}

/// `spruce records publish`: show what this clone's records would put on the remote; with `yes`, do it and share them
/// from now on. `diverged` (`ours` | `theirs`): what to do with records both sides changed.
pub fn publish_cmd(repo: &Repo, yes: bool, diverged: Option<&str>) -> Result<Out> {
    decidable(repo, "publish")?;
    if !repo.records.kept_here() {
        return Ok(Out::new("records go to the remote already", json!({ "publish": [], "published": false })));
    }
    let (mine, there) = (here(repo)?, on_remote(repo)?);
    let all = compare(repo, &mine, &there)?;
    let both: Vec<&Differs> = all.iter().filter(|d| d.diverged()).collect();
    let goes =
        |d: &&Differs| d.here.is_some() && (d.there.is_none() || d.ahead || d.diverged() && diverged == Some("ours"));
    let send: Vec<&Differs> = all.iter().filter(goes).collect();
    let up =
        |r: &String, id: &String| RefUpdate { src: Some(id.clone()), dst: r.clone(), expect: there.get(r).cloned() };
    let mut ups: Vec<RefUpdate> = vec![];
    for d in &send {
        ups.extend(d.here.as_ref().map(|id| up(&d.name, id)));
        let target = d.name.strip_prefix(MARKS).map(|m| format!("{TARGETS}{m}"));
        if let Some((t, id)) = target.as_ref().and_then(|t| mine.get_key_value(t))
            && there.get(t) != Some(id)
        {
            ups.push(up(t, id));
        }
    }
    let (list, data) = list_of(repo, &send);
    let (undecided, undecided_data) = list_of(repo, if diverged.is_none() { &both } else { &[] });
    let commits = commits_of(repo, &ups);
    let mut data = json!({ "publish": data, "commits": commits, "diverged": undecided_data, "published": false,
                           "remote": repo.git.config_get(&format!("remote.{}.url", repo.remote)).map(|u| crate::journal_dest::scrub(&u)) });
    let what = format!(
        "{} record(s) to {}, with {commits} commit(s) it does not have (the records' events, and the checkpoints of \
         their branches){list}",
        send.len(),
        repo.remote
    );
    if !undecided.is_empty() {
        let head = format!("{} record(s) changed here and on the remote:{undecided}", both.len());
        if yes {
            return Err(Error::new(CONFLICT, "records_diverged", head)
                .data(data)
                .next("spruce records publish --yes --diverged ours     # this clone's replace the remote's")
                .next("spruce records publish --yes --diverged theirs   # the remote's replace this clone's"));
        }
        return Ok(Out::new(format!("would publish {what}\n{head}"), data)
            .next("spruce records publish --yes --diverged ours|theirs"));
    }
    if !yes {
        let with = diverged.map(|d| format!(" --diverged {d}")).unwrap_or_default();
        return Ok(Out::new(format!("would publish {what}"), data)
            .next(format!("spruce records publish --yes{with}"))
            .next("records = \"local\" in .git/spruce/config.toml   # keep them here"));
    }
    repo.push_records(&ups)?;
    share(repo, &mine)?;
    data["published"] = json!(true);
    Ok(Out::new(format!("published {what}\nrecords go to the remote from now on"), data))
}

/// How many commits the remote gets with `ups`, as far as this clone knows its branches.
fn commits_of(repo: &Repo, ups: &[RefUpdate]) -> u64 {
    let ids = ups.iter().filter_map(|u| u.src.clone());
    let known = ups.iter().filter_map(|u| u.expect.as_ref()).map(|e| format!("^{e}"));
    let input: String = ids.chain(known).map(|l| l + "\n").collect();
    if input.is_empty() {
        return 0;
    }
    let branches = format!("--remotes={}", repo.remote);
    let args = ["rev-list", "--count", "--not", &branches, "--not", "--stdin"];
    repo.git.run_input(&args, Some(input.as_bytes())).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// `spruce records discard`: show which records of this clone the remote does not have as they are here; with `yes`,
/// delete them and take the remote's from now on.
pub fn discard_cmd(repo: &Repo, yes: bool) -> Result<Out> {
    decidable(repo, "discard")?;
    if !repo.records.kept_here() {
        let same = "records are the remote's already: a fetch takes over what is deleted there";
        return Ok(Out::new(same, json!({ "discard": [], "discarded": false })));
    }
    let (mine, there) = (here(repo)?, on_remote(repo)?);
    let all = compare(repo, &mine, &there)?;
    let lose: Vec<&Differs> = all.iter().filter(|d| d.here.is_some() && !d.behind).collect();
    let (list, data) = list_of(repo, &lose);
    let mut data = json!({ "discard": data, "discarded": false });
    if !yes {
        let what = format!("would delete or replace {} record(s) of this clone{list}", lose.len());
        return Ok(Out::new(what, data).next("spruce records discard --yes").next("spruce records publish"));
    }
    let gone: Vec<RefUpdate> = mine
        .iter()
        .filter(|(r, _)| !there.contains_key(*r))
        .map(|(r, id)| RefUpdate { src: None, dst: r.clone(), expect: Some(id.clone()) })
        .collect();
    repo.update_local(&gone)?;
    // (those the remote has come with the fetch)
    let left: Refs = mine.iter().filter(|(r, _)| there.contains_key(*r)).map(own).collect();
    share(repo, &left)?;
    data["discarded"] = json!(true);
    Ok(Out::new(format!("discarded {} record(s){list}\nrecords are the remote's from now on", lose.len()), data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gone(names: &[String]) -> BTreeSet<String> {
        names.iter().cloned().collect()
    }

    fn tasks(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("{BRANCHES}t{i}")).collect()
    }

    fn there(names: &[&str]) -> Refs {
        names.iter().map(|n| (n.to_string(), String::new())).collect()
    }

    #[test]
    fn what_counts_as_emptied() {
        let mark = format!("{MARKS}prod");
        // one record is ordinary, also the last one
        assert!(!emptied(&gone(&tasks(1)), &there(&[]), 1));
        assert!(!emptied(&gone(&tasks(3)), &there(&["refs/spruce/branches/x"]), 4));
        assert!(emptied(&gone(&tasks(2)), &there(&[]), 2));
        // all of the tasks, a mark is left
        assert!(emptied(&gone(&tasks(2)), &there(&[&mark]), 3));
        // a task and a mark, all there was
        assert!(emptied(&gone(&[tasks(1).remove(0), mark]), &there(&[]), 2));
        // many, some are left
        assert!(emptied(&gone(&tasks(12)), &there(&["refs/spruce/branches/x"]), 13));
        assert!(!emptied(&gone(&tasks(12)), &there(&["refs/spruce/branches/x"]), 40));
    }

    #[test]
    fn only_whole_lines_are_records() {
        let id = "a".repeat(40);
        let got = parse(&format!("{id} refs/spruce/branches/x\n{id} other\nabc refs/marks/y\n{id} "), ' ');
        assert_eq!(got.into_keys().collect::<Vec<_>>(), ["refs/spruce/branches/x"]);
    }
}

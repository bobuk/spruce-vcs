//! What happens to a task's PR once its landing is on the published main: one comment that links the landing commit, the
//! PR is closed and, where `pr.delete_branch_after_merge` allows it, its source branch is deleted.
//!
//! GitHub does none of this by itself: a squash commit is no commit of the PR. A landing through [`MergeOpts::gh`]
//! writes down what is due ([`Due`]) before it pushes, in `<common dir>/spruce/pr-close/`, one file for each landing. The
//! file alone allows nothing: every attempt asks again whether that very commit is on the published main, whether the
//! task's record says so, and what GitHub says of the PR. So a push that failed, or a process that was killed at any point,
//! leaves nothing that could close the wrong PR, and the next landing or `spruce pr sync TASK` goes on from there.
//!
//! A landing that another program made or recorded ([`Repo::branch_merged`], [`Repo::branch_merge`] without `gh`, CM's
//! train) has no such file, and nothing here ever makes one afterwards: who landed it completes its PR.
//!
//! A landing that was reverted ([`BranchMeta::reverted`]) closes nothing any more; the comment spruce made about it is
//! corrected. The file of a finished landing with a comment stays for that.
//!
//! [`MergeOpts::gh`]: crate::MergeOpts

use super::{Gh, PrRef, PrState, data, discussion_at, gh};
use crate::error::{Error, GENERAL, LOCKED, Result};
use crate::meta::{self, BranchMeta, Status};
use crate::ops::merge::Merged;
use crate::repo::{RefUpdate, Repo};
use crate::util::{now, short};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Format of the files this build writes.
const FORMAT: u32 = 1;
/// How long an attempt waits for another process of the clone that completes landings.
const PATIENCE: Duration = Duration::from_secs(60);
/// A landing that is not on main after this long was never published.
const NEVER: Duration = Duration::from_secs(7 * 24 * 3600);

/// How the completion of a landed task's PR stands.
#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompletionState {
    /// spruce commented on it and closed it.
    Closed,
    /// It was closed, or merged on GitHub, before spruce came to it: no comment, nothing to close.
    AlreadyClosed,
    /// GitHub or the remote did not take all of it: the next landing or `spruce pr sync TASK` tries again.
    #[default]
    Pending,
    /// It is not what was landed any more (another head, another target, ...): left as it is.
    Left,
    /// `pr.close_after_merge = false`: nothing is said or closed.
    Off,
    /// The landing was reverted: the PR is not closed for it, and what spruce had said of it is corrected.
    Cancelled,
}

/// What became of the PR of one landing.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Completion {
    pub branch: String,
    /// `owner/name#n`.
    pub pr: String,
    pub url: String,
    /// The landing commit on main.
    pub commit: String,
    pub state: CompletionState,
    /// The URL of spruce's comment about it.
    pub comment: Option<String>,
    /// The PR's source branch was deleted.
    pub branch_deleted: bool,
    /// Why it is `pending` or `left`, or why the source branch stays although it may be deleted.
    pub why: Option<String>,
    /// The command that tries again.
    pub retry: Option<String>,
}

impl Completion {
    /// One line for a person; `None`: the warning said it.
    pub fn human(&self) -> Option<String> {
        let said = |what: String| match &self.comment {
            Some(c) => format!("{what}: {c}"),
            None => what,
        };
        let mut line = match self.state {
            CompletionState::Closed => said(format!("closed {}", self.pr)),
            CompletionState::AlreadyClosed => format!("{} was closed already", self.pr),
            CompletionState::Cancelled => said(format!("{} stays as it is: its landing was reverted", self.pr)),
            CompletionState::Off => format!("{} is left alone (pr.close_after_merge = false)", self.pr),
            CompletionState::Pending | CompletionState::Left => return None,
        };
        if self.branch_deleted {
            line.push_str("; deleted its source branch");
        } else if let Some(why) = &self.why {
            line.push_str(&format!("; {why}"));
        }
        Some(line)
    }

    fn warning(&self) -> Option<String> {
        let why = self.why.as_deref().unwrap_or("no answer");
        match self.state {
            CompletionState::Pending => Some(format!(
                "{} is on main as {}, its pull request {} is not completed: {why}; try again: {}",
                self.branch,
                short(&self.commit),
                self.pr,
                self.retry.as_deref().unwrap_or_default()
            )),
            CompletionState::Left => Some(format!("the pull request {} was left as it is: {why}", self.pr)),
            _ => None,
        }
    }
}

/// The lines about `done` that go under what a command printed.
pub fn lines(done: &[Completion]) -> String {
    done.iter().filter_map(Completion::human).map(|l| format!("\n{l}")).collect()
}

/// What is due for one landing. Written once by the landing and changed only under the lock of [`complete`].
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Due {
    #[serde(default)]
    format: u32,
    task: String,
    host: String,
    repo: String,
    number: u64,
    url: String,
    /// The branch the task landed on, as the remote has it.
    main: String,
    /// The PR's source, as far as the task's record knew it.
    #[serde(default)]
    source_repo: Option<String>,
    #[serde(default)]
    source_branch: Option<String>,
    /// The PR's head in what was landed.
    pr_head: String,
    /// The task's head that was landed.
    head: String,
    squash: String,
    created: String,
    /// The logins a comment may have been posted as: written before each try, for its answer may get lost.
    #[serde(default)]
    posted_as: Vec<String>,
    /// The id and the URL of spruce's comment.
    #[serde(default)]
    comment: Option<(u64, String)>,
    /// It is closed, by spruce (`true`) or before it.
    #[serde(default)]
    closed: Option<bool>,
    #[serde(default)]
    branch_deleted: bool,
    /// Nothing is left to do, unless the landing is reverted.
    #[serde(default)]
    done: bool,
    /// Why it was left as it is: only `pr sync TASK` looks at it again.
    #[serde(default)]
    left: Option<String>,
    /// The commit that reverted the landing (from the file next to this one).
    #[serde(skip)]
    cancelled: Option<String>,
}

impl Due {
    fn id(&self) -> String {
        let key = [&self.task, &self.host, &self.repo, &self.number.to_string(), &self.pr_head, &self.squash];
        let sum = Sha256::digest(key.map(String::as_str).join("\n"));
        sum.iter().take(16).map(|b| format!("{b:02x}")).collect()
    }

    fn key(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }

    fn api(&self, rest: &str) -> String {
        format!("repos/{}/{rest}", self.repo)
    }

    fn commit_link(&self, commit: &str) -> String {
        format!("[{}](https://{}/{}/commit/{commit})", short(commit), self.host, self.repo)
    }

    /// The last line of the comment about this landing: by it a comment is found whose answer got lost.
    fn mark(&self) -> String {
        super::threads::mark(&format!("landing:{}:{}", self.key(), self.squash))
    }

    fn landed_text(&self) -> String {
        format!("Landed in `{}` as {}.\n\n{}", self.main, self.commit_link(&self.squash), self.mark())
    }

    fn cancelled_text(&self, by: &str) -> String {
        format!(
            "Landed in `{}` as {}, and reverted by {}: these changes are no longer in `{}`.\n\n{}",
            self.main,
            self.commit_link(&self.squash),
            self.commit_link(by),
            self.main,
            self.mark()
        )
    }

    fn is_marked(&self, comment: &Value) -> bool {
        // (a quote of it begins with `>`)
        comment["body"].as_str().and_then(|b| b.trim_end().lines().last()).is_some_and(|l| l.trim_end() == self.mark())
    }

    fn told(&self, state: CompletionState, why: Option<String>) -> Completion {
        let retry = matches!(state, CompletionState::Pending | CompletionState::Left)
            .then(|| format!("spruce pr sync {}", crate::util::sh_quote(&self.task)));
        Completion {
            branch: self.task.clone(),
            pr: self.key(),
            url: self.url.clone(),
            commit: self.squash.clone(),
            state,
            comment: self.comment.as_ref().map(|c| c.1.clone()),
            branch_deleted: self.branch_deleted,
            why,
            retry,
        }
    }
}

// ---------- the files ----------

fn folder(repo: &Repo) -> PathBuf {
    repo.common_dir.join("spruce/pr-close")
}

/// In place of `path` at once, and on the disk when this returns.
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().expect("a folder");
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile_in(dir)?;
    tmp.1.write_all(bytes)?;
    tmp.1.sync_all()?;
    std::fs::rename(&tmp.0, path).inspect_err(|_| drop(std::fs::remove_file(&tmp.0)))?;
    // (the name too; a file system that cannot do it has nothing better)
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

fn tempfile_in(dir: &Path) -> Result<(PathBuf, std::fs::File)> {
    let path = dir.join(format!("{}-{}.tmp", std::process::id(), crate::util::rand_hex(8)));
    let file = std::fs::OpenOptions::new().create_new(true).write(true).open(&path)?;
    Ok((path, file))
}

fn save(repo: &Repo, d: &Due) -> Result<()> {
    write(&folder(repo).join(format!("{}.json", d.id())), &serde_json::to_vec_pretty(d)?)
}

fn remove(repo: &Repo, d: &Due) {
    // (the cancellation last: without it the landing would be due again)
    for ext in ["json", "cancelled"] {
        let _ = std::fs::remove_file(folder(repo).join(format!("{}.{ext}", d.id())));
    }
}

/// Everything kept here, the oldest first.
fn load(repo: &Repo) -> Vec<Due> {
    let Ok(list) = std::fs::read_dir(folder(repo)) else { return vec![] };
    let mut all: Vec<Due> = vec![];
    for path in list.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
        match std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Due>(&b).ok()) {
            Some(mut d) if d.format <= FORMAT => {
                let by = std::fs::read_to_string(path.with_extension("cancelled")).ok();
                d.cancelled = by.map(|b| b.trim().to_string());
                all.push(d);
            }
            // (gone since: another process has finished it)
            _ if !path.exists() => {}
            _ => repo.journal_warning(format!("{} cannot be read: its pull request is left alone", path.display())),
        }
    }
    all.sort_by(|a, b| (&a.created, &a.squash).cmp(&(&b.created, &b.squash)));
    all
}

// ---------- the landing ----------

/// What the landing `squash` of `m` (whose record is the commit `record`) will owe its PR, written before the push that
/// publishes it: the push may be the last thing this process does.
pub(crate) struct Prepared(Option<Due>);

pub(crate) fn prepare(repo: &Repo, (m, record): (&BranchMeta, &str), r: &Merged, squash: &str) -> Prepared {
    // (a landing made while the setting is off stays without: turning it on later closes nothing old)
    let Some(pr) = m.pr.as_ref().filter(|_| repo.config.pr.close_after_merge && !repo.is_local_main()) else {
        return Prepared(None);
    };
    // the head GitHub had, when all of it is in what lands; else what lands has to be the PR's head itself
    let known = discussion_at(repo, record).map(|d| d.head_sha).filter(|h| !h.is_empty());
    let pr_head = known.filter(|h| *h == r.head || repo.git.is_ancestor(h, &r.head)).unwrap_or_else(|| r.head.clone());
    let PrRef { host, repo: name, number, url, head_repo, head_branch, .. } = pr.clone();
    let due = Due {
        format: FORMAT,
        task: m.name.clone(),
        host,
        repo: name,
        number,
        url,
        main: repo.main.clone(),
        source_repo: head_repo,
        source_branch: head_branch,
        pr_head,
        head: r.head.clone(),
        squash: squash.to_string(),
        created: now(),
        ..Due::default()
    };
    match save(repo, &due) {
        Ok(()) => Prepared(Some(due)),
        Err(e) => {
            let why = &e.message;
            repo.journal_warning(format!("the pull request {} will not be closed by spruce: {why}", due.key()));
            Prepared(None)
        }
    }
}

impl Prepared {
    /// The remote refused the push: this commit will never be on main.
    pub(crate) fn refused(self, repo: &Repo) {
        if let Some(d) = self.0 {
            remove(repo, &d);
        }
    }
}

/// The landing `squash` was reverted by `by`, which is published now: nothing is completed for it any more, whatever
/// happens to the task's record later.
pub(crate) fn cancel(repo: &Repo, squash: &str, by: &str) {
    for d in load(repo).into_iter().filter(|d| d.squash == squash && d.cancelled.is_none()) {
        // (a file of its own: another process may be writing the landing's)
        if let Err(e) = write(&folder(repo).join(format!("{}.cancelled", d.id())), by.as_bytes()) {
            repo.journal_warning(format!("could not note that {} was reverted: {}", short(squash), e.message));
        }
    }
}

// ---------- completion ----------

/// Which landings to look at.
#[derive(Clone, Copy)]
pub(crate) enum Which<'a> {
    /// All that wait, and those that a revert cancelled. `own`: the landings of this very command.
    All { own: &'a [String] },
    /// Those of one task, also the ones that were left as they are.
    Task(&'a str),
}

impl Which<'_> {
    fn has(&self, d: &Due) -> bool {
        !matches!(self, Which::Task(t) if d.task != *t)
    }

    /// Asked for by name: it is told in any case.
    fn named(&self, d: &Due) -> bool {
        !matches!(self, Which::All { own } if !own.contains(&d.squash))
    }

    /// Only a revert of it is of interest here: it is finished, or was left as it is.
    fn passes(&self, d: &Due) -> bool {
        !self.named(d) && (d.done || d.left.is_some())
    }
}

/// Do what is due for the PRs of landings (see the top of this file). It never fails: what did not work is a warning of
/// `repo` and stays for the next time.
pub(crate) fn complete(repo: &Repo, gh: &Gh, which: Which) -> Vec<Completion> {
    if repo.is_local_main() {
        return vec![]; // main here is not the one GitHub has
    }
    // (nothing is asked, and nothing waited for, when there is nothing)
    if !load(repo).iter().any(|d| which.has(d)) {
        return vec![];
    }
    let done = attempt(repo, gh, which).unwrap_or_else(|e| {
        // (as far as this clone knows: a landing that never was published is not one that waits)
        let waits = |d: &Due| {
            let m = meta::read(&repo.git, &d.task).ok().flatten().map(|(m, _)| m);
            let on_main = matches!(landing(repo, d, m.as_ref()), Landing::Live | Landing::Reverted(_));
            on_main && (!d.done && !which.passes(d) || d.cancelled.is_some())
        };
        let open = load(repo).into_iter().filter(|d| which.has(d) && waits(d));
        open.map(|d| d.told(CompletionState::Pending, Some(e.message.clone()))).collect()
    });
    done.iter().filter_map(Completion::warning).for_each(|w| repo.journal_warning(w));
    done
}

/// What a landing that asks nobody (`--offline`) leaves for later.
pub(crate) fn later(repo: &Repo, own: &str, why: &str) -> Vec<Completion> {
    let mine = load(repo).into_iter().filter(|d| d.squash == own);
    let told: Vec<_> = mine.map(|d| d.told(CompletionState::Pending, Some(why.to_string()))).collect();
    told.iter().filter_map(Completion::warning).for_each(|w| repo.journal_warning(w));
    told
}

/// One process of the clone at a time: what the one before did is read again.
fn attempt(repo: &Repo, gh: &Gh, which: Which) -> Result<Vec<Completion>> {
    let _lock = crate::record_sync::lock_file(repo, "pr-close.lock", PATIENCE).map_err(|e| {
        if e.code() == LOCKED { Error::new(LOCKED, "busy", "another command is completing pull requests") } else { e }
    })?;
    let all: Vec<Due> = load(repo).into_iter().filter(|d| which.has(d)).collect();
    // what others published since (a push answers for the address it went to, a fetch for the one main is read from)
    if all.iter().any(|d| !which.passes(d)) {
        repo.fetch()?;
    }
    // as the files say now: this handle may be older
    let config = crate::config::Config::load_with(&repo.root, &repo.common_dir, repo.is_safe())?.pr;
    let tasks: HashMap<String, BranchMeta> =
        meta::list(&repo.git)?.into_iter().map(|(m, _)| (m.name.clone(), m)).collect();
    let run = Run { repo, gh, config: &config, tasks: &tasks, which };
    Ok(all.into_iter().filter_map(|mut d| run.one(&mut d)).collect())
}

/// Whether a landing still is one.
enum Landing {
    Live,
    /// Reverted by this commit.
    Reverted(String),
    /// Its commit is not on the published main.
    NotOnMain,
    Other(String),
}

/// Why an attempt stopped.
enum Stop {
    /// Not what was landed: it stays as it is.
    Left(String),
    /// Tried again later.
    Later(Error),
}

impl From<Error> for Stop {
    fn from(e: Error) -> Self {
        Stop::Later(e)
    }
}

struct Run<'a> {
    repo: &'a Repo,
    gh: &'a Gh,
    config: &'a crate::config::Pr,
    tasks: &'a HashMap<String, BranchMeta>,
    which: Which<'a>,
}

/// Whether `d` is on the published main as this clone has it, and the landing of its task, by `m`, the task's record.
fn landing(repo: &Repo, d: &Due, m: Option<&BranchMeta>) -> Landing {
    if let Some(by) = &d.cancelled {
        return Landing::Reverted(by.clone());
    }
    if let Some(r) = m.and_then(|m| m.reverted.iter().find(|r| r.merged_as == d.squash)) {
        return Landing::Reverted(r.reverted_by.clone());
    }
    let main = repo.main_head();
    let on = |main: &String| *main == d.squash || repo.git.is_ancestor(&d.squash, main);
    if repo.main != d.main || !main.as_ref().is_some_and(on) {
        return Landing::NotOnMain;
    }
    let Some(m) = m else { return Landing::Other(format!("there is no task {} any more", d.task)) };
    if m.status != Status::Merged || m.merged_as.as_deref() != Some(d.squash.as_str()) {
        return Landing::Other(format!("the record of {} does not say it landed as {}", d.task, short(&d.squash)));
    }
    match &m.pr {
        Some(p) if p.number == d.number && same(&p.repo, &d.repo) && same(&p.host, &d.host) => Landing::Live,
        Some(p) => Landing::Other(format!("{} has another pull request now, {}", d.task, p.key())),
        None => Landing::Other(format!("{} has no pull request any more", d.task)),
    }
}

impl Run<'_> {
    /// `None`: nothing to say of it.
    fn one(&self, d: &mut Due) -> Option<Completion> {
        let repo = self.repo;
        match landing(repo, d, self.tasks.get(&d.task)) {
            Landing::Reverted(by) => return Some(self.cancelled(d, &by)),
            Landing::NotOnMain => {
                // still being pushed, or never: nothing may be closed for it
                let age = crate::fetched::now_ms().saturating_sub(crate::util::ts_ms(&d.created).max(0) as u64);
                if d.comment.is_none() && d.posted_as.is_empty() && u128::from(age) > NEVER.as_millis() {
                    remove(repo, d);
                }
                let own = matches!(self.which, Which::All { .. }) && self.which.named(d);
                let why = || format!("a fetch from {} does not have this commit on {}", repo.remote, d.main);
                return own.then(|| d.told(CompletionState::Pending, Some(why())));
            }
            Landing::Other(_) if d.done || self.which.passes(d) => return None,
            Landing::Other(why) => return Some(self.leave(d, why)),
            Landing::Live if self.which.passes(d) => return None,
            Landing::Live => {}
        }
        if d.done {
            let state = if d.closed == Some(true) { CompletionState::Closed } else { CompletionState::AlreadyClosed };
            return Some(d.told(state, None));
        }
        if !self.config.close_after_merge {
            return self.which.named(d).then(|| d.told(CompletionState::Off, None));
        }
        d.left = None;
        match self.live(d) {
            Ok(why) => {
                d.done = true;
                let state =
                    if d.closed == Some(true) { CompletionState::Closed } else { CompletionState::AlreadyClosed };
                if d.comment.is_none() {
                    remove(repo, d); // nothing is there that a revert would have to correct
                } else if let Err(e) = save(repo, d) {
                    return Some(d.told(CompletionState::Pending, Some(e.message.clone())));
                }
                Some(d.told(state, why))
            }
            Err(Stop::Left(why)) => Some(self.leave(d, why)),
            Err(Stop::Later(e)) => Some(self.pending(d, &e)),
        }
    }

    fn pending(&self, d: &Due, e: &Error) -> Completion {
        // (what is known of it so far was saved with each step)
        d.told(CompletionState::Pending, Some(e.message.lines().next().unwrap_or_default().trim().to_string()))
    }

    fn leave(&self, d: &mut Due, why: String) -> Completion {
        d.left = Some(why.clone());
        let _ = save(self.repo, d);
        d.told(CompletionState::Left, Some(why))
    }

    /// The same by the record as it is at this moment: another process may have reverted it since.
    fn landing_now(&self, d: &Due) -> std::result::Result<(), Stop> {
        let m = meta::read(&self.repo.git, &d.task)?.map(|(m, _)| m);
        let noted = folder(self.repo).join(format!("{}.cancelled", d.id())).exists();
        match landing(self.repo, d, m.as_ref()) {
            Landing::Live if !noted => Ok(()),
            _ => Err(Stop::Later(Error::new(GENERAL, "landing_changed", "its landing was reverted meanwhile"))),
        }
    }

    /// Comment, close, delete. Every step is saved before the next one. `Ok`: why the source branch stays, if there is
    /// something to say of it.
    fn live(&self, d: &mut Due) -> std::result::Result<Option<String>, Stop> {
        let (repo, gh) = (self.repo, self.gh);
        let landed_in = gh::repo_of_remote(repo, gh, &repo.remote)?;
        if !same(&landed_in.repo, &d.repo) || !same(&landed_in.host, &d.host) {
            return Err(Stop::Left(format!("it landed in {}, the pull request is in {}", landed_in.repo, d.repo)));
        }
        let mut v = self.ask(d)?;
        if is_open(&v) && d.closed.is_some() {
            return Err(Stop::Left("it was opened again after it had been closed".into())); // who did wants it open
        }
        if is_open(&v) {
            self.is_what_landed(d, &v)?;
            self.comment(d)?;
            // it may have got a new head, or its landing a revert, while the comment was written
            self.landing_now(d)?;
            v = self.ask(d)?;
            if is_open(&v) {
                self.is_what_landed(d, &v)?;
                let closed =
                    gh.api_patch(&repo.root, &d.host, &d.api(&format!("pulls/{}", d.number)), "state", "closed")?;
                if closed["state"] != "closed" {
                    return Err(Error::new(GENERAL, "gh_output", "GitHub did not say that it is closed").into());
                }
            }
            d.closed = Some(true);
            save(repo, d)?;
        } else if d.closed.is_none() {
            // closed by somebody, or by an earlier attempt whose answer got lost
            if d.comment.is_none() && !d.posted_as.is_empty() {
                d.comment = self.find_comment(d, &d.posted_as)?.map(|(c, _)| c);
            }
            d.closed = Some(d.comment.is_some());
            save(repo, d)?;
        }
        if !self.config.delete_branch_after_merge || d.branch_deleted {
            return Ok(None);
        }
        self.delete_source(d, &v)
    }

    fn ask(&self, d: &Due) -> std::result::Result<Value, Stop> {
        let v = self.gh.api(&self.repo.root, &d.host, &d.api(&format!("pulls/{}", d.number)))?;
        let there = v["base"]["repo"]["full_name"].as_str().unwrap_or_default();
        if v["number"].as_u64() != Some(d.number) || !same(there, &d.repo) {
            let n = v["number"].as_u64().unwrap_or_default();
            return Err(Stop::Left(format!("GitHub answered with {there}#{n} for {}", d.key())));
        }
        Ok(v)
    }

    /// The open PR `v` still asks for exactly what was landed.
    fn is_what_landed(&self, d: &Due, v: &Value) -> std::result::Result<(), Stop> {
        let base = v["base"]["ref"].as_str().unwrap_or_default();
        if base != d.main {
            return Err(Stop::Left(format!("it is for {base}, the task landed in {}", d.main)));
        }
        self.source(d, v).map_err(Stop::Left)?;
        let head = v["head"]["sha"].as_str().unwrap_or_default();
        if head != d.pr_head && head != d.head {
            return Err(Stop::Left(format!("its head is {} now, {} was landed", short(head), short(&d.pr_head))));
        }
        Ok(())
    }

    /// It comes from the branch it came from. (GitHub names no repository when a fork was deleted.)
    fn source(&self, d: &Due, v: &Value) -> std::result::Result<(), String> {
        let from = v["head"]["repo"]["full_name"].as_str();
        let branch = v["head"]["ref"].as_str();
        let other = |was: &Option<String>, is: Option<&str>| was.as_deref().zip(is).is_some_and(|(a, b)| !same(a, b));
        if other(&d.source_repo, from) || d.source_branch.is_some() && d.source_branch.as_deref() != branch {
            let was =
                format!("{}:{}", d.source_repo.as_deref().unwrap_or("?"), d.source_branch.as_deref().unwrap_or("?"));
            return Err(format!("it comes from {}:{} now, not from {was}", from.unwrap_or("?"), branch.unwrap_or("?")));
        }
        Ok(())
    }

    /// The one comment about this landing: found, or posted.
    fn comment(&self, d: &mut Due) -> std::result::Result<(), Stop> {
        if d.comment.is_some() {
            return Ok(());
        }
        let me = self.gh.viewer(&self.repo.root, &d.host)?;
        let mut authors = d.posted_as.clone();
        if !authors.iter().any(|a| same(a, &me)) {
            authors.push(me);
        }
        if let Some((c, _)) = self.find_comment(d, &authors)? {
            d.comment = Some(c);
        } else {
            let text = d.landed_text();
            self.repo.safe_texts("pull request comment", &[("pull-request#comment", &text)])?;
            self.landing_now(d)?;
            // on the disk before it is posted: after a lost answer it is looked for under this name
            d.posted_as = authors;
            save(self.repo, d)?;
            let path = d.api(&format!("issues/{}/comments", d.number));
            let c = self.gh.api_post(&self.repo.root, &d.host, &path, &[("body", &text)])?;
            let id = c["id"].as_u64().ok_or_else(|| Error::new(GENERAL, "gh_output", "GitHub named no comment"))?;
            d.comment = Some((id, data::s(&c, "html_url")));
        }
        Ok(save(self.repo, d)?)
    }

    /// The comment with the mark of this landing by one of `authors`, and its author. Others can write that line too: theirs
    /// is none.
    #[allow(clippy::type_complexity)]
    fn find_comment(&self, d: &Due, authors: &[String]) -> Result<Option<((u64, String), Value)>> {
        let path = d.api(&format!("issues/{}/comments?per_page=100", d.number));
        let all = self.gh.api_pages(&self.repo.root, &d.host, &path, None)?;
        let ours = |c: &&Value| {
            let by = c["user"]["login"].as_str().unwrap_or_default();
            d.is_marked(c) && authors.iter().any(|a| same(a, by))
        };
        let found = all.iter().filter(ours).filter_map(|c| Some(((c["id"].as_u64()?, data::s(c, "html_url")), c)));
        Ok(found.min_by_key(|((id, _), _)| *id).map(|(c, v)| (c, v.clone())))
    }

    /// `Ok`: why the branch stays, or nothing when it is gone.
    fn delete_source(&self, d: &mut Due, v: &Value) -> std::result::Result<Option<String>, Stop> {
        let repo = self.repo;
        let stays = |why: String| Ok(Some(format!("its source branch stays: {why}")));
        let (from, branch) = (v["head"]["repo"]["full_name"].as_str(), v["head"]["ref"].as_str().unwrap_or_default());
        if !from.is_some_and(|f| same(f, &d.repo)) {
            return stays("it is not in this repository".into());
        }
        if let Err(why) = self.source(d, v) {
            return stays(why);
        }
        if branch.is_empty() || branch == repo.main || v["base"]["ref"].as_str() == Some(branch) {
            return stays(format!("{branch} is no task branch"));
        }
        if self.tasks.get(branch).is_some_and(|m| m.status == Status::Open) {
            return stays(format!("the task {branch} is open"));
        }
        let head = v["head"]["sha"].as_str().unwrap_or_default().to_string();
        let Some(now) = repo.remote_head(branch) else { return Ok(None) };
        if now != head || head != d.pr_head && head != d.head {
            return stays(format!("{branch} is at {} now, {} was landed", short(&now), short(&d.pr_head)));
        }
        self.landing_now(d)?;
        // (only while it still is at that commit there)
        match repo.push(&[RefUpdate { src: None, dst: format!("refs/heads/{branch}"), expect: Some(head) }]) {
            Ok(()) => {
                d.branch_deleted = true;
                Ok(None)
            }
            Err(e) if e.slug == "remote_moved" => stays(format!("{branch} has moved on")),
            Err(mut e) => {
                e.message = format!("it is closed, its source branch {branch} could not be deleted: {}", e.message);
                Err(e.into())
            }
        }
    }

    // ---------- a landing that was reverted ----------

    fn cancelled(&self, d: &mut Due, by: &str) -> Completion {
        match self.correct(d, by) {
            Ok(why) => {
                remove(self.repo, d);
                d.told(CompletionState::Cancelled, why)
            }
            Err(e) => {
                cancel(self.repo, &d.squash, by);
                let mut c = self.pending(d, &e);
                let why = c.why.unwrap_or_default();
                c.why = Some(format!("it was reverted by {}, and the comment does not say so yet: {why}", short(by)));
                c
            }
        }
    }

    /// Say in spruce's own comment that the landing was reverted. `Ok`: why there is nothing to correct after all.
    fn correct(&self, d: &mut Due, by: &str) -> Result<Option<String>> {
        if d.comment.is_none() && d.posted_as.is_empty() {
            return Ok(None); // nothing was ever said
        }
        let (repo, gh) = (self.repo, self.gh);
        let at = |id: u64| d.api(&format!("issues/comments/{id}"));
        let found = match &d.comment {
            Some((id, _)) => match gh.api(&repo.root, &d.host, &at(*id)) {
                Ok(c) => Some(c),
                Err(e) if e.message.contains("HTTP 404") => None,
                Err(e) => return Err(e),
            },
            None => self.find_comment(d, &d.posted_as)?.map(|(_, c)| c),
        };
        let Some(c) = found else { return Ok(Some("there is no comment of spruce any more".into())) };
        let author = data::s(&c["user"], "login");
        if !d.is_marked(&c) || !d.posted_as.iter().any(|a| same(a, &author)) {
            return Ok(Some("the comment is not spruce's any more, and stays as it is".into()));
        }
        let text = d.cancelled_text(by);
        if data::s(&c, "body").replace("\r\n", "\n").trim_end() == text {
            return Ok(None); // the answer to an earlier try got lost
        }
        let me = gh.viewer(&repo.root, &d.host)?;
        if !same(&me, &author) {
            return Err(Error::new(GENERAL, "not_ours", format!("@{author} wrote it, and gh is logged in as @{me}")));
        }
        repo.safe_texts("pull request comment", &[("pull-request#comment", &text)])?;
        let id = c["id"].as_u64().unwrap_or_default();
        gh.api_patch(&repo.root, &d.host, &at(id), "body", &text)?;
        d.comment = Some((id, data::s(&c, "html_url")));
        Ok(None)
    }
}

fn is_open(v: &Value) -> bool {
    matches!(data::state_of(v), PrState::Open | PrState::Draft)
}

/// Names on GitHub do not tell upper case from lower case.
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

//! What the project's remote really has of journals and records, who can read it there, and how to take away what says too
//! much (SPEC.md section 6): the facts of `spruce doctor`. Only looks: refs are listed on the server itself, not in the
//! remote-tracking refs. What tells a safe copy from an old one is read here when this clone has it, else fetched into a
//! folder that goes away. Nothing is deleted, here or there. Names of refs and counts come out, never what is in them.
//!
//! All of it ends at the time the caller gives. A git or a `gh` that has not answered by then is stopped; what those
//! started in turn (an ssh) stays in the caller's process group, and is the caller's to stop.

use crate::anonymous::{Kind, is_id};
use crate::error::{Error, GENERAL, Result};
use crate::git::Git;
use crate::journal_summary as summary;
use crate::journal_sync::{META_PREFIX, Ns};
use crate::records::{BRANCHES, LOCKS, MARKS, TARGETS};
use crate::repo::Repo;
use crate::util::sh_quote;
use crate::visibility;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// What a ref on the remote is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    JournalFull,
    JournalLegacy,
    JournalPublic,
    TaskFull,
    TaskPublic,
    MarkFull,
    MarkPublic,
    SummaryFull,
    SummaryPublic,
    Locks,
    Other,
}

use Class::*;

impl Class {
    pub const ALL: [Class; 11] = [
        JournalFull,
        JournalLegacy,
        JournalPublic,
        SummaryFull,
        SummaryPublic,
        TaskFull,
        TaskPublic,
        MarkFull,
        MarkPublic,
        Locks,
        Other,
    ];

    /// Its name in JSON.
    pub fn key(self) -> &'static str {
        match self {
            JournalFull => "journals_full",
            JournalLegacy => "journals_legacy_metadata",
            JournalPublic => "journals_metadata",
            TaskFull => "tasks_full",
            TaskPublic => "tasks_anonymous",
            MarkFull => "marks_full",
            MarkPublic => "marks_anonymous",
            SummaryFull => "summaries_full",
            SummaryPublic => "summaries_anonymous",
            Locks => "locks",
            Other => "other",
        }
    }

    /// For a person, after how many there are.
    pub fn says(self) -> &'static str {
        match self {
            JournalFull => "full journal(s): prompts, output, files, names",
            JournalLegacy => "old metadata journal(s): may hold prompts, commands and names",
            JournalPublic => "metadata journal(s) without text or names",
            TaskFull => "full task(s): descriptions, reviews, names",
            TaskPublic => "anonymous task(s)",
            MarkFull => "full mark ref(s): names, reasons, people",
            MarkPublic => "anonymous mark ref(s)",
            SummaryFull => "full summaries of pruned journals: names, paths, tokens",
            SummaryPublic => "anonymous summaries of pruned journals",
            Locks => "lock table(s): people, branches, paths and reasons, published as they are",
            Other => "other ref(s) of spruce",
        }
    }

    /// It may tell more than a public copy does.
    pub fn is_unsafe(self) -> bool {
        matches!(self, JournalFull | JournalLegacy | TaskFull | MarkFull | SummaryFull)
    }

    /// By the name alone; `true`: only its content can tell it is the safe one.
    fn of(r: &str) -> Option<(Class, bool)> {
        let id = |kind, name: &str| is_id(kind, name);
        Some(if r.starts_with(crate::journal::PREFIX) {
            (JournalFull, false)
        } else if let Some(name) = r.strip_prefix(crate::journal_sync::META_PREFIX) {
            (JournalLegacy, id(Kind::Session, name))
        } else if r.starts_with(summary::PREFIX) {
            (SummaryFull, r == summary::refname(Ns::Meta))
        } else if let Some(name) = r.strip_prefix(BRANCHES) {
            (TaskFull, id(Kind::Task, name))
        } else if let Some(name) = r.strip_prefix(MARKS) {
            (MarkFull, id(Kind::Mark, name))
        } else if let Some(name) = r.strip_prefix(TARGETS) {
            // (it names a commit of the code: nothing in it to look at)
            (if id(Kind::Mark, name) { MarkPublic } else { MarkFull }, false)
        } else if r.starts_with(LOCKS) {
            (Locks, false)
        } else if r.starts_with("refs/spruce/") {
            (Other, false)
        } else {
            return None;
        })
    }

    /// What it is when all of its history is as this spruce makes public copies.
    fn when_safe(self) -> Class {
        match self {
            JournalLegacy => JournalPublic,
            TaskFull => TaskPublic,
            MarkFull => MarkPublic,
            SummaryFull => SummaryPublic,
            c => c,
        }
    }
}

/// A ref of spruce on a server.
#[derive(Clone, Debug)]
pub struct Found {
    pub name: String,
    pub class: Class,
    /// Its content could not be looked at: `class` is the worse of what it may be.
    pub unread: bool,
    /// It says too much, and not all that is in it was found in this clone: deleting it loses that.
    pub only_there: bool,
}

/// What a server has.
#[derive(Clone, Debug)]
pub struct There {
    /// No ref at all, of code neither.
    pub empty: bool,
    pub refs: Vec<Found>,
}

/// One push URL of the remote.
pub struct Server {
    /// As git resolves it: it may hold a password.
    pub url: String,
    /// `None`: no answer in time.
    pub found: Result<Option<There>>,
}

/// Where the project's pushes go, who can read it there and what they send.
pub struct Destination {
    /// The object `publication` of commands that publish.
    pub json: Value,
    /// The same in one line.
    pub line: String,
    /// There was no answer in time. A push asks again and waits longer, so it may send something else than this says.
    pub late: bool,
}

/// Asked now; no push goes by this answer.
pub fn destination(repo: &Repo, until: Instant) -> Destination {
    let to = visibility::ask(repo, visibility::urls(repo, &repo.remote), Some(until));
    Destination { json: visibility::json(repo, &to), line: visibility::line(repo, &to), late: to.is_late() }
}

/// What the project's remote has: each push URL is asked now, all at once.
pub fn servers(repo: &Repo, until: Instant) -> Vec<Server> {
    let (git, urls) = (&repo.git, visibility::urls(repo, &repo.remote));
    let found: Vec<_> = std::thread::scope(|s| {
        let asked: Vec<_> = urls.iter().map(|u| s.spawn(move || look(git, u, until))).collect();
        asked.into_iter().map(|a| a.join().unwrap_or(Ok(None))).collect()
    });
    urls.into_iter().zip(found).map(|(url, found)| Server { url, found }).collect()
}

/// What git answers; `None`: it had not ended by `until`, and was stopped. The message of an error is what git said, and
/// no more: the caller sorts it.
fn within(git: &Git, args: &[&str], input: Option<&str>, until: Instant) -> Result<Option<String>> {
    let args = [&["-c", "core.fsmonitor=false", "-c", "credential.interactive=never"], args].concat();
    let left = until.saturating_duration_since(Instant::now());
    let Some(out) = git.spawn_wait(&args, input.map(str::as_bytes), Some(left), &|| true)? else { return Ok(None) };
    match out.status.success() {
        true => Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned())),
        false => Err(Error::new(GENERAL, "git", String::from_utf8_lossy(&out.stderr))),
    }
}

fn look(git: &Git, url: &str, until: Instant) -> Result<Option<There>> {
    // all of its refs: a server that has none is another thing than one without refs of spruce
    let Some(text) = within(git, &["ls-remote", "--quiet", "--", url], None, until)? else { return Ok(None) };
    let all = crate::records::parse(&text, '\t');
    let (mut refs, mut doubtful) = (vec![], vec![]);
    // (git makes no ref with a control character; a server may say anything, and names are shown and put into commands)
    for (name, id) in all.iter().filter(|(name, _)| !name.contains(char::is_control)) {
        if let Some((class, look)) = Class::of(name) {
            if look {
                doubtful.push((refs.len(), id.clone()));
            }
            refs.push(Found { name: name.clone(), class, unread: look, only_there: false });
        }
    }
    // most of them are here already: this clone's own, and those a fetch brought
    let doubtful = settle(git, &mut refs, doubtful, until);
    if !doubtful.is_empty() {
        let _ = bring(git, url, &mut refs, doubtful, until);
    }
    let gone: Vec<usize> = (0..refs.len()).filter(|i| refs[*i].class.is_unsafe() && !refs[*i].unread).collect();
    let named: Vec<(&str, &str)> =
        gone.iter().map(|i| (refs[*i].name.as_str(), all[&refs[*i].name].as_str())).collect();
    let here = here(git, &named, until);
    for (i, here) in gone.into_iter().zip(here) {
        refs[i].only_there = !here;
    }
    Ok(Some(There { empty: all.is_empty(), refs }))
}

/// Of each of `refs` (name, commit) of a server: whether all that is in it was found in this clone, behind a ref of its
/// own. Remote-tracking refs do not count: they go when the server's do. Journals go from a clone by themselves when the
/// server has them ([`crate::journal_gc`]).
fn here(git: &Git, refs: &[(&str, &str)], until: Instant) -> Vec<bool> {
    let ask = |args: &[&str], input: Option<&str>| within(git, args, input, until).ok().flatten();
    let list = ["for-each-ref", "--format=%(refname) %(objectname)", "refs/spruce/", "refs/marks/"];
    let said = ask(&list, None).unwrap_or_default();
    let mine: HashMap<&str, &str> = said
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(r, _)| !r.starts_with("refs/spruce/remotes/"))
        .collect();
    // (old metadata was made of the journal; a mark that moved here is on a commit of the project all the same)
    let made_of = |r: &str| r.strip_prefix(META_PREFIX).map(|s| format!("{}{s}", crate::journal::PREFIX));
    let named = |r: &str, id: &str| {
        mine.get(r).is_some_and(|c| *c == id || r.starts_with(TARGETS))
            || made_of(r).is_some_and(|j| mine.contains_key(&*j))
    };
    let mut found: Vec<bool> = refs.iter().map(|(r, id)| named(r, id)).collect();
    let rest: Vec<&str> = refs.iter().zip(&found).filter(|(_, here)| !**here).map(|((_, id), _)| *id).collect();
    if rest.is_empty() {
        return found;
    }
    // this clone may be further: what is here and behind none of its refs is not in the answer of the second question
    let known = ask(&["cat-file", "--batch-check=%(objectname)"], Some(&(rest.join("\n") + "\n"))).unwrap_or_default();
    let known: Vec<&str> = known.lines().filter(|l| !l.contains(' ')).collect();
    let input: String =
        known.iter().map(|c| format!("{c}\n")).chain(mine.values().map(|c| format!("^{c}\n"))).collect();
    let Some(beyond) = ask(&["rev-list", "--ignore-missing", "--stdin"], Some(&input)) else { return found };
    let beyond: HashSet<&str> = beyond.lines().collect();
    for ((_, id), here) in refs.iter().zip(&mut found) {
        *here |= known.contains(id) && !beyond.contains(id);
    }
    found
}

/// Read `doubtful` (indexes into `refs`, with their commits) from the server and settle them.
fn bring(git: &Git, url: &str, refs: &mut [Found], doubtful: Vec<(usize, String)>, until: Instant) -> Result<()> {
    let place = crate::safe::quarantine::Quarantine::outside(git)?;
    for some in doubtful.chunks(400) {
        let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head", "--no-recurse-submodules"];
        args.extend(["--no-auto-maintenance", "--refmap=", "--", url]);
        args.extend(some.iter().map(|(i, _)| refs[*i].name.as_str()));
        if !matches!(within(place.git(), &args, None, until), Ok(Some(_))) {
            // (what came before it is looked at all the same)
            break;
        }
    }
    settle(place.git(), refs, doubtful, until);
    Ok(())
}

/// Tell the safe ones among `doubtful` from those that only have such a name. Returns those `git` has not all of.
fn settle(git: &Git, refs: &mut [Found], doubtful: Vec<(usize, String)>, until: Instant) -> Vec<(usize, String)> {
    let named: Vec<(&str, &str)> = doubtful.iter().map(|(i, id)| (refs[*i].name.as_str(), id.as_str())).collect();
    // what is here, and as the server has it
    let git = git.with_env("GIT_NO_LAZY_FETCH", "1").with_env("GIT_NO_REPLACE_OBJECTS", "1");
    let answers = all_public(&git, &named, until);
    let mut left = vec![];
    for ((i, id), answer) in doubtful.into_iter().zip(answers) {
        let f = &mut refs[i];
        match answer {
            Some(safe) => (f.unread, f.class) = (false, if safe { f.class.when_safe() } else { f.class }),
            None => left.push((i, id)),
        }
    }
    left
}

/// The one file of a record or a step.
fn file_of(r: &str) -> &'static str {
    match () {
        _ if r.starts_with(crate::journal_sync::META_PREFIX) => "event.json",
        _ if r.starts_with(MARKS) => "mark.toml",
        // (a file for each session: [`summary::is_public`])
        _ if r.starts_with(summary::PREFIX) => "",
        _ => "branch.toml",
    }
}

/// Of each of `refs` (name, commit): whether every commit of its history is one of a public copy, with nothing but its
/// file. `None`: not all of that is in the store of `git`, or the time was over.
fn all_public(git: &Git, refs: &[(&str, &str)], until: Instant) -> Vec<Option<bool>> {
    let mut answers = vec![None; refs.len()];
    for (i, (_, tip)) in refs.iter().enumerate().filter(|(_, (r, _))| r.starts_with(summary::PREFIX)) {
        answers[i] = summary::is_public(git, tip, |args| within(git, args, None, until).ok().flatten());
    }
    // the few before the many: a journal has a commit for each step
    for file in ["mark.toml", "branch.toml", "event.json"] {
        let these: Vec<usize> = (0..refs.len()).filter(|i| file_of(refs[*i].0) == file).collect();
        let Some(one) = these.first().map(|i| refs[*i].0) else { continue };
        let tips: String = these.iter().map(|i| format!("{}\n", refs[*i].1)).collect();
        // one history after the other, so that when time runs out some are known to their ends (a last commit that is not
        // here is left out; what is missing below one that is here makes git fail)
        let listed = within(git, &["rev-list", "--ignore-missing", "--topo-order", "--stdin"], Some(&tips), until);
        let Ok(Some(listed)) = listed else { continue };
        let commits: Vec<&str> = listed.lines().collect();
        let mut read: HashMap<&str, (Option<bool>, Option<String>)> = HashMap::new();
        for some in commits.chunks(200) {
            if Instant::now() >= until {
                break;
            }
            let specs = some.iter().flat_map(|c| [c.to_string(), format!("{c}^{{tree}}"), format!("{c}:{file}")]);
            let Ok(objects) = git.read_many(&specs.collect::<Vec<_>>()) else { break };
            read.extend(some.iter().zip(objects.chunks(3)).map(|(c, o)| (*c, one_public(one, file, c.len() / 2, o))));
        }
        for i in these {
            let mut at = refs[i].1;
            answers[i] = loop {
                match read.get(at) {
                    Some((Some(true), Some(parent))) => at = parent,
                    Some((answer, _)) => break *answer,
                    None => break None,
                }
            };
        }
    }
    answers
}

/// Whether a commit, its tree and its `file` are those of a public copy, and its parent. `None`: one of them is not here.
/// `r`: a ref of that kind. `id`: the length of an object id in a tree.
fn one_public(r: &str, file: &str, id: usize, objects: &[Option<Vec<u8>>]) -> (Option<bool>, Option<String>) {
    let [Some(commit), Some(tree), text] = objects else { return (None, None) };
    // one entry: its mode, its name, a NUL and an object id
    if tree.strip_prefix(format!("100644 {file}\0").as_bytes()).is_none_or(|rest| rest.len() != id) {
        return (Some(false), None);
    }
    let Some(text) = text else { return (None, None) };
    let (Ok(commit), Ok(text)) = (std::str::from_utf8(commit), std::str::from_utf8(text)) else {
        return (Some(false), None);
    };
    let public = match r.starts_with(crate::journal_sync::META_PREFIX) {
        true => crate::journal_sync::is_public(commit, text),
        false => crate::record_public::is_public(r, commit, text),
    };
    let head = commit.lines().take_while(|l| !l.is_empty());
    let parent = head.filter_map(|l| l.strip_prefix("parent ")).next().map(String::from);
    (Some(public), parent)
}

/// Refs in one command.
const AT_ONCE: usize = 50;

/// The commands that delete `refs` at `to` (the name of a remote, or an address).
pub fn removal(to: &str, refs: &[&str]) -> Vec<String> {
    let command = |some: &[&str]| {
        let names: Vec<String> = some.iter().map(|r| sh_quote(r)).collect();
        format!("git push {} --delete {}", sh_quote(to), names.join(" "))
    };
    refs.chunks(AT_ONCE).map(command).collect()
}

/// The commands that bring `refs` from `to` into this clone, under the same names.
pub fn bringing(to: &str, refs: &[&str]) -> Vec<String> {
    let command = |some: &[&str]| {
        let names: Vec<String> = some.iter().map(|r| sh_quote(&format!("{r}:{r}"))).collect();
        format!("git fetch {} {}", sh_quote(to), names.join(" "))
    };
    refs.chunks(AT_ONCE).map(command).collect()
}

/// What deleting them does not do.
pub const LIMITS: &str = "Deleting a ref does not guarantee that its data is gone: the server may keep the objects and \
                          serve them by id, and clones, forks, caches and backups made before have them. Ask the host to \
                          purge them, and revoke every credential that was published.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_by_name() {
        let of = |r: &str| Class::of(r);
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(of("refs/spruce/journal/s1"), Some((JournalFull, false)));
        assert_eq!(of("refs/spruce/journal-meta/s1"), Some((JournalLegacy, false)));
        assert_eq!(of(&format!("refs/spruce/journal-meta/session-{id}")), Some((JournalLegacy, true)));
        assert_eq!(of(&format!("refs/spruce/branches/task-{id}")), Some((TaskFull, true)));
        assert_eq!(of("refs/spruce/branches/fix"), Some((TaskFull, false)));
        assert_eq!(of("refs/spruce/marks/prod"), Some((MarkFull, false)));
        assert_eq!(of("refs/marks/prod"), Some((MarkFull, false)));
        assert_eq!(of(&format!("refs/marks/mark-{id}")), Some((MarkPublic, false)));
        assert_eq!(of("refs/spruce/locks/table"), Some((Locks, false)));
        assert_eq!(of("refs/spruce/summaries/journal"), Some((SummaryFull, false)));
        assert_eq!(of("refs/spruce/summaries/journal-meta"), Some((SummaryFull, true)));
        assert_eq!(of("refs/heads/main"), None);
    }

    #[test]
    fn commands_are_quoted_and_cut() {
        let one = removal("origin", &["refs/spruce/branches/it's $(x)"]);
        assert_eq!(one, ["git push origin --delete 'refs/spruce/branches/it'\\''s $(x)'"]);
        assert_eq!(removal("origin", &["r"; 101]).len(), 3);
        assert!(removal("origin", &[]).is_empty());
    }
}

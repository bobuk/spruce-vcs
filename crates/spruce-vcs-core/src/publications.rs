//! `spruce doctor`: what the project's remote really has of journals and records, who can read it there, and how to take
//! away what says too much (SPEC.md section 6). Only looks: refs are listed on the server itself, not in the
//! remote-tracking refs, and what has to be read to tell a safe copy from an old one is fetched into a folder that goes
//! away. Nothing is deleted, here or there, with `--fix` neither. Its answer has names of refs and counts, never what is in
//! them.

use crate::anonymous::{Kind, is_id};
use crate::error::Result;
use crate::git::Git;
use crate::journal_dest::scrub;
use crate::ops::throwaway::quote;
use crate::output::Out;
use crate::records::{BRANCHES, LOCKS, MARKS, TARGETS};
use crate::repo::Repo;
use crate::visibility::{self, Visibility};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What a ref on the remote is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    JournalFull,
    JournalLegacy,
    JournalPublic,
    TaskFull,
    TaskPublic,
    MarkFull,
    MarkPublic,
    Locks,
    Other,
}

use Class::*;

const CLASSES: [Class; 9] =
    [JournalFull, JournalLegacy, JournalPublic, TaskFull, TaskPublic, MarkFull, MarkPublic, Locks, Other];

impl Class {
    fn key(self) -> &'static str {
        match self {
            JournalFull => "journals_full",
            JournalLegacy => "journals_legacy_metadata",
            JournalPublic => "journals_metadata",
            TaskFull => "tasks_full",
            TaskPublic => "tasks_anonymous",
            MarkFull => "marks_full",
            MarkPublic => "marks_anonymous",
            Locks => "locks",
            Other => "other",
        }
    }

    fn says(self) -> &'static str {
        match self {
            JournalFull => "full journal(s): prompts, output, files, names",
            JournalLegacy => "old metadata journal(s): may hold prompts, commands and names",
            JournalPublic => "metadata journal(s) without text or names",
            TaskFull => "full task record(s): descriptions, reviews, names",
            TaskPublic => "anonymous task record(s)",
            MarkFull => "full mark ref(s): names, reasons, people",
            MarkPublic => "anonymous mark ref(s)",
            Locks => "lock table(s): people, branches, paths and reasons, published as they are",
            Other => "other ref(s) of spruce",
        }
    }

    /// It may tell more than a public copy does.
    fn is_unsafe(self) -> bool {
        matches!(self, JournalFull | JournalLegacy | TaskFull | MarkFull)
    }

    /// By the name alone; `true`: only its content can tell it is the safe one.
    fn of(r: &str) -> Option<(Class, bool)> {
        let id = |kind, name: &str| is_id(kind, name);
        Some(if r.starts_with(crate::journal::PREFIX) {
            (JournalFull, false)
        } else if let Some(name) = r.strip_prefix(crate::journal_sync::META_PREFIX) {
            (JournalLegacy, id(Kind::Session, name))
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
            c => c,
        }
    }
}

struct Found {
    name: String,
    class: Class,
    /// Its content could not be looked at: taken for the worse.
    unread: bool,
}

/// One push URL of the remote.
struct Server {
    /// Without a password.
    url: String,
    state: Result<(bool, Vec<Found>)>,
}

/// Every commit of `tip` is one of a public copy, and has nothing but its one file.
fn all_public(git: &Git, r: &str, tip: &str) -> Result<bool> {
    let journal = r.starts_with(crate::journal_sync::META_PREFIX);
    let file = match () {
        _ if journal => "event.json",
        _ if r.starts_with(MARKS) => "mark.toml",
        _ => "branch.toml",
    };
    let look = |commits: &[&str]| -> Result<bool> {
        let specs = commits.iter().flat_map(|c| [c.to_string(), format!("{c}^{{tree}}"), format!("{c}:{file}")]);
        let objects = git.read_many(&specs.collect::<Vec<_>>())?;
        Ok(objects.chunks(3).all(|o| {
            let [Some(commit), Some(tree), Some(text)] = o else { return false };
            let (Ok(commit), Ok(text)) = (std::str::from_utf8(commit), std::str::from_utf8(text)) else { return false };
            // one entry: its mode, its name, a NUL and an object id
            let alone =
                tree.strip_prefix(format!("100644 {file}\0").as_bytes()).is_some_and(|id| id.len() == tip.len() / 2);
            alone
                && match journal {
                    true => crate::journal_sync::is_public(commit, text),
                    false => crate::record_public::is_public(r, commit, text),
                }
        }))
    };
    // (the last one tells most of the time)
    if !look(&[tip])? {
        return Ok(false);
    }
    let all = git.run(&["rev-list", tip])?;
    let all: Vec<&str> = all.lines().collect();
    for some in all.chunks(200) {
        if !look(some)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Tell the safe ones among `refs` (indexes into `found`, with their ids) from those that only have such a name.
fn read(repo: &Repo, url: &str, found: &mut [Found], refs: &[(usize, String)]) -> Result<()> {
    let place = crate::safe::quarantine::Quarantine::to_look(&repo.git)?;
    let git = place.git();
    for some in refs.chunks(400) {
        let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head", "--no-recurse-submodules"];
        args.extend(["--no-auto-maintenance", "--refmap=", url]);
        args.extend(some.iter().map(|(i, _)| found[*i].name.as_str()));
        git.run(&args)?;
    }
    for (i, id) in refs {
        let f = &mut found[*i];
        match all_public(git, &f.name, id) {
            Ok(true) => f.class = f.class.when_safe(),
            Ok(false) => {}
            Err(_) => f.unread = true,
        }
    }
    Ok(())
}

fn look(repo: &Repo, url: &str) -> Server {
    let listed = || -> Result<(bool, Vec<Found>)> {
        // all of them: a server that has none is another thing than one without refs of spruce
        let text = repo.git.run(&["ls-remote", "--quiet", url])?;
        let all = crate::records::parse(&text, '\t');
        let (mut found, mut doubtful) = (vec![], vec![]);
        for (name, id) in &all {
            if let Some((class, look)) = Class::of(name) {
                if look {
                    doubtful.push((found.len(), id.clone()));
                }
                found.push(Found { name: name.clone(), class, unread: false });
            }
        }
        if !doubtful.is_empty() && read(repo, url, &mut found, &doubtful).is_err() {
            doubtful.iter().for_each(|(i, _)| found[*i].unread = true);
        }
        Ok((all.is_empty(), found))
    };
    Server { url: scrub(url), state: listed().map_err(crate::journal_dest::scrub_error) }
}

/// Refs in one command.
const AT_ONCE: usize = 50;

/// The commands that delete `refs` on the server.
fn removal(to: &str, refs: &[&str]) -> Vec<String> {
    let command = |some: &[&str]| {
        let names: Vec<String> = some.iter().map(|r| quote(r)).collect();
        format!("git push {} --delete {}", quote(to), names.join(" "))
    };
    refs.chunks(AT_ONCE).map(command).collect()
}

const LIMITS: &str = "Deleting a ref does not guarantee that its data is gone: the server may keep the objects and serve \
                      them by id, and clones, forks, caches and backups made before have them. Ask the host to purge \
                      them, and revoke every credential that was published.";

/// Refs of one class that are written out for a person; `--json` has all.
const SHOWN: usize = 20;

impl Server {
    fn state(&self) -> &'static str {
        match &self.state {
            Err(_) => "unreachable",
            Ok((true, _)) => "empty",
            Ok((_, found)) if found.is_empty() => "no_publications",
            Ok(_) => "published",
        }
    }

    fn found(&self) -> &[Found] {
        self.state.as_ref().map(|(_, f)| f.as_slice()).unwrap_or_default()
    }

    fn cleanup(&self, to: &str) -> Vec<String> {
        let refs: Vec<&str> = self.found().iter().filter(|f| f.class.is_unsafe()).map(|f| f.name.as_str()).collect();
        removal(to, &refs)
    }

    fn json(&self, to: &str) -> Value {
        // unknown is not zero
        let mut counts = Value::Null;
        if self.state.is_ok() {
            let count = |c: &Class| self.found().iter().filter(|f| f.class == *c).count();
            counts = CLASSES
                .iter()
                .map(|c| (c.key().to_string(), json!(count(c))))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect();
        }
        let refs = self.found().iter().map(|f| json!({ "ref": f.name, "kind": f.class.key(), "checked": !f.unread }));
        json!({ "url": self.url, "state": self.state(), "error": self.state.as_ref().err().map(|e| e.message.trim()),
                "counts": counts, "refs": refs.collect::<Vec<_>>(), "cleanup": self.cleanup(to) })
    }

    fn lines(&self, to: &str, private: bool) -> Vec<String> {
        let mut lines = vec![match (self.state(), &self.state) {
            (_, Err(e)) => format!(
                "{}: cannot be reached, so what is published there is not known: {}",
                self.url,
                crate::util::first_line(e.message.trim())
            ),
            ("empty", _) => format!("{}: empty, nothing is published there", self.url),
            ("no_publications", _) => format!("{}: no journals or records of spruce there", self.url),
            _ => format!("{}:", self.url),
        }];
        for c in CLASSES {
            let of: Vec<&Found> = self.found().iter().filter(|f| f.class == c).collect();
            if of.is_empty() {
                continue;
            }
            let unread = of.iter().filter(|f| f.unread).count();
            let more =
                if unread > 0 { format!(" ({unread} could not be read: taken for the worse)") } else { String::new() };
            lines.push(format!("  {} {}{more}", of.len(), c.says()));
            lines.extend(of.iter().take(SHOWN).map(|f| format!("    {}", f.name)));
            if of.len() > SHOWN {
                lines.push(format!("    and {} more (--json has all)", of.len() - SHOWN));
            }
        }
        let cleanup = self.cleanup(to);
        if !cleanup.is_empty() {
            lines.push(match private {
                true => "  before this repository is made public, take away what says too much:".into(),
                false => "  others may read these. To take them away (the full ones stay in this clone):".into(),
            });
            lines.extend(cleanup.iter().take(5).map(|c| format!("    {c}")));
            if cleanup.len() > 5 {
                lines.push(format!("    and {} more commands (--json has all)", cleanup.len() - 5));
            }
        }
        lines
    }
}

/// `spruce doctor`'s part about what is published. A server that is away is told in the answer.
pub fn doctor(repo: &Repo, out: &mut Out) {
    let Value::Object(data) = &mut out.data else { return };
    if !repo.is_spruce() {
        return;
    }
    if !repo.has_remote() {
        data.insert("publications".into(), json!({ "destination": null, "servers": [], "warning": null }));
        out.human.push_str("\npublications: no remote, everything stays in this clone");
        return;
    }
    let to = repo.publishing(|| repo.destination());
    let servers: Vec<Server> = to.urls.iter().map(|u| look(repo, u)).collect();
    // (with several push URLs `git push <remote>` would ask each of them for refs only one has)
    let address = |s: &Server| if servers.len() == 1 { repo.remote.clone() } else { s.url.clone() };
    let policy = visibility::policy(repo, &to);
    let about = match (&to.repository, &to.reason) {
        (Some(r), Some(why)) => format!(" (github.com/{r}: {why})"),
        (Some(r), None) => format!(" (github.com/{r})"),
        (None, why) => format!(" ({})", why.as_deref().unwrap_or("no answer")),
    };
    let mut text = vec![format!("publications: {} is {}{about}", repo.remote, to.visibility.as_str())];
    let records = match () {
        _ if repo.local_records() => "tasks and marks: local",
        _ if to.is_private() => "tasks and marks: as they are",
        _ => "tasks and marks: anonymous copies",
    };
    let journals = match crate::journal_store::in_project(repo) {
        true => format!("journals: {} ({})", policy.push, visibility::source_text(&policy)),
        false => "journals: none go there (journal.mode)".into(),
    };
    text.push(format!("  policy: {journals}; {records}"));
    if policy.template {
        text.push(format!("  {}", visibility::template_text()));
    }
    text.extend(servers.iter().flat_map(|s| s.lines(&address(s), to.visibility == Visibility::Private)));
    let dirty = servers.iter().any(|s| s.found().iter().any(|f| f.class.is_unsafe()));
    if dirty {
        text.push(LIMITS.into());
    }
    out.human.push_str(&format!("\n{}", text.join("\n")));
    let list: Vec<Value> = servers.iter().map(|s| s.json(&address(s))).collect();
    let all = json!({ "destination": visibility::json(repo, &to), "servers": list,
                      "warning": dirty.then_some(LIMITS) });
    data.insert("publications".into(), all);
    // (said above)
    repo.take_publication_notices();
}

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

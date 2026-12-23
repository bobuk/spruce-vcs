//! What a push would send, and who would get it: `spruce push --dry-run`, `finish --dry-run`, `merge --dry-run`.
//!
//! The updates come from the code that pushes: `work::plan`, `merge::landing`, `record_sync::would_deliver`,
//! `journal_sync::would_push`. They run in a repository whose new objects are in a scratch folder ([`Repo::aside`]), so
//! nothing is left here and no ref moves. What is said of them is read from the commits that would go, never concluded
//! from the settings: a journal has prompts when one of its steps to be sent has one. A place that others can read gets
//! public copies of records and journals ([`crate::record_public`]): those are what is shown, under the names they have
//! there. For that the clone's key of these names ([`crate::anonymous`]) is made if it has none yet, the one thing a
//! preview leaves behind: with another one the names would not be those of the push.

use crate::error::Result;
use crate::git::Git;
use crate::journal::Event;
use crate::journal_dest::scrub;
use crate::journal_sync::{self, Leaving, Ns, Would};
use crate::ops::work::Planned;
use crate::pr::PrRef;
use crate::record_public::{self, Sent};
use crate::record_sync::{tracking, unit_of};
use crate::records::{BRANCHES, LOCKS, MARKS, TARGETS};
use crate::repo::{RefUpdate, Repo};
use crate::util::{one_line, short};
use crate::visibility::{self, Destination, Visibility};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Commits of one branch that are listed; `commit_count` has all.
const LISTED: usize = 200;
/// Commits and sessions written out for a person; `--json` has more.
const SHOWN: usize = 10;

/// What one operation would send.
pub struct Preview {
    to: Vec<To>,
    /// Journals that do not go, and why.
    journals_stay: Option<String>,
    /// The push would say this of the journals and go on.
    journals_error: Option<String>,
    notes: Vec<String>,
}

/// One place that gets something.
struct To {
    /// `project`, `journal` (`journal.mode = "remote"`) or `pr` (the fork a PR comes from).
    role: &'static str,
    /// The name of the git remote, when it has one.
    remote: Option<String>,
    place: Destination,
    refs: Vec<Ref>,
    journals: Option<Journals>,
    /// Bytes on this machine of what the place does not have; `None`: git could not say.
    code_bytes: Option<u64>,
    journal_bytes: Option<u64>,
    /// Kinds of which the place had nothing, as far as this clone knows.
    new_kinds: BTreeSet<&'static str>,
}

/// A branch or a record of spruce.
struct Ref {
    kind: &'static str,
    name: String,
    /// It goes as a public copy of the record that has this name here.
    copy_of: Option<String>,
    dst: String,
    from: Option<String>,
    to: Option<String>,
    /// It does not go on from what is there.
    replaces: bool,
    /// Of a branch: (id, first line), newest first, at most [`LISTED`].
    commits: Vec<(String, String)>,
    count: usize,
    /// Of a record: its files.
    files: Vec<String>,
}

struct Journals {
    ns: Ns,
    sessions: Vec<Session>,
    refused: Vec<String>,
}

struct Session {
    name: String,
    dst: String,
    from: Option<String>,
    to: String,
    has: Contents,
}

/// How many steps of a journal have what. A transcript is a whole talk: with one, all of its kinds are there.
#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Contents {
    steps: usize,
    prompts: usize,
    replies: usize,
    thinking: usize,
    commands: usize,
    output: usize,
    snapshots: usize,
    transcripts: usize,
    attachments: usize,
    other_text: usize,
}

impl Contents {
    fn add(&mut self, o: &Contents) {
        self.steps += o.steps;
        self.prompts += o.prompts;
        self.replies += o.replies;
        self.thinking += o.thinking;
        self.commands += o.commands;
        self.output += o.output;
        self.snapshots += o.snapshots;
        self.transcripts += o.transcripts;
        self.attachments += o.attachments;
        self.other_text += o.other_text;
    }

    /// One step: its event, the other files next to it, and whether its commit brings a snapshot along.
    fn step(&mut self, e: &Event, files: &[String], snapshot: bool) {
        self.steps += 1;
        self.snapshots += usize::from(snapshot);
        let transcripts = files.iter().filter(|f| f.contains("transcript")).count();
        self.transcripts += transcripts;
        self.attachments += files.len() - transcripts;
        let summary = !e.summary.trim().is_empty();
        let data = |keys: &[&str]| keys.iter().any(|k| has_text(&e.data[*k]));
        let output = data(&["output", "tool_response"]);
        self.output += usize::from(output);
        let tool = matches!(e.kind.as_str(), "tool" | "tool.call" | "run");
        let command = data(&["input", "command"]) || tool && summary;
        self.commands += usize::from(command);
        match e.kind.as_str() {
            "prompt" => self.prompts += usize::from(summary || data(&["prompt", "text"])),
            "message" | "turn" => self.replies += usize::from(summary || data(&["text"])),
            "thinking" => self.thinking += usize::from(summary || data(&["text"])),
            // (short words of spruce and of the agent's program: a reason, a model, counts)
            "session.start" | "session.end" | "stop" | "subagent.stop" | "compact" | "usage" | "call" | "model"
            | "snapshot" | "undo" => {}
            _ if output || command => {}
            _ => self.other_text += usize::from(summary || has_text(&e.data)),
        }
    }

    /// In plain words, what people ask about first: (what, is it there, in how many steps).
    fn asked(&self) -> [(&'static str, bool, usize); 4] {
        let all = self.transcripts > 0;
        [
            ("prompts", all || self.prompts > 0, self.prompts),
            ("replies", all || self.replies > 0, self.replies),
            ("output", all || self.output > 0, self.output),
            ("snapshots", self.snapshots > 0, self.snapshots),
        ]
    }

    fn json(&self) -> Value {
        let mut v = json!({ "counts": self });
        for (what, there, _) in self.asked() {
            v[what] = json!(there);
        }
        v
    }

    fn lines(&self) -> Vec<String> {
        let words = |what: &str| match what {
            "prompts" => "texts of prompts",
            "replies" => "replies of the agent",
            "output" => "output of commands",
            _ => "snapshots of files",
        };
        let said = |(what, there, n): (&str, bool, usize)| {
            let how = match (there, n) {
                (false, _) => "no".to_string(),
                (true, 0) => "YES, in the transcripts".into(),
                (true, n) => format!("YES, in {n} step(s)"),
            };
            format!("{}: {how}", words(what))
        };
        let mut lines: Vec<String> = self.asked().into_iter().map(said).collect();
        let more = [
            (self.commands, "commands and tool input"),
            (self.thinking, "thoughts of the agent"),
            (self.transcripts, "whole transcripts"),
            (self.attachments, "attached files"),
            (self.other_text, "other steps with text"),
        ];
        let more: Vec<String> = more.iter().filter(|(n, _)| *n > 0).map(|(n, w)| format!("{w}: {n}")).collect();
        if !more.is_empty() {
            lines.push(format!("also {}", more.join(", ")));
        }
        lines
    }
}

fn has_text(v: &Value) -> bool {
    match v {
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => a.iter().any(has_text),
        Value::Object(o) => o.values().any(has_text),
        _ => false,
    }
}

/// What the steps after `from` up to `to` have, read from these commits.
fn contents(repo: &Repo, from: Option<&str>, to: &str) -> Result<Contents> {
    let range = from.map_or(to.to_string(), |f| format!("{f}..{to}"));
    let steps = crate::journal::read_events_uncached(repo, &range)?;
    let mut found = Contents::default();
    let mut before = from.map(String::from);
    for some in steps.chunks(200) {
        let specs: Vec<String> = some.iter().flat_map(|(c, _)| [c.clone(), format!("{c}^{{tree}}")]).collect();
        for ((id, e), raw) in some.iter().zip(repo.git.read_many(&specs)?.chunks(2)) {
            let commit = raw[0].as_deref().map(String::from_utf8_lossy).unwrap_or_default();
            let head = commit.split("\n\n").next().unwrap_or_default();
            let mut parents = head.lines().filter_map(|l| l.strip_prefix("parent "));
            // the chain of steps has one parent; what else a commit names goes along with it
            let snapshot = parents.any(|p| Some(p) != before.as_deref());
            let tree = raw[1].as_deref().and_then(|t| crate::journal_store::parse_tree(t, id.len() / 2));
            let names = tree.into_iter().flatten().map(|f| String::from_utf8_lossy(&f.name).into_owned());
            found.step(e, &names.filter(|n| n != "event.json").collect::<Vec<_>>(), snapshot);
            before = Some(id.clone());
        }
    }
    Ok(found)
}

/// Bytes on this machine of the objects `tips` reach and `known` (options of `rev-list`) do not.
fn weigh(git: &Git, tips: &[&str], known: &[String]) -> Option<u64> {
    if tips.is_empty() {
        return Some(0);
    }
    let mut args = vec!["rev-list", "--objects", "--disk-usage", "--stdin", "--not"];
    args.extend(known.iter().map(String::as_str));
    git.run_input(&args, Some((tips.join("\n") + "\n").as_bytes())).ok()?.trim().parse().ok()
}

/// The kind of a ref, and its name without the folder.
fn kind_of(r: &str) -> (&'static str, &str) {
    let named = [(BRANCHES, "task"), (MARKS, "mark"), (TARGETS, "mark_target"), (LOCKS, "locks")];
    let named = named.iter().find_map(|(p, k)| r.strip_prefix(p).map(|n| (*k, n)));
    named.unwrap_or(("branch", r.strip_prefix("refs/heads/").unwrap_or(r)))
}

fn describe(git: &Git, u: &Sent, known: &[String]) -> Result<Ref> {
    let ((kind, name), from) = (kind_of(&u.dst), u.lease.clone());
    let replaces = matches!((&from, &u.src), (Some(f), Some(t)) if !git.is_ancestor(f, t));
    let (mut commits, mut count, mut files) = (vec![], 0, vec![]);
    match &u.src {
        Some(tip) if kind == "branch" => {
            let mut args = vec!["rev-list", "--count", tip, "--not"];
            args.extend(from.as_deref());
            args.extend(known.iter().map(String::as_str));
            count = git.run(&args)?.trim().parse().unwrap_or(0);
            let max = format!("--max-count={LISTED}");
            args.splice(0..2, ["log", "--format=%H%x1f%s", "--no-show-signature", &max]);
            let log = git.run(&args)?;
            commits = log.lines().filter_map(|l| l.split_once('\x1f')).map(|(c, s)| (c.into(), s.into())).collect();
        }
        Some(tip) if kind != "mark_target" => {
            files = git.run(&["ls-tree", "--name-only", tip])?.lines().map(String::from).collect();
        }
        _ => {}
    }
    let (name, dst, to) = (name.into(), u.dst.clone(), u.src.clone());
    Ok(Ref { kind, name, copy_of: None, dst, from, to, replaces, commits, count, files })
}

/// Git options for everything the project's remote is known to have.
fn known_of(remote: &str) -> Vec<String> {
    vec![format!("--glob=refs/remotes/{remote}/"), format!("--glob=refs/spruce/remotes/{remote}/")]
}

/// What a push of the task `p` would send.
pub(crate) fn of_task(look: &Repo, p: &Planned, force: bool) -> Result<Preview> {
    let ups = p.ups.iter().map(|u| RefUpdate { src: u.src.clone(), dst: u.dst.clone(), expect: u.expect.clone() });
    of(look, ups.collect(), p.record.pr.as_ref().map(|pr| Fork { pr, branch: &p.branch, head: &p.head, force }))
}

/// The branch of a PR on another remote, which a push of its task updates too.
pub(crate) struct Fork<'a> {
    pr: &'a PrRef,
    branch: &'a str,
    head: &'a str,
    force: bool,
}

/// What a push of `ups` would send: these, the records that wait, the journals and the branch of the PR. `look`: made by
/// [`Repo::aside`] after a fetch. An error is the one the push would give.
pub(crate) fn of(look: &Repo, mut ups: Vec<RefUpdate>, fork: Option<Fork>) -> Result<Preview> {
    // (who can read the remote is asked once, as in the push)
    let _publication = look.publication();
    if look.has_remote() && !look.local_records() {
        crate::record_sync::refuse_conflicts(look, &ups)?;
    }
    look.check_push(&ups)?;
    ups.extend(crate::record_sync::would_deliver(look, &ups)?);
    ups.retain(|u| look.goes_to_remote(u));
    let known = known_of(&look.remote);
    let mut refs = vec![];
    for w in record_public::outgoing(look, &ups.iter().collect::<Vec<_>>())?.iter().filter(|w| w.lease != w.src) {
        let mut r = describe(&look.git, w, &known)?;
        if record_public::is_protected(&w.dst) && !record_public::is_own(&unit_of(&w.dst).0) {
            r.copy_of = Some(kind_of(&ups[w.of].dst).1.to_string());
        }
        refs.push(r);
    }
    let mut p = Preview { to: vec![], journals_stay: None, journals_error: None, notes: vec![] };
    let mut own: Option<Leaving> = None;
    let mut elsewhere: Option<Leaving> = None;
    match journal_sync::would_push(look)? {
        Would::Nothing(why) => p.journals_stay = Some(why),
        Would::Fail(why) => p.journals_error = Some(why),
        Would::Send(l) if l.store.is_some() => elsewhere = Some(*l),
        Would::Send(l) => own = Some(*l),
    }
    if !look.has_remote() {
        p.notes.push("there is no remote: branches and records stay in this clone".into());
    } else if look.local_records() {
        p.notes.push("records are local: tasks, reviews, marks and locks stay in this clone".into());
    }
    if own.is_some() || !refs.is_empty() {
        let mut to = To::new("project", Some(look.remote.clone()), look.destination());
        to.code_bytes = weigh(&look.git, &tips(&refs), &known);
        to.new_kinds = new_kinds(look, &refs);
        to.refs = refs;
        if let Some(l) = own {
            to.add_journals(look, &l, &known)?;
        }
        p.to.push(to);
    }
    if let Some(l) = elsewhere
        && let Some((repo, _, address)) = &l.store
    {
        let mut to = To::new("journal", None, visibility::ask(look, vec![address.clone()], None));
        to.add_journals(repo, &l, &known_of(&repo.remote))?;
        p.to.push(to);
    }
    if let Some(f) = fork {
        p.to.extend(to_fork(look, &f)?);
    }
    p.to.retain(|t| !t.is_empty());
    Ok(p)
}

/// As `pr::push_to_pr_remote` does.
fn to_fork(look: &Repo, f: &Fork) -> Result<Option<To>> {
    let Some(remote) = f.pr.remote.as_deref().filter(|r| *r != look.remote) else { return Ok(None) };
    crate::safe::only_refusal(crate::pr::check_pr_push(look, f.pr, f.branch, f.head))?;
    let dst = format!("refs/heads/{}", f.pr.head_branch.as_deref().unwrap_or(f.branch));
    // (nothing is fetched from there: what it has is asked)
    let said = look.git.run(&["ls-remote", "--quiet", remote, &dst]);
    let there =
        |s: &String| s.lines().find_map(|l| l.split_once('\t').filter(|(_, r)| *r == dst)).map(|(c, _)| c.into());
    let from: Option<String> = said.as_ref().ok().and_then(there);
    if from.as_deref() == Some(f.head) || from.as_ref().is_some_and(|c| !f.force && !look.git.is_ancestor(c, f.head)) {
        return Ok(None);
    }
    let has = |c: &String| look.git.ok(&["cat-file", "-e", &format!("{c}^{{commit}}")]);
    let mut known = known_of(remote);
    known.extend(look.main_head());
    known.extend(from.clone().filter(has));
    let mut found = describe(&look.git, &Sent { src: Some(f.head.into()), dst, lease: None, of: 0 }, &known)?;
    found.replaces = from.as_ref().is_some_and(|c| !look.git.is_ancestor(c, f.head));
    found.from = from;
    let named = look.git.ok(&["config", "--get", &format!("remote.{remote}.url")]);
    let urls = if named { visibility::urls(look, remote) } else { vec![remote.to_string()] };
    let mut to = To::new("pr", named.then(|| remote.to_string()), visibility::ask(look, urls, None));
    to.code_bytes = weigh(&look.git, &[f.head], &known);
    to.refs = vec![found];
    Ok(Some(to))
}

fn tips(refs: &[Ref]) -> Vec<&str> {
    refs.iter().filter_map(|r| r.to.as_deref()).collect()
}

/// Kinds among `refs` of which the project's remote has nothing yet.
fn new_kinds(look: &Repo, refs: &[Ref]) -> BTreeSet<&'static str> {
    let nothing = |r: &&Ref| {
        let place = match r.kind {
            "branch" => format!("refs/remotes/{}/", look.remote),
            "task" => tracking(look, BRANCHES),
            "locks" => tracking(look, LOCKS),
            _ => tracking(look, MARKS),
        };
        r.to.is_some() && look.git.run(&["for-each-ref", "--count=1", &place]).is_ok_and(|s| s.is_empty())
    };
    refs.iter().filter(nothing).map(|r| r.group()).collect()
}

impl Ref {
    fn change(&self) -> &'static str {
        match (&self.from, &self.to) {
            (_, None) => "delete",
            (None, _) => "create",
            _ if self.replaces => "replace",
            _ => "update",
        }
    }

    /// What of the project it belongs to.
    fn group(&self) -> &'static str {
        match self.kind {
            "branch" => "branches",
            "task" => "tasks",
            "locks" => "locks",
            _ => "marks",
        }
    }

    fn json(&self) -> Value {
        let mut v = json!({ "ref": self.dst, "name": self.name, "change": self.change(), "from": self.from,
                            "to": self.to, "first": self.change() == "create" });
        if self.kind == "branch" {
            let commit = |(id, s): &(String, String)| json!({ "id": id, "summary": s });
            v["commits"] = self.commits.iter().map(commit).collect();
            v["commit_count"] = json!(self.count);
        } else {
            (v["kind"], v["files"]) = (json!(self.kind), json!(self.files));
            v["copy_of"] = json!(self.copy_of);
        }
        v
    }

    fn lines(&self) -> Vec<String> {
        let what = match self.kind {
            "mark_target" => "commit of mark",
            "locks" => "lock table",
            k => k,
        };
        let how = match self.change() {
            "create" => "new there",
            "delete" => "deleted there",
            "replace" => "REPLACES what is there",
            _ => "goes on from what is there",
        };
        let mut line = match &self.copy_of {
            Some(own) if *own != self.name => format!("{what} {own}, as the anonymous copy {}: {how}", self.name),
            _ => format!("{what} {}: {how}", self.name),
        };
        if self.kind == "branch" && self.to.is_some() {
            line.push_str(&format!(", {} commit(s)", self.count));
        }
        if !self.files.is_empty() {
            line.push_str(&format!(" ({})", self.files.join(", ")));
        }
        let mut lines = vec![line];
        for (id, s) in self.commits.iter().take(SHOWN) {
            let s = if s.trim().is_empty() { "(checkpoint)".into() } else { one_line(s, 80) };
            lines.push(format!("  {} {s}", short(id)));
        }
        if self.count > SHOWN {
            lines.push(format!("  and {} more", self.count - SHOWN));
        }
        lines
    }
}

impl Journals {
    fn all(&self) -> Contents {
        let mut all = Contents::default();
        self.sessions.iter().for_each(|s| all.add(&s.has));
        all
    }

    fn kind(&self) -> &'static str {
        if self.ns == Ns::Full { "full" } else { "metadata" }
    }

    fn group(&self) -> &'static str {
        if self.ns == Ns::Full { "journals_full" } else { "journals_metadata" }
    }

    fn json(&self) -> Value {
        let one = |s: &Session| {
            json!({ "session": s.name, "ref": s.dst, "from": s.from, "to": s.to, "first": s.from.is_none(),
                    "contains": s.has.json() })
        };
        json!({ "kind": self.kind(), "sessions": self.sessions.iter().map(one).collect::<Vec<_>>(),
                "contains": self.all().json(), "refused": self.refused })
    }
}

impl To {
    fn new(role: &'static str, remote: Option<String>, place: Destination) -> To {
        let (refs, journals, new_kinds) = (vec![], None, BTreeSet::new());
        To { role, remote, place, refs, journals, code_bytes: Some(0), journal_bytes: Some(0), new_kinds }
    }

    fn is_empty(&self) -> bool {
        self.refs.is_empty() && self.journals.as_ref().is_none_or(|j| j.sessions.is_empty() && j.refused.is_empty())
    }

    fn add_journals(&mut self, repo: &Repo, l: &Leaving, known: &[String]) -> Result<()> {
        let mut found = Journals { ns: l.ns, sessions: vec![], refused: l.refused.clone() };
        for r in &l.refs {
            let has = contents(repo, r.from.as_deref(), &r.to)?;
            let (name, dst) = (r.session.clone(), r.dst.clone());
            found.sessions.push(Session { name, dst, from: r.from.clone(), to: r.to.clone(), has });
        }
        if !l.known && !found.sessions.is_empty() {
            self.new_kinds.insert(found.group());
        }
        // (what the code and the records bring is counted there)
        let mut known = known.to_vec();
        known.extend(self.refs.iter().filter_map(|r| r.to.clone()));
        let tips: Vec<&str> = l.refs.iter().map(|r| r.to.as_str()).collect();
        self.journal_bytes = weigh(&repo.git, &tips, &known);
        self.journals = Some(found);
        Ok(())
    }

    /// What people who can read the place could not read there before. Nothing to tell of a private one.
    fn first(&self) -> Option<(Vec<&str>, Vec<&'static str>)> {
        if self.place.is_private() {
            return None;
        }
        let refs = self.refs.iter().filter(|r| r.change() == "create").map(|r| r.dst.as_str());
        let sessions = self.journals.iter().flat_map(|j| &j.sessions).filter(|s| s.from.is_none());
        Some((refs.chain(sessions.map(|s| s.dst.as_str())).collect(), self.new_kinds.iter().copied().collect()))
    }

    fn bytes(&self) -> Option<u64> {
        Some(self.code_bytes? + self.journal_bytes?)
    }

    fn json(&self) -> Value {
        let mut v = self.place.json();
        let of = |branch: bool| -> Vec<Value> {
            self.refs.iter().filter(|r| (r.kind == "branch") == branch).map(Ref::json).collect()
        };
        (v["role"], v["remote"]) = (json!(self.role), json!(self.remote));
        (v["branches"], v["records"]) = (json!(of(true)), json!(of(false)));
        v["journals"] = self.journals.as_ref().map(Journals::json).unwrap_or_default();
        v["bytes"] = json!({ "code_and_records": self.code_bytes, "journals": self.journal_bytes,
                             "total": self.bytes() });
        v["first_public"] = json!(self.first().map(|(refs, kinds)| json!({ "refs": refs, "new_kinds": kinds })));
        v
    }

    fn lines(&self) -> Vec<String> {
        let who = match self.role {
            "journal" => "the journal repository".to_string(),
            "pr" => format!("the PR's repository{}", self.remote.iter().map(|r| format!(" {r}")).collect::<String>()),
            _ => self.remote.clone().unwrap_or_default(),
        };
        let urls: Vec<String> = self.place.urls.iter().map(|u| scrub(u)).collect();
        let seen = match self.place.visibility {
            Visibility::Private => "private".to_string(),
            Visibility::Public => "PUBLIC: everybody can read it".into(),
            Visibility::Unknown => {
                let why = self.place.reason.as_deref().unwrap_or("no answer");
                format!("who can read it is not known, take it for public: {why}")
            }
        };
        let mut lines = vec![format!("to {who} {} ({seen})", urls.join(", "))];
        let mut part = |title: String, inner: Vec<String>| {
            if !inner.is_empty() {
                lines.push(format!("  {title}"));
                lines.extend(inner.into_iter().map(|l| format!("    {l}")));
            }
        };
        let of = |branch: bool| -> Vec<String> {
            self.refs.iter().filter(|r| (r.kind == "branch") == branch).flat_map(Ref::lines).collect()
        };
        part("branches:".into(), of(true));
        part("records of spruce:".into(), of(false));
        if let Some(j) = &self.journals {
            let all = j.all();
            if !j.sessions.is_empty() {
                let mut inner = all.lines();
                let session = |s: &Session| format!("{} ({} step(s))", s.name, s.has.steps);
                let mut names: Vec<String> = j.sessions.iter().take(SHOWN).map(session).collect();
                if j.sessions.len() > SHOWN {
                    names.push(format!("and {} more", j.sessions.len() - SHOWN));
                }
                let named = if j.ns == Ns::Meta { "sessions (sent without their names)" } else { "sessions" };
                inner.push(format!("{named}: {}", names.join(", ")));
                let title = format!("journals ({}), {} session(s), {} step(s):", j.kind(), j.sessions.len(), all.steps);
                part(title, inner);
            }
            if !j.refused.is_empty() {
                part("journals it would not take (it has steps of them that are not here):".into(), j.refused.clone());
            }
        }
        if let Some((refs, kinds)) = self.first().filter(|(r, k)| !r.is_empty() || !k.is_empty()) {
            let mut inner = vec![];
            if !kinds.is_empty() {
                let words: Vec<&str> = kinds.iter().map(|k| kind_text(k)).collect();
                inner.push(format!("nothing of this kind was there before: {}", words.join(", ")));
            }
            inner.extend(refs.iter().take(SHOWN).map(|r| r.to_string()));
            if refs.len() > SHOWN {
                inner.push(format!("and {} more", refs.len() - SHOWN));
            }
            part("PUBLISHED FOR THE FIRST TIME:".into(), inner);
        }
        lines.push(match (self.bytes(), self.code_bytes, self.journal_bytes) {
            (Some(all), Some(c), Some(j)) => {
                format!("  size: about {} (code and records {}, journals {})", size(all), size(c), size(j))
            }
            _ => "  size: not known".into(),
        });
        lines
    }
}

fn kind_text(k: &str) -> &str {
    match k {
        "tasks" => "task records",
        "locks" => "the lock table",
        "journals_full" => "full journals",
        "journals_metadata" => "metadata journals",
        k => k,
    }
}

fn size(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KiB", n as f64 / 1024.0),
        _ => format!("{:.1} MiB", n as f64 / 1_048_576.0),
    }
}

impl Preview {
    pub(crate) fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    pub fn json(&self) -> Value {
        json!({ "destinations": self.to.iter().map(To::json).collect::<Vec<_>>(), "journals_stay": self.journals_stay,
                "journals_error": self.journals_error, "notes": self.notes })
    }

    pub fn human(&self) -> String {
        let mut lines: Vec<String> = self.to.iter().flat_map(To::lines).collect();
        if lines.is_empty() {
            lines.push("nothing would be sent".into());
        }
        lines.extend(self.journals_stay.iter().map(|w| format!("no journals are sent: {w}")));
        lines.extend(self.journals_error.iter().map(|w| format!("journals would not be sent: {w}")));
        lines.extend(self.notes.iter().map(|n| format!("note: {n}")));
        lines.join("\n")
    }
}

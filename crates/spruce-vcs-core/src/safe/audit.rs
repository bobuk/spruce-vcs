//! `spruce safe check`: what a commit and a journal snapshot would take now, or everything the refs here reach, looked
//! at with the policy of the repository whether safe mode is on or not. It only reads: no object, ref, index, file or
//! cache entry changes (the cache of earlier checks is used, not added to).

use super::history::{self, Placed};
use super::quarantine::Quarantine;
use super::stage::Private;
use super::{BLOCKED, Batch, Guard, NOT_INSPECTED, Policy, Report, SourceExemption, Stats, Status};
use crate::error::{Error, GENERAL, INTEGRITY, Result};
use crate::git::Git;
use crate::journal::{self, Event};
use crate::journal_spool;
use crate::journal_store::{self, GITLINK, LocalStore};
use crate::repo::Repo;
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What [`Repo::safe_check`] found.
#[derive(Clone, Debug)]
pub struct Audit {
    pub report: Report,
    /// The files whose names only a `source /<path>` rule of the project lets through, each once; they are no
    /// findings.
    pub source_exemptions: Vec<SourceExemption>,
    /// The history was walked, not the worktree.
    pub history: bool,
    /// Refs walked (`HEAD` with them, and every session of a journal kept in ordinary files); 0 for the worktree.
    pub refs: usize,
    pub stats: Stats,
}

impl Audit {
    /// `{safe: {status, findings, failures, source_exemptions, history, refs, bytes_inspected, contents_inspected,
    /// checks_reused}}`
    pub fn json(&self) -> serde_json::Value {
        let mut v = self.report.json();
        if let (Some(o), Ok(serde_json::Value::Object(stats))) = (v.as_object_mut(), serde_json::to_value(self.stats)) {
            o.insert("source_exemptions".into(), json!(self.source_exemptions));
            o.insert("history".into(), json!(self.history));
            o.insert("refs".into(), json!(self.refs));
            o.extend(stats);
        }
        json!({ "safe": v })
    }

    /// As the CLI reports it: an output when clean, else an error with everything found.
    pub fn out(&self) -> Result<crate::Out> {
        let what = if self.history { format!("the history of {} refs", self.refs) } else { "the worktree".into() };
        let (found, failed) = (self.report.findings.len(), self.report.failures.len());
        let exempt = self.source_exemptions.iter();
        let exempt: Vec<String> =
            exempt.map(|e| format!("  {}: name allowed by \"{}\" in {}", e.path, e.rule, e.config)).collect();
        let (slug, code, head) = match self.report.status() {
            Status::Clean => {
                let lines = [vec![format!("clean: {what}")], exempt].concat();
                return Ok(crate::Out::new(lines.join("\n"), self.json()));
            }
            Status::Findings => (BLOCKED, GENERAL, format!("{found} finding(s) in {what}")),
            Status::InspectionFailed => {
                (NOT_INSPECTED, INTEGRITY, format!("{failed} thing(s) in {what} not inspected, {found} finding(s)"))
            }
        };
        let lines: Vec<String> = self.report.lines().into_iter().map(|l| format!("  {l}")).chain(exempt).collect();
        Err(Error::new(code, slug, format!("{head}\n{}", lines.join("\n"))).data(self.json()))
    }
}

impl Repo {
    /// Look for what safe mode forbids: in what a commit or a snapshot would take now, or (`history`) in everything
    /// `HEAD`, the branches, the tags, the remote-tracking refs and spruce's own refs here reach, and in the journals
    /// kept beside them (`journal.mode`). Works with safe mode off, and changes nothing.
    pub fn safe_check(&self, history: bool) -> Result<Audit> {
        let guard = Guard::new(Policy::from_config(&self.config)?, &self.common_dir, false);
        let git = history::plain(&self.git.vetted());
        let mut batch = guard.batch();
        let refs = if history {
            let refs = all_history(&git, &mut batch)?;
            cached_journals(&self.common_dir, &git, &mut batch);
            refs + other_journals(self, &git, &mut batch)?
        } else {
            candidates(self, &git, &mut batch)?;
            0
        };
        let source_exemptions = batch.source_exemptions();
        let report = batch.report();
        Ok(Audit { report, source_exemptions, history, refs, stats: guard.stats() })
    }
}

/// The files of the index and of the worktree.
fn candidates(repo: &Repo, git: &Git, batch: &mut Batch<'_>) -> Result<()> {
    // staged now, whatever the file says since: a commit of other paths takes it
    super::stage::check_index(git, batch)?;
    // git add passes over entries marked assume-unchanged or skip-worktree, a snapshot does not: looked at through
    // a copy of the index without the marks
    let q = Quarantine::to_look(git)?;
    let index = Private::new(&q, false)?;
    let flagged = flagged(repo, git)?;
    if !flagged.is_empty() {
        let list = flagged.join(&0);
        // (git compares files as new as the index when it writes it: with no program of a filter)
        let off = super::stage::no_filters(git)?;
        for mark in ["--no-assume-unchanged", "--no-skip-worktree"] {
            let args = off.iter().map(String::as_str).chain(["update-index", mark, "-z", "--stdin"]);
            index.git.run_bytes(&args.collect::<Vec<_>>(), Some(&list))?;
        }
    }
    index.collect(&repo.root, &[], false, batch).map(|_| ())
}

/// Entries with a mark that makes git pass over them, whose files are there.
fn flagged(repo: &Repo, git: &Git) -> Result<Vec<Vec<u8>>> {
    let out = git.run_bytes(&["ls-files", "-v", "-z"], None)?;
    let marked = out.split(|&b| b == 0).filter_map(|l| match l {
        [tag, b' ', path @ ..] if tag.is_ascii_lowercase() || *tag == b'S' => Some(path.to_vec()),
        _ => None,
    });
    Ok(marked.filter(|p| std::fs::symlink_metadata(repo.root.join(super::stage::os(p))).is_ok()).collect())
}

/// The refs under `parts` (none: every one) as (name, object id), their names checked.
fn refs(git: &Git, parts: &[&str], batch: &mut Batch<'_>) -> Result<Vec<(String, String)>> {
    let out = git.output(&[&["for-each-ref", "--format=%(objectname) %(refname)"], parts].concat(), None)?;
    if !out.status.success() || !out.stderr.is_empty() {
        // a broken ref is named on stderr and left out of the list
        batch.failed(b"refs", "git could not read every ref");
    }
    let found: Vec<(String, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(id, name)| (name.to_string(), id.to_string()))
        .collect();
    for (name, _) in &found {
        batch.text("ref-name", name);
    }
    Ok(found)
}

fn all_history(git: &Git, batch: &mut Batch<'_>) -> Result<usize> {
    let parts = ["refs/heads", "refs/tags", "refs/remotes", "refs/spruce", "refs/marks"];
    let mut sources = refs(git, &parts, batch)?;
    match git.run(&["rev-parse", "--verify", "-q", "HEAD"]) {
        Ok(id) => sources.push(("HEAD".into(), id)),
        // a branch with no commit yet has no history; anything else is a HEAD that cannot be followed
        Err(_) => {
            let branch = git.run(&["symbolic-ref", "-q", "HEAD"]).ok();
            if branch.is_none_or(|b| {
                git.run(&["rev-parse", "--path-format=absolute", "--git-path", &b])
                    .is_ok_and(|f| PathBuf::from(f).exists())
            }) {
                batch.failed(b"HEAD", "it names nothing that is here");
            }
        }
    }
    history::walk(git, &sources, &[], batch)?;
    Ok(sources.len())
}

/// What `journal_cache` keeps of journals beyond what the refs reach (their history was rewritten or deleted).
fn cached_journals(common_dir: &Path, git: &Git, batch: &mut Batch<'_>) {
    for (file, events) in crate::journal_cache::leftovers(common_dir, git) {
        let at = format!("journal-cache/{}", batch.guard().label(file.as_bytes()));
        batch.at(Some(&at));
        match events {
            Ok(all) => all.iter().for_each(|b| batch.record("event.json", b)),
            Err(_) => batch.failed(file.as_bytes(), "the file cannot be read"),
        }
    }
    batch.at(None);
}

/// The journals that are not in the project's git database (`journal.mode`), whichever source is the active one: what
/// every ref of the other databases reaches, and the sessions kept in ordinary files.
fn other_journals(repo: &Repo, git: &Git, batch: &mut Batch<'_>) -> Result<usize> {
    let mut count = 0;
    let base = repo.common_dir.join("spruce");
    let databases = journal_store::remote_dirs(&repo.common_dir);
    let queued = journal_store::queued_dirs(&repo.common_dir);
    for dir in folders(&base.join("journal-remotes"), batch) {
        if !databases.iter().chain(&queued).any(|(d, _, _)| *d == dir) {
            batch.failed(name(&dir).as_bytes(), "a journal database that spruce does not know as one");
        }
    }
    // steps that wait to be published: the snapshots of those in a git database are looked at below, or are the
    // project's, where they are in no history yet
    batch.within(Some("normal"));
    let mut own: Vec<(String, String)> = vec![];
    for shot in journal_spool::audit(&base.join(journal_spool::PROJECT_SPOOL), batch) {
        own.push(("pending".to_string(), shot.commit.unwrap_or(shot.tree)));
    }
    history::walk(git, &own, &[], batch)?;
    for (dir, id, _) in &queued {
        batch.within(Some(id));
        journal_spool::audit(&dir.join(journal_spool::SPOOL), batch);
    }
    for (dir, id, _) in databases {
        batch.within(Some(&id));
        let waiting = journal_spool::audit(&dir.join(journal_spool::SPOOL), batch);
        let waiting: Vec<(String, String)> =
            waiting.into_iter().map(|s| ("pending".to_string(), s.commit.unwrap_or(s.tree))).collect();
        let own = Git::with_envs(&dir, repo.git.envs().to_vec()).only_in(&dir);
        let own = history::plain(&own.vetted());
        let sources = refs(&own, &[], batch)?;
        history::walk(&own, &[sources.clone(), waiting].concat(), &[], batch)?;
        cached_journals(&dir, &own, batch);
        count += sources.len();
    }
    batch.within(Some("local"));
    match LocalStore::of_common(&repo.common_dir) {
        Some(store) => count += ordinary_files(&store, git, batch)?,
        // a step without a snapshot waits, or is noted as lost, before there is a journal
        None => {
            let dir = base.join("journal-local");
            let shots = journal_spool::audit(&dir.join(journal_spool::SPOOL), batch);
            if !shots.is_empty() || !matches!(dir.join("sessions").try_exists(), Ok(false)) {
                batch.failed(b"journal-local", "a journal folder that spruce does not know as one");
            }
        }
    }
    batch.within(None);
    Ok(count)
}

/// What a folder has, in order. One that is not there has nothing; one that cannot be read is a failure.
fn folder(dir: &Path, batch: &mut Batch<'_>) -> Vec<PathBuf> {
    let list = std::fs::read_dir(dir).and_then(|d| d.map(|e| e.map(|e| e.path())).collect::<std::io::Result<Vec<_>>>());
    match list {
        Ok(mut v) => {
            v.sort();
            v
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(_) => {
            batch.failed(name(dir).as_bytes(), "the folder cannot be read");
            vec![]
        }
    }
}

/// The folders in a folder. (A file beside them is not spruce's.)
fn folders(dir: &Path, batch: &mut Batch<'_>) -> Vec<PathBuf> {
    let mut found = folder(dir, batch);
    found.retain(|p| match std::fs::metadata(p) {
        Ok(m) => m.is_dir(),
        Err(_) => {
            batch.failed(name(p).as_bytes(), "the folder cannot be read");
            false
        }
    });
    found
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The sessions of a journal in ordinary files: the files of a step are records, as in git, and what the snapshots hold
/// are files. Contents a partial clone left out are asked for as for the project's own.
fn ordinary_files(store: &LocalStore, git: &Git, batch: &mut Batch<'_>) -> Result<usize> {
    batch.also_in(&store.odb);
    let mut snapshots = Snapshots { store, seen: HashSet::new(), files: vec![] };
    for shot in journal_spool::audit(&store.dir.join(journal_spool::SPOOL), batch) {
        snapshots.look(shot.commit, "pending", batch);
        // (without a commit of its own, a step has only the tree)
        snapshots.tree(shot.tree, Some("pending"), batch);
    }
    let sessions = folders(&store.dir.join("sessions"), batch);
    for dir in &sessions {
        let session = name(dir);
        batch.at(None);
        batch.text("ref-name", &journal::jref(&session));
        for step in folders(dir, batch) {
            let label = batch.guard().label(session.as_bytes());
            let at = format!("{label}:{}", name(&step).trim_start_matches('0'));
            batch.at(Some(&at));
            let mut event = None;
            for file in folder(&step, batch) {
                let file_name = name(&file);
                let Ok(bytes) = std::fs::read(&file) else {
                    batch.failed(file_name.as_bytes(), "the file cannot be read");
                    continue;
                };
                batch.record(&file_name, &bytes);
                if file_name == "event.json" {
                    event = serde_json::from_slice::<Event>(&bytes).ok();
                }
            }
            match event {
                Some(e) => snapshots.look(e.snapshot, &at, batch),
                None => batch.failed(b"event.json", "the step has no event that spruce can read"),
            }
        }
    }
    history::files(git, snapshots.files, batch)?;
    Ok(sessions.len())
}

/// Every file of the snapshot tree `tree` of a journal in ordinary files, and the names of its folders with them, as
/// [`history::tree`] looks at one that git has.
pub(crate) fn local_tree(store: &LocalStore, git: &Git, tree: &str, batch: &mut Batch<'_>) -> Result<()> {
    batch.also_in(&store.odb);
    let mut snapshots = Snapshots { store, seen: HashSet::new(), files: vec![] };
    snapshots.tree(tree.to_string(), None, batch);
    history::files(&history::plain(git), snapshots.files, batch)
}

/// The snapshots of a journal in ordinary files, each folder and file once.
struct Snapshots<'a> {
    store: &'a LocalStore,
    /// (path, id) of what was looked at; a snapshot has no path.
    seen: HashSet<(Vec<u8>, String)>,
    files: Vec<Placed>,
}

impl Snapshots<'_> {
    fn look(&mut self, snapshot: Option<String>, at: &str, batch: &mut Batch<'_>) {
        let mut todo: Vec<String> = snapshot.into_iter().collect();
        while let Some(id) = todo.pop() {
            if !self.seen.insert((vec![], id.clone())) {
                continue;
            }
            let data = self.store.odb.read_checked("commit", &id);
            let (Some(data), Some((tree, parents))) = (data, self.store.snapshot(&id)) else {
                batch.failed(id.as_bytes(), "the snapshot is missing or damaged");
                continue;
            };
            batch.commit(&data);
            todo.extend(parents);
            self.tree(tree, Some(at), batch);
        }
    }

    fn tree(&mut self, tree: String, at: Option<&str>, batch: &mut Batch<'_>) {
        let mut todo = vec![(vec![], tree)];
        while let Some((dir, id)) = todo.pop() {
            if !self.seen.insert((dir.clone(), id.clone())) {
                continue;
            }
            let data = self.store.odb.read_checked("tree", &id);
            let Some(entries) = data.and_then(|d| journal_store::parse_tree(&d, id.len() / 2)) else {
                batch.failed(if dir.is_empty() { id.as_bytes() } else { &dir }, "the folder is missing or damaged");
                continue;
            };
            for e in entries {
                let path = if dir.is_empty() { e.name } else { [&dir[..], &e.name].join(&b'/') };
                match e.mode.as_str() {
                    "40000" => todo.push((path, e.id)),
                    GITLINK => batch.file_name(&path, None),
                    _ if self.seen.insert((path.clone(), e.id.clone())) => {
                        self.files.push(Placed { path, id: e.id, rev: at.map(String::from) });
                    }
                    _ => {}
                }
            }
        }
    }
}

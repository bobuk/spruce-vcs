//! The typed library API: what a program embedding spruce calls. The `ops` modules are the CLI's commands on
//! top of the same functions.

use crate::error::{Error, Result, USAGE};
use crate::journal::{self, Event, Restored, StepDiff};
use crate::journal_spool::{StepId, StepOutcome};
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::repo::{RefUpdate, Repo};
use crate::util::now;
use crate::why::{self, LineOrigin};

/// A branch another program made (with its worktree), handed to spruce to track.
#[derive(Clone, Debug, Default)]
pub struct Adopt {
    pub name: String,
    /// Where the branch started; default: its merge base with main.
    pub base: Option<String>,
    /// The future commit message on main.
    pub description: String,
    /// The task's id in the program that made the branch.
    pub external_id: Option<String>,
    /// Publish the branch and its metadata to the remote. Without it the metadata stays in this clone: fetches keep it,
    /// and no push of anything else takes it along ([`Repo::records_left`] lists it as `held`). It is published by what
    /// pushes this very record: `spruce push` or `finish` on the branch, `branch_ready`, a landing, or
    /// `spruce records publish`.
    pub push: bool,
    /// Stacked on this open branch (as `spruce start --on`): it lands after the parent, with its own changes only.
    /// The default base is then the merge base with the parent's head, not with main.
    pub parent: Option<String>,
}

/// Why [`Repo::branch_merge`] did not land a branch.
#[derive(Debug)]
#[non_exhaustive]
pub enum MergeError {
    /// The branch conflicts with `main` (the main it was merged with) in these files.
    Conflict {
        paths: Vec<String>,
        main: String,
    },
    /// Main is not what `expect_main` / `expect_tree` said (or kept moving): the main now and, when the merge on
    /// it was made, its tree.
    MainMoved {
        main: Option<String>,
        tree: Option<String>,
    },
    /// Stacked on an open branch: land that one first.
    ParentOpen {
        parent: String,
    },
    /// The branch changes nothing relative to main.
    Empty,
    /// No head to land: the branch is not published and no head was given.
    Unpublished,
    AlreadyMerged,
    Closed,
    NoDescription,
    /// The branch has files left conflicted by a pull.
    UnresolvedConflicts {
        paths: Vec<String>,
    },
    /// The merge policy does not allow it: every condition that is not met (see [`crate::policy`]).
    Policy {
        blockers: Vec<crate::policy::Blocker>,
    },
    /// Anything else (bad options, locks, git, network…).
    Other(Error),
}

/// What [`Repo::branch_merge_as_agent`] did.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MergedByAgent {
    pub merged: crate::ops::merge::Merged,
    /// Who landed it (in a dry run: would), and for whom.
    pub agent_landing: crate::AgentLanding,
}

impl MergeError {
    /// The error's slug, as the CLI's JSON `kind` says it.
    pub fn slug(&self) -> &str {
        match self {
            MergeError::Conflict { .. } => "conflict",
            MergeError::MainMoved { .. } => "main_moved",
            MergeError::ParentOpen { .. } => "parent_open",
            MergeError::Empty => "empty",
            MergeError::Unpublished => "unpublished",
            MergeError::AlreadyMerged => "already_merged",
            MergeError::Closed => "closed",
            MergeError::NoDescription => "no_description",
            MergeError::UnresolvedConflicts { .. } => "unresolved_conflicts",
            MergeError::Policy { .. } => crate::policy::SLUG,
            MergeError::Other(e) => &e.slug,
        }
    }
}

impl From<Error> for MergeError {
    fn from(mut e: Error) -> Self {
        if let crate::error::ErrorKind::MergePolicy { blockers } = &mut e.kind {
            return MergeError::Policy { blockers: std::mem::take(blockers) };
        }
        let s = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(String::from);
        let paths = || -> Vec<String> {
            match &e.kind {
                crate::error::ErrorKind::Conflict { paths } if !paths.is_empty() => paths.clone(),
                _ => e.data["conflict_paths"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect())
                    .unwrap_or_default(),
            }
        };
        match e.slug.as_str() {
            "conflict" => MergeError::Conflict { paths: paths(), main: s("main").unwrap_or_default() },
            "main_moved" => MergeError::MainMoved { main: s("main"), tree: s("tree") },
            "parent_open" => MergeError::ParentOpen { parent: s("parent").unwrap_or_default() },
            "empty" => MergeError::Empty,
            "unpublished" => MergeError::Unpublished,
            "already_merged" => MergeError::AlreadyMerged,
            "closed" => MergeError::Closed,
            "no_description" => MergeError::NoDescription,
            "unresolved_conflicts" => MergeError::UnresolvedConflicts { paths: paths() },
            _ => MergeError::Other(e),
        }
    }
}

impl std::fmt::Display for MergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MergeError::Conflict { paths, .. } => write!(f, "conflicts with main in {}", paths.join(", ")),
            MergeError::MainMoved { .. } => write!(f, "main moved"),
            MergeError::ParentOpen { parent } => write!(f, "stacked on {parent}, which is not merged yet"),
            MergeError::Empty => write!(f, "changes nothing relative to main"),
            MergeError::Unpublished => write!(f, "has no pushed commits"),
            MergeError::AlreadyMerged => write!(f, "already merged"),
            MergeError::Closed => write!(f, "closed"),
            MergeError::NoDescription => write!(f, "has no description"),
            MergeError::UnresolvedConflicts { paths } => write!(f, "has conflicted files: {}", paths.join(", ")),
            MergeError::Policy { blockers } => {
                write!(f, "{}", blockers.iter().map(|b| b.message.as_str()).collect::<Vec<_>>().join("; "))
            }
            MergeError::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MergeError {}

/// One step of work recorded by a program without agent hooks (`Repo::journal_record`).
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Step {
    /// The program's own session id (sanitized into a ref name). With `<source>:` in front, the step is refused
    /// unless that is the active journal source.
    pub session: String,
    /// Event kind, e.g. `tool`, `prompt`, `message`, `test`.
    #[serde(alias = "type")]
    pub kind: String,
    pub summary: String,
    /// Who did it; default `external`.
    pub agent: Option<String>,
    /// Free metadata: a JSON object (run id, task id, role, turn, tool call number, …).
    pub data: serde_json::Value,
    /// Snapshot this worktree with the step (the repository root or another worktree of it); `None`: no snapshot.
    pub worktree: Option<std::path::PathBuf>,
    /// Paths (relative to the worktree) left out of the snapshot.
    pub exclude: Vec<String>,
    /// Snapshot this ready tree with the step instead of a worktree: any git name that resolves with
    /// `<name>^{tree}` (a tree id, a commit id, a ref). A commit's snapshot has the commit's first parent as its
    /// parent; a bare tree's has none. Not with `worktree` or `exclude`.
    pub tree: Option<String>,
    /// Branch to attribute the step to; default: the branch checked out in the worktree (with `tree`: none).
    pub branch: Option<String>,
    /// RFC 3339 time; default: now.
    pub time: Option<String>,
    /// Keep the session from `journal prune` (sticky: later steps carry it too).
    pub keep: bool,
}

impl Repo {
    /// Append a step to the session's journal. Safe with several writers on one session (compare-and-swap on the
    /// journal ref, retried); the snapshot is built in spruce's own index and never touches the user's index or
    /// branch; secrets are masked as configured. Nothing is pushed: see [`Repo::journal_push`].
    ///
    /// The step goes to the active journal source (`journal.mode`, see [`crate::journal_store`]). A session that
    /// began in another one is refused (`session_source`), as is everything while the configuration is not valid
    /// (`journal_mode`, `journal_remote`, ...): nothing is written elsewhere instead.
    ///
    /// What is returned is in the journal. When the disk, a lock or git is in the way, that is an error
    /// (`journal_queued`: the step is safe and comes later; `journal_skipped`: it was not kept). A program that has to
    /// tell these apart, or tries again, uses [`Repo::journal_accept`].
    pub fn journal_record(&self, step: Step) -> Result<Event> {
        self.journal_step(step)?.event()
    }

    /// [`Repo::journal_record`], also telling what became of a step that is not in the journal (yet).
    pub fn journal_step(&self, step: Step) -> Result<StepOutcome> {
        self.journal_put(StepId::New, step)
    }

    /// [`Repo::journal_step`] with an `id` of the caller's own (1 to 128 letters, digits and `- _ . : /`; one step of
    /// one session), so that a step can be handed over again when nobody knows what became of it: after a crash of the
    /// caller, or an answer that never came. The session gets the step once, and every call returns the same event.
    ///
    /// The step is kept when this returns [`StepOutcome::Recorded`] or [`StepOutcome::Queued`]: the caller may forget
    /// it. [`StepOutcome::Skipped`]: it is not; the loss is counted ([`Repo::journal_unrecorded`]), and the same id may be
    /// tried again. An error is about what was given, the configuration or safe mode: trying again does not help.
    pub fn journal_accept(&self, id: &str, step: Step) -> Result<StepOutcome> {
        self.journal_put(StepId::Own(id), step)
    }

    /// Publish the steps that wait ([`StepOutcome::Queued`]), in every journal source, each in the source it was
    /// accepted for. Nothing is taken from a worktree, nothing is sent anywhere. For a program that runs no `spruce`
    /// commands: at its start, and now and then while [`Replay::pending`](crate::journal_spool::Replay) is not 0.
    pub fn journal_replay(&self) -> crate::journal_spool::Replay {
        crate::journal_spool::replay(self)
    }

    /// The steps that are not in the journals, by source: those that wait, and those that were lost.
    pub fn journal_unrecorded(&self) -> Vec<crate::journal_spool::Counts> {
        crate::journal_spool::counts(self)
    }

    fn journal_put(&self, id: StepId, step: Step) -> Result<StepOutcome> {
        if step.session.trim().is_empty() {
            return Err(Error::new(USAGE, "no_session", "a step needs a session id"));
        }
        if step.kind.trim().is_empty() {
            return Err(Error::new(USAGE, "no_kind", "a step needs a kind"));
        }
        if !(step.data.is_object() || step.data.is_null()) {
            return Err(Error::new(USAGE, "bad_data", "step data must be a JSON object"));
        }
        if step.tree.is_some() && step.worktree.is_some() {
            return Err(Error::new(USAGE, "tree_and_worktree", "a step takes either a tree or a worktree, not both"));
        }
        if step.tree.is_some() && !step.exclude.is_empty() {
            return Err(Error::new(USAGE, "tree_and_exclude", "exclude applies to a worktree, not to a tree"));
        }
        let session = journal::sanitize_id(&step.session);
        let mut r = journal::Rec::new(&step.kind, &step.summary, step.data);
        r.branch = step.branch;
        r.time = step.time;
        r.keep = step.keep;
        let dir = step.worktree.as_ref().map(|d| if d.is_absolute() { d.clone() } else { self.cwd.join(d) });
        let snap = match (&step.tree, dir.as_deref()) {
            (Some(t), _) => Some(journal::SnapshotSource::Tree(t)),
            (None, Some(d)) => {
                Some(journal::SnapshotSource::Dir(journal::SnapshotOf { dir: d, exclude: &step.exclude }))
            }
            (None, None) => None,
        };
        let agent = step.agent.unwrap_or_else(|| "external".into());
        journal::append_step(self, id, &session, &agent, r, snap)
    }

    /// Make the worktree at `dir` ready to build and test (see `prepare.rs`): by `rules`, else by the config and
    /// the files in the tree. Never fails: each step reports what it did.
    pub fn prepare_worktree(
        &self,
        dir: &std::path::Path,
        rules: Option<&[crate::prepare::Rule]>,
    ) -> crate::prepare::Prepared {
        match rules {
            Some(r) => crate::prepare::prepare_worktree(self, dir, &crate::ops::worktree::main_root(self), r),
            None => crate::ops::worktree::prepare(self, dir),
        }
    }

    /// First-parent commits of main, newest first, with who landed each (`limit`: at most that many).
    pub fn log(&self, limit: Option<usize>) -> Result<Vec<crate::landing::Landing>> {
        crate::landing::log(self, limit)
    }

    /// File locks of open branches (`spruce locks`).
    pub fn locks(&self) -> Result<Vec<crate::locks::Lock>> {
        Ok(crate::locks::held(self))
    }

    /// Move the changes a task makes under `paths` into a new task (`spruce split`); returns the same JSON as
    /// `spruce split --json` (`new`, `moved`, `kept`, ...).
    pub fn branch_split(
        &self,
        name: &str,
        paths: &[String],
        new: Option<&str>,
        summary: &str,
    ) -> Result<serde_json::Value> {
        let args = vec!["branch_split".to_string(), name.to_string()];
        self.op("split", &args, || {
            crate::ops::split::split(self, name.to_string(), paths.to_vec(), new.map(String::from), summary.to_string())
                .map(|o| o.data)
        })
    }

    /// Revisions of a task: the heads it was marked ready at, oldest first.
    pub fn branch_revisions(&self, name: &str) -> Result<Vec<crate::meta::Revision>> {
        Ok(self.branch(name)?.revisions)
    }

    /// What changed in a task between two revisions (numbers, `reviewed`, `head` or commits; default: the last
    /// reviewed head, else the previous revision → the current head), main's changes in between left out.
    pub fn branch_interdiff(
        &self,
        name: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<crate::revisions::Interdiff> {
        crate::revisions::interdiff(self, name, from, to)
    }

    /// The operation log, newest first (at most `limit`): spruce operations of this clone that moved refs.
    pub fn op_log(&self, limit: Option<usize>) -> Result<Vec<crate::oplog::Op>> {
        crate::oplog::list(self, limit)
    }

    /// Undo operation `n` (default: the newest one not undone yet); see `spruce op undo`. Returns what was done.
    pub fn op_undo(&self, n: Option<u64>, force: bool) -> Result<serde_json::Value> {
        crate::oplog::undo(self, n, force).map(|o| o.data)
    }

    /// Every mark, sorted by name (as this clone knows them: no fetch).
    pub fn marks(&self) -> Result<Vec<crate::marks::Mark>> {
        Ok(crate::marks::list(self)?.into_iter().map(|(m, _)| m).collect())
    }

    /// One mark (no fetch).
    pub fn mark(&self, name: &str) -> Result<crate::marks::Mark> {
        crate::marks::read(self, name)?.map(|(m, _)| m).ok_or_else(|| crate::marks::not_found(name))
    }

    /// A mark's events, newest first.
    pub fn mark_events(&self, name: &str) -> Result<Vec<crate::marks::Event>> {
        crate::marks::events(self, name)
    }

    /// Create mark `name` at `at` (default: main's head; must be on main).
    pub fn mark_create(&self, name: &str, at: Option<&str>, paths: &[String]) -> Result<crate::marks::Mark> {
        let args = vec!["mark_create".to_string(), name.to_string()];
        self.op("mark create", &args, || crate::marks::create(self, name, at, paths))
    }

    /// Move mark `name` forward to `to` (default: main's head). Refused when that is not ahead of it
    /// (`not_forward`) or the mark is paused (`mark_paused`).
    pub fn mark_move(&self, name: &str, to: Option<&str>) -> Result<crate::marks::Changed> {
        let args = vec!["mark_move".to_string(), name.to_string()];
        self.op("mark move", &args, || crate::marks::move_to(self, name, to))
    }

    /// Roll mark `name` back to `to`, a strict ancestor of its target.
    pub fn mark_rollback(&self, name: &str, to: &str, reason: Option<&str>) -> Result<crate::marks::Changed> {
        let args = vec!["mark_rollback".to_string(), name.to_string(), to.to_string()];
        self.op("mark rollback", &args, || crate::marks::rollback(self, name, to, reason))
    }

    /// Pause mark `name`: it is not moved forward until resumed.
    pub fn mark_pause(&self, name: &str, reason: Option<&str>) -> Result<crate::marks::Changed> {
        let args = vec!["mark_pause".to_string(), name.to_string()];
        self.op("mark pause", &args, || crate::marks::pause(self, name, reason))
    }

    pub fn mark_resume(&self, name: &str) -> Result<crate::marks::Changed> {
        let args = vec!["mark_resume".to_string(), name.to_string()];
        self.op("mark resume", &args, || crate::marks::resume(self, name))
    }

    /// Append a log entry to mark `name` at its current target.
    pub fn mark_log(&self, name: &str, text: &str) -> Result<crate::marks::Changed> {
        let args = vec!["mark_log".to_string(), name.to_string()];
        self.op("mark log", &args, || crate::marks::log(self, name, text))
    }

    /// Delete mark `name` (both refs).
    pub fn mark_delete(&self, name: &str) -> Result<crate::marks::Mark> {
        let args = vec!["mark_delete".to_string(), name.to_string()];
        self.op("mark delete", &args, || crate::marks::delete(self, name))
    }

    /// Check the landings on main against the branch metadata and `.spruce/people.toml`, and the marks.
    pub fn verify(&self) -> Result<crate::landing::Report> {
        crate::landing::verify(self)
    }

    /// Push journals as the push policy says (`Options::journal_push`, else `journal.push`): `none` pushes nothing,
    /// `metadata` stripped copies, `all` everything. Returns what happened, as JSON. With `journal.mode = "remote"`
    /// they go to the journal repository only, with `local` nowhere, whatever the policy.
    pub fn journal_push(&self) -> serde_json::Value {
        journal::push_journals(self)
    }

    /// Start tracking a branch that already exists: writes only its metadata (base, description, `external_id`,
    /// an `adopt` event). No worktree is made, nothing is checked out.
    pub fn branch_adopt(&self, a: Adopt) -> Result<BranchMeta> {
        let args = vec!["branch_adopt".to_string(), a.name.clone()];
        self.op_noted("adopt", &args, || self.branch_adopt_now(a))
    }

    fn branch_adopt_now(&self, a: Adopt) -> Result<BranchMeta> {
        crate::ops::validate_name(self, &a.name)?;
        // every ref this needs at once: from the ref files, else one git process
        let tracking = format!("refs/remotes/{}/{}", self.remote, a.name);
        let published = self.published_ref(&a.name);
        let mut names = vec![meta_ref(&a.name), format!("refs/heads/{}", a.name), published, tracking, self.main_ref()];
        names.extend(a.base.clone());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let found = self.git.revs(&names)?;
        if found[0].is_some() {
            return Err(Error::new(USAGE, "branch_exists", format!("spruce already tracks '{}'", a.name)));
        }
        let head = found[1]
            .clone()
            .or_else(|| found[2].clone())
            .ok_or_else(|| Error::not_found("branch", format!("no git branch named '{}'", a.name)))?;
        // stacked: the parent head this branch took in (its merge base with the parent)
        let parent_head = match &a.parent {
            Some(p) => {
                let (pm, _) = meta::read(&self.git, p)?.ok_or_else(|| meta::not_found(p))?;
                if pm.status != Status::Open {
                    return Err(Error::new(
                        USAGE,
                        "parent_not_open",
                        format!("{p} is {}: stack on open branches only", pm.status.as_str()),
                    ));
                }
                let ph = crate::stack::head_of(self, &pm);
                Some(self.git.merge_base(&ph, &head).unwrap_or(ph))
            }
            None => None,
        };
        let base = match &a.base {
            Some(b) => found[5].clone().ok_or_else(|| Error::not_found("commit", format!("no commit {b}")))?,
            None => match &parent_head {
                Some(ph) => ph.clone(),
                None => found[4].as_ref().and_then(|mh| self.git.merge_base(mh, &head)).unwrap_or_else(|| head.clone()),
            },
        };
        let m = BranchMeta {
            format: meta::FORMAT,
            name: a.name.clone(),
            author: self.user(),
            created: now(),
            base,
            status: Status::Open,
            head: head.clone(),
            ready_head: None,
            merged_as: None,
            closed_reason: None,
            merged_by: None,
            external_id: a.external_id,
            description: a.description.trim().to_string(),
            parent: a.parent,
            parent_head,
            ..Default::default()
        };
        let c = meta::write(&self.git, &m, std::slice::from_ref(&head), "adopt")?;
        let meta_up = RefUpdate { src: Some(c), dst: meta_ref(&a.name), expect: None };
        if a.push && self.has_remote() {
            let branch_up =
                RefUpdate { src: Some(head), dst: format!("refs/heads/{}", a.name), expect: found[3].clone() };
            self.push(&[branch_up, meta_up])?;
        } else if a.push {
            self.update_local(&[meta_up])?;
        } else {
            self.update_local_held(&[meta_up])?;
        }
        Ok(m)
    }

    /// Squash-merge `name` into main, as `spruce merge` does, with the options a program needs (see
    /// [`MergeOpts`](crate::ops::merge::MergeOpts): a given head, the main and tree it must land on, a landing with
    /// no network, no auto-pull, more trailers). A dry run writes nothing and returns `commit: None`.
    pub fn branch_merge(
        &self,
        name: &str,
        opts: &crate::ops::merge::MergeOpts,
    ) -> std::result::Result<crate::ops::merge::Merged, MergeError> {
        Ok(self.branch_merge_by(name, None, opts)?.merged)
    }

    /// [`Repo::branch_merge`] by a registered agent, as `spruce merge --agent`: `agent` is its address, exactly as
    /// `.spruce/people.toml` on main has it. Main has to allow it right before the landing (`[merge] agent = true`, the
    /// agent's entry and its sponsor), and the merge policy holds as for everyone; else it is `MergeError::Policy`. The
    /// record and the trailers name the agent, whatever identity this repository was opened with, and its sponsor.
    ///
    /// `override_reason` is refused (`agent_override`), as are `trailers` that begin with `Spruce-`. With `head` the
    /// published head has to be that very commit, the one that was checked, else `head_moved`: no older one lands.
    pub fn branch_merge_as_agent(
        &self,
        name: &str,
        agent: &str,
        opts: &crate::ops::merge::MergeOpts,
    ) -> std::result::Result<MergedByAgent, MergeError> {
        let r = self.branch_merge_by(name, Some(agent), opts)?;
        Ok(MergedByAgent { merged: r.merged, agent_landing: r.by_agent.unwrap_or_default() })
    }

    /// The landing of task `name` by an agent (`spruce merge --agent`), as its record here has it: the agent and the person
    /// it landed for. `None`: it has not landed, or in the usual way.
    pub fn agent_landing(&self, name: &str) -> Result<Option<crate::AgentLanding>> {
        let (m, _) = meta::read(&self.git, name)?.ok_or_else(|| meta::not_found(name))?;
        crate::agent_landing::of_task(self, &m)
    }

    /// Whether agents may land here, which are registered, and with `name` what is in the way of that task (what
    /// `spruce status` has as `landing`). As this clone knows main and the task: no fetch.
    pub fn landing_mode(&self, name: Option<&str>) -> Result<crate::agent_landing::LandingMode> {
        let Some(name) = name else { return Ok(crate::agent_landing::mode(self, None)) };
        let (m, record) = meta::read(&self.git, name)?.ok_or_else(|| meta::not_found(name))?;
        let blockers = crate::policy::of_branch(self, &m, &record);
        let task = crate::agent_landing::Task { meta: &m, record: &record, blockers: &blockers, other: vec![] };
        Ok(crate::agent_landing::mode(self, Some(task)))
    }

    fn branch_merge_by(
        &self,
        name: &str,
        agent: Option<&str>,
        opts: &crate::ops::merge::MergeOpts,
    ) -> std::result::Result<crate::ops::merge::Landed, MergeError> {
        let go = || crate::ops::merge::land(self, name, opts, agent);
        let res = if opts.dry_run {
            go()
        } else {
            let args = vec!["branch_merge".to_string(), name.to_string()];
            self.op("merge", &args, go)
        };
        res.map_err(MergeError::from)
    }

    /// What the merge policy has against landing `name` at `head` (default: its published head) now; empty: nothing.
    /// For a program that moves main itself: `branch_merge` asks this on its own, [`Repo::branch_merged`] never does, it
    /// records what has happened. As this clone knows the branch: no fetch. Path owners (`.spruce/owners` on main) are
    /// asked about what merging `head` into main as it is now changes; a branch stacked on open ones, after these.
    pub fn merge_blockers(&self, name: &str, head: Option<&str>) -> Result<Vec<crate::policy::Blocker>> {
        let (m, commit) = meta::read(&self.git, name)?.ok_or_else(|| meta::not_found(name))?;
        let head = match head {
            Some(h) => self
                .git
                .rev(&format!("{h}^{{commit}}"))
                .ok_or_else(|| Error::not_found("commit", format!("no commit {h}")))?,
            None => crate::review::head_of(self, &m),
        };
        let mut found = crate::policy::blockers_at(self, &m, &commit, &head, self.main_head().as_deref());
        let owners = crate::ops::merge::owners_ahead(self, &m, &commit, &head, &Default::default())?;
        found.extend(crate::policy::owner_blockers(
            self,
            &m,
            Some(&commit),
            &head,
            owners.as_ref(),
            &Default::default(),
        ));
        Ok(found)
    }

    /// Record that another program landed `name` on main as commit `merged_as`, by `merged_by` (`Name <email>`;
    /// default: this repository's identity). The commit must be on main. Nothing is asked of the merge policy: main has
    /// moved already ([`Repo::merge_blockers`] is for before).
    pub fn branch_merged(&self, name: &str, merged_as: &str, merged_by: Option<String>) -> Result<BranchMeta> {
        let args = vec!["branch_merged".to_string(), name.to_string(), merged_as.to_string()];
        self.op_noted("merged", &args, || self.branch_merged_now(name, merged_as, merged_by))
    }

    fn branch_merged_now(&self, name: &str, merged_as: &str, merged_by: Option<String>) -> Result<BranchMeta> {
        let by = merged_by.unwrap_or_else(|| self.identity_string());
        // one fetch (inside the change); the commit is checked against main as that fetch left it
        let on_main = || {
            let found = self.git.revs(&[merged_as, &self.main_ref()])?;
            let sha = found[0].clone().ok_or_else(|| Error::not_found("commit", format!("no commit {merged_as}")))?;
            let main = found[1].clone().ok_or_else(|| Error::new(USAGE, "no_main", "main has no commits"))?;
            if !self.git.is_ancestor(&sha, &main) {
                return Err(Error::new(USAGE, "not_on_main", format!("{merged_as} is not on {}", self.main)));
            }
            Ok(sha)
        };
        let event = |sha: &String| format!("merged {}", crate::util::short(sha));
        let m = meta::change(self, name, on_main, event, |m, sha| {
            if m.status == Status::Merged && m.merged_as.as_deref() != Some(sha.as_str()) {
                return Err(Error::new(USAGE, "already_merged", format!("{name} is already merged")));
            }
            m.status = Status::Merged;
            m.merged_as = Some(sha.clone());
            m.merged_by = Some(by.clone());
            Ok(())
        })?;
        if let Some(by) = &m.merged_as {
            crate::ops::revert::landed(self, name, by);
        }
        Ok(m)
    }

    /// The best common ancestor of two revisions, as `git merge-base a b` prints it (`None`: none, or no such
    /// commit). With no process when one is an ancestor of the other in loose commits (a branch made from main and
    /// main): what a caller writing a branch record for its base needs, instead of `git merge-base` itself.
    pub fn merge_base(&self, a: &str, b: &str) -> Option<String> {
        self.git.merge_base(a, b)
    }

    /// Every task branch spruce knows (open, merged and closed), from `refs/spruce/branches/*`.
    pub fn branch_list(&self) -> Result<Vec<BranchMeta>> {
        Ok(meta::list(&self.git)?.into_iter().map(|(m, _)| m).collect())
    }

    /// One branch's metadata.
    pub fn branch(&self, name: &str) -> Result<BranchMeta> {
        meta::read(&self.git, name)?.map(|(m, _)| m).ok_or_else(|| meta::not_found(name))
    }

    /// Mark `name` ready to merge at `head` (default: its head on the remote). The branch needs a description;
    /// `description` replaces it when given.
    pub fn branch_ready(&self, name: &str, head: Option<&str>, description: Option<String>) -> Result<BranchMeta> {
        let args = vec!["branch_ready".to_string(), name.to_string()];
        self.op_noted("ready", &args, || self.branch_ready_now(name, head, description))
    }

    fn branch_ready_now(&self, name: &str, head: Option<&str>, description: Option<String>) -> Result<BranchMeta> {
        // the metadata and the head at once: from the files, else one git process
        let rev = match head {
            Some(h) => h.to_string(),
            None => self.published_ref(name),
        };
        let r = meta::read_with(&self.git, name, &[&rev])?.ok_or_else(|| meta::not_found(name))?;
        let head = match (head, r.more[0].clone()) {
            (_, Some(c)) => c,
            (Some(h), None) => return Err(Error::not_found("commit", format!("no commit {h}"))),
            (None, None) => {
                return Err(Error::new(crate::error::DIRTY, "unpushed", format!("{name} is not pushed")));
            }
        };
        crate::ops::branch::mark_ready_known(self, name, &head, description, Some(r.meta))
    }

    /// The places journals are read from: `normal`, `local`, `remote-<hash>`; the active one takes new sessions.
    pub fn journal_sources(&self) -> Vec<crate::journal_store::Source> {
        crate::journal_store::sources(self)
    }

    /// The journal source of a session as [`Repo::journal_sessions`] names it.
    pub fn journal_source(&self, session: &str) -> Result<String> {
        let (store, bare) = crate::journal_store::locate(self, session)?;
        if !store.has(self, &bare) {
            return Err(Error::not_found("session", format!("no journal session '{session}'")));
        }
        Ok(store.id().to_string())
    }

    /// Sessions of one journal source, most recent first, each as `<source>:<session>`.
    pub fn journal_sessions_in(&self, source: &str) -> Result<Vec<String>> {
        let store = crate::journal_store::by_id(self, source)?;
        Ok(store.sessions(self)?.into_iter().map(|(s, _)| format!("{}:{s}", store.id())).collect())
    }

    /// Journal sessions of every source, most recent first. One that several sources have is `<source>:<session>`;
    /// every method that takes a session takes that form.
    pub fn journal_sessions(&self) -> Result<Vec<String>> {
        Ok(journal::sessions(self)?.into_iter().map(|(s, _)| s).collect())
    }

    /// Every step of a session, oldest first.
    pub fn journal(&self, session: &str) -> Result<Vec<Event>> {
        let (store, bare) = crate::journal_store::locate(self, session)?;
        if !store.has(self, &bare) {
            return Err(Error::not_found("session", format!("no journal session '{session}'")));
        }
        Ok(journal::read_events(self, &format!("{}:{bare}", store.id()))?.into_iter().map(|(_, e)| e).collect())
    }

    /// What step `step` of `session` changed.
    pub fn journal_diff(&self, session: &str, step: u64) -> Result<StepDiff> {
        journal::step_diff(self, session, step, false)
    }

    /// Roll the working tree back to step `step`; the tree as it was is recorded as a new step first (in a new
    /// session when `session` belongs to a journal source that is not the active one: [`Restored::undo_session`]).
    pub fn restore_step(&self, session: &str, step: u64) -> Result<Restored> {
        journal::restore_to(self, session, step, &[])
    }

    /// Roll only `paths` (relative to [`Options::cwd`](crate::Options), default the worktree root) back to step
    /// `step`, exactly: files under them the snapshot lacks are removed. The tree as it was is recorded first.
    pub fn restore_step_paths(&self, session: &str, step: u64, paths: &[String]) -> Result<Restored> {
        journal::restore_to(self, session, step, paths)
    }

    /// Where line `line` (1-based) of `path` came from: commit, task branch, agent step, prompt. `path` is
    /// relative to the worktree root; `rev`: look at a revision instead of the working tree.
    pub fn why(&self, path: &str, line: usize, rev: Option<&str>) -> Result<LineOrigin> {
        why::line(self, rev, path, line)
    }
}

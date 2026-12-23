//! Python bindings for spruce-vcs-core: `import spruce`.
//!
//! Every method returns plain Python data (dicts, lists, strings, numbers), converted through JSON from the
//! library's serializable types; failures raise `spruce.SpruceError`. Git work runs with the GIL released.

use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyValueError};
use pyo3::prelude::*;
use serde::Serialize;
use spruce_vcs_core::marks;
use spruce_vcs_core::ops::{branch as br, merge as mg, setup, work};
use spruce_vcs_core::output::ok_json;
use spruce_vcs_core::prepare::Rule;
use spruce_vcs_core::{Adopt, ErrorKind, Identity, JournalPush, Main, NewCheck, Options, Out, Outcome, Step};
use std::path::PathBuf;

create_exception!(
    spruce,
    SpruceError,
    PyException,
    "A spruce operation failed: see kind, code, slug, message, next, data."
);

/// The stable name of an error kind, as `SpruceError.kind`.
fn kind_name(k: &ErrorKind) -> &'static str {
    match k {
        ErrorKind::General => "general",
        ErrorKind::Git { .. } => "git",
        ErrorKind::Usage => "usage",
        ErrorKind::NotFound(_) => "not_found",
        ErrorKind::Locked => "locked",
        ErrorKind::Dirty => "dirty",
        ErrorKind::Conflict { .. } => "conflict",
        ErrorKind::RefMoved { .. } => "ref_moved",
        ErrorKind::Network => "network",
        ErrorKind::Auth => "auth",
        ErrorKind::Uncertified => "uncertified",
        ErrorKind::Integrity => "integrity",
        ErrorKind::MergePolicy { .. } => "merge_policy",
    }
}

fn json<'py>(py: Python<'py>, v: &impl Serialize) -> PyResult<Bound<'py, PyAny>> {
    let s = serde_json::to_string(v).map_err(|e| PyValueError::new_err(e.to_string()))?;
    py.import("json")?.call_method1("loads", (s,))
}

fn from_py(py: Python<'_>, v: Option<&Bound<'_, PyAny>>) -> PyResult<serde_json::Value> {
    let Some(v) = v else { return Ok(serde_json::Value::Null) };
    let s: String = py.import("json")?.call_method1("dumps", (v,))?.extract()?;
    serde_json::from_str(&s).map_err(|e| PyValueError::new_err(e.to_string()))
}

fn err(py: Python<'_>, e: spruce_vcs_core::Error) -> PyErr {
    let pe = SpruceError::new_err(e.message.clone());
    let v = pe.value(py);
    let set = || -> PyResult<()> {
        v.setattr("kind", kind_name(&e.kind))?;
        v.setattr("code", e.kind.code())?;
        v.setattr("slug", e.slug.as_str())?;
        v.setattr("message", e.message.as_str())?;
        v.setattr("next", e.next.clone())?;
        v.setattr("data", json(py, &e.data)?)?;
        Ok(())
    };
    match set() {
        Ok(()) => pe,
        Err(other) => other,
    }
}

/// A branch's metadata with its description (kept in `description.md`, not in `branch.toml`).
#[derive(Serialize)]
struct Branch {
    #[serde(flatten)]
    meta: spruce_vcs_core::BranchMeta,
    description: String,
}

fn branch(m: spruce_vcs_core::BranchMeta) -> Branch {
    Branch { description: m.description.clone(), meta: m }
}

/// Run `f` without the GIL and turn its result into Python data.
fn call<'py, T: Serialize + Send>(
    py: Python<'py>,
    f: impl FnOnce() -> spruce_vcs_core::Result<T> + Send,
) -> PyResult<Bound<'py, PyAny>> {
    match py.detach(f) {
        Ok(v) => json(py, &v),
        Err(e) => Err(err(py, e)),
    }
}

/// Run a command without the GIL; return its `--json` document (`ok`, its fields, `recommended_next_commands`).
fn run_out<'py>(
    py: Python<'py>,
    f: impl FnOnce() -> spruce_vcs_core::Result<Out> + Send,
) -> PyResult<Bound<'py, PyAny>> {
    call(py, || f().map(|o| ok_json(&o)))
}

fn identity(name: Option<String>, email: Option<String>, signing_key: Option<String>) -> PyResult<Option<Identity>> {
    match (name, email) {
        (Some(name), Some(email)) => Ok(Some(Identity { name, email, signing_key })),
        (None, None) => Ok(None),
        _ => Err(PyValueError::new_err("give both name and email, or neither")),
    }
}

/// The command line an operation stands for, as `spruce op log` shows it: `cmd`, then `--flag value` for each
/// given option, then the positional arguments.
fn op_args(cmd: &str, flags: &[(&str, Option<String>)], pos: &[String]) -> Vec<String> {
    let mut a: Vec<String> = cmd.split(' ').map(String::from).collect();
    for (f, v) in flags {
        match v.as_deref() {
            None => {}
            Some("") => a.push(format!("--{f}")),
            Some(v) => {
                a.push(format!("--{f}"));
                a.push(v.to_string());
            }
        }
    }
    a.extend(pos.iter().cloned());
    a
}

/// `Some("")` for a set switch (`--flag` without a value), `None` otherwise.
fn switch(on: bool) -> Option<String> {
    on.then(String::new)
}

/// `opts` in safe mode when the caller asks for it, or when this process was started in it (`SPRUCE_SAFE`, as the CLI
/// and `spruce agent run` set it).
fn safely(opts: Options, safe: bool) -> Options {
    let env = std::env::var(spruce_vcs_core::safe::ENV).is_ok_and(|v| spruce_vcs_core::safe::truthy(&v));
    if safe || env { opts.safe() } else { opts }
}

/// Set up spruce in `path` (created and `git init`ed when needed), like `spruce init`. `local_main`: main is a
/// local branch, no remote needed. The lock-file merge driver is not configured: it runs the `spruce` binary
/// (`spruce merge-driver install` sets it up). `safe`: safe mode, as `spruce --safe init`. Returns the `--json` document
/// of `spruce init`.
#[pyfunction]
#[pyo3(signature = (path, remote=None, create_remote=None, local_main=false, name=None, email=None, signing_key=None, safe=false))]
#[allow(clippy::too_many_arguments)]
fn init<'py>(
    py: Python<'py>,
    path: PathBuf,
    remote: Option<String>,
    create_remote: Option<PathBuf>,
    local_main: bool,
    name: Option<String>,
    email: Option<String>,
    signing_key: Option<String>,
    safe: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let identity = identity(name, email, signing_key)?;
    let main = local_main.then(|| Main::Local("main".into()));
    let opts = safely(Options { identity, main, ..Options::from_config() }, safe);
    run_out(py, || setup::init(path, remote, create_remote, spruce_vcs_core::config::DEFAULT_CONFIG, opts))
}

/// A session as the library names it: in `source` when it is given.
fn in_source(source: Option<&str>, session: &str) -> String {
    spruce_vcs_core::journal_store::qualify(source, Some(session)).unwrap_or_default()
}

/// A spruce repository: any directory inside one of its worktrees.
#[pyclass(frozen, module = "spruce")]
struct Repo {
    inner: spruce_vcs_core::Repo,
}

impl Repo {
    /// [`call`]; with safe mode on, nothing an error says looks like a secret.
    fn call<'py, T: Serialize + Send>(
        &self,
        py: Python<'py>,
        f: impl FnOnce() -> spruce_vcs_core::Result<T> + Send,
    ) -> PyResult<Bound<'py, PyAny>> {
        let safe = self.inner.is_safe();
        call(py, || f().map_err(|e| if safe { spruce_vcs_core::safe::scrub_error(e) } else { e }))
    }

    /// [`run_out`], likewise.
    fn run_out<'py>(
        &self,
        py: Python<'py>,
        f: impl FnOnce() -> spruce_vcs_core::Result<Out> + Send,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || f().map(|o| ok_json(&o)))
    }
}

#[pymethods]
impl Repo {
    /// Open the repository containing `path`. `name` + `email` (+ `signing_key`) set the author of what spruce
    /// writes; otherwise git's `user.name` / `user.email`. `journal_push`: "none" | "metadata" | "all"; default:
    /// `journal.push` from `.spruce/config.toml`. `agent`: who the journal events that commands record themselves
    /// (a restore) are attributed to; default `user`. Relative paths given to methods are relative to the root.
    /// `safe`: safe mode, also when the config does not ask for it (`False` does not turn it off).
    #[new]
    #[pyo3(signature = (path, name=None, email=None, signing_key=None, journal_push=None, agent=None, safe=false))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        py: Python<'_>,
        path: PathBuf,
        name: Option<String>,
        email: Option<String>,
        signing_key: Option<String>,
        journal_push: Option<&str>,
        agent: Option<String>,
        safe: bool,
    ) -> PyResult<Self> {
        let identity = identity(name, email, signing_key)?;
        let journal_push = match journal_push {
            None => None,
            Some("none") => Some(JournalPush::None),
            Some("metadata") => Some(JournalPush::Metadata),
            Some("all") => Some(JournalPush::All),
            Some(other) => return Err(PyValueError::new_err(format!("journal_push: unknown policy {other:?}"))),
        };
        let opts = safely(Options { identity, journal_push, agent, ..Options::from_config() }, safe);
        match py.detach(|| spruce_vcs_core::Repo::open(&path, opts)) {
            Ok(inner) => Ok(Repo { inner }),
            Err(e) => Err(err(py, e)),
        }
    }

    /// The root of the worktree the repository was opened in.
    #[getter]
    fn root(&self) -> PathBuf {
        self.inner.root.clone()
    }

    /// The name of the main branch.
    #[getter]
    fn main(&self) -> String {
        self.inner.main.clone()
    }

    /// Safe mode is on: by `safe=True`, by the config or by `SPRUCE_SAFE`.
    #[getter]
    fn safe(&self) -> bool {
        self.inner.is_safe()
    }

    /// Look for what safe mode forbids, like `spruce safe check`: in what a commit or a snapshot would take now, or
    /// (`history`) in everything the refs and the journals here hold. Works with safe mode off and changes nothing.
    /// Returns `status` ("clean", "findings" or "inspection_failed"), `findings`, `failures` and counters; it does not
    /// raise for them.
    #[pyo3(signature = (history=false))]
    fn safe_check<'py>(&self, py: Python<'py>, history: bool) -> PyResult<Bound<'py, PyAny>> {
        call(py, || {
            let audit = self.inner.safe_check(history).map_err(spruce_vcs_core::safe::scrub_error)?;
            Ok(audit.json()["safe"].take())
        })
    }

    fn __repr__(&self) -> String {
        format!("spruce.Repo({:?})", self.inner.root)
    }

    /// Every task branch's metadata.
    fn branches<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || Ok(self.inner.branch_list()?.into_iter().map(branch).collect::<Vec<_>>()))
    }

    /// One task branch's metadata.
    fn branch<'py>(&self, py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.branch(name).map(branch))
    }

    /// Mark a branch ready to merge at `head` (default: its current head), optionally with a new description.
    #[pyo3(signature = (name, head=None, description=None))]
    fn branch_ready<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        head: Option<&str>,
        description: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.branch_ready(name, head, description).map(branch))
    }

    /// Record that another program landed the branch on main as commit `merged_as`.
    #[pyo3(signature = (name, merged_as, merged_by=None))]
    fn branch_merged<'py>(
        &self,
        py: Python<'py>,
        name: &str,
        merged_as: &str,
        merged_by: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.branch_merged(name, merged_as, merged_by).map(branch))
    }

    /// Track a branch another program made.
    #[pyo3(signature = (name, description, base=None, external_id=None, push=false, parent=None))]
    #[allow(clippy::too_many_arguments)]
    fn branch_adopt<'py>(
        &self,
        py: Python<'py>,
        name: String,
        description: String,
        base: Option<String>,
        external_id: Option<String>,
        push: bool,
        parent: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || {
            self.inner.branch_adopt(Adopt { name, base, description, external_id, push, parent }).map(branch)
        })
    }

    /// The places journals are kept (`journal.mode`): `id` (`normal`, `local`, `remote-<hash>`), `active`,
    /// `destination`, `sessions`, `pending`, `sync_error`.
    fn journal_sources<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || Ok(self.inner.journal_sources()))
    }

    /// The id of the journal source a session is in.
    fn journal_source<'py>(&self, py: Python<'py>, session: &str) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.journal_source(session))
    }

    /// Ids of all journal sessions, newest first; one that several sources have is `<source>:<session>`. With
    /// `source`, those of that source, each as `<source>:<session>`.
    #[pyo3(signature = (source=None))]
    fn journal_sessions<'py>(&self, py: Python<'py>, source: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || match source {
            Some(s) => self.inner.journal_sessions_in(s),
            None => self.inner.journal_sessions(),
        })
    }

    /// A session's events, oldest first. `source`: the journal source to read (needed when several have the
    /// session; `<source>:<session>` says the same).
    #[pyo3(signature = (session, source=None))]
    fn journal<'py>(&self, py: Python<'py>, session: &str, source: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.journal(&in_source(source, session)))
    }

    /// Append a step to a session's journal; with `worktree`, snapshot its files (minus `exclude`); with `tree` (a
    /// tree, a commit or a ref; not with `worktree`), snapshot that tree. `keep`: mark the session kept, so
    /// `journal prune` never deletes it (later steps carry the mark). Returns the event. The step goes to the active
    /// journal source; a session that began in another one is refused (`session_source`).
    #[pyo3(signature = (session, kind, summary, data=None, agent=None, worktree=None, exclude=None, branch=None, time=None, keep=false, tree=None))]
    #[allow(clippy::too_many_arguments)]
    fn journal_record<'py>(
        &self,
        py: Python<'py>,
        session: String,
        kind: String,
        summary: String,
        data: Option<&Bound<'py, PyAny>>,
        agent: Option<String>,
        worktree: Option<PathBuf>,
        exclude: Option<Vec<String>>,
        branch: Option<String>,
        time: Option<String>,
        keep: bool,
        tree: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let data = match from_py(py, data)? {
            serde_json::Value::Null => serde_json::json!({}),
            v => v,
        };
        let exclude = exclude.unwrap_or_default();
        let step = Step { session, kind, summary, agent, data, worktree, exclude, tree, branch, time, keep };
        self.call(py, || self.inner.journal_record(step))
    }

    /// What step `step` of a session changed: the snapshots, the patch and the journal source.
    #[pyo3(signature = (session, step, source=None))]
    fn journal_diff<'py>(
        &self,
        py: Python<'py>,
        session: &str,
        step: u64,
        source: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.journal_diff(&in_source(source, session), step))
    }

    /// Roll the working tree (or only `paths`, exactly) back to a step's snapshot; recorded as a step itself
    /// (`undo_step` of `undo_session`), so it can be undone.
    #[pyo3(signature = (session, step, paths=None, source=None))]
    fn restore_step<'py>(
        &self,
        py: Python<'py>,
        session: &str,
        step: u64,
        paths: Option<Vec<String>>,
        source: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let paths = paths.unwrap_or_default();
        self.call(py, || self.inner.restore_step_paths(&in_source(source, session), step, &paths))
    }

    /// Where line `line` of `path` came from: commit, task branch, the agent step and its prompt.
    #[pyo3(signature = (path, line, rev=None))]
    fn why<'py>(&self, py: Python<'py>, path: &str, line: usize, rev: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.why(path, line, rev))
    }

    /// First-parent commits of main, newest first, with who landed each.
    #[pyo3(signature = (limit=None))]
    fn log<'py>(&self, py: Python<'py>, limit: Option<usize>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.log(limit))
    }

    /// File locks of open branches: path, branch, owner, time, reason.
    fn locks<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.locks())
    }

    /// Move the changes a task makes under `paths` into a new task; both stay open.
    #[pyo3(signature = (name, paths, summary, new=None))]
    fn branch_split<'py>(
        &self,
        py: Python<'py>,
        name: String,
        paths: Vec<String>,
        summary: String,
        new: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.branch_split(&name, &paths, new.as_deref(), &summary))
    }

    /// Revisions of a task: the heads it was marked ready at.
    fn branch_revisions<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.branch_revisions(&name))
    }

    /// What changed between two revisions of a task (main's changes left out).
    #[pyo3(signature = (name, from_=None, to=None))]
    fn branch_interdiff<'py>(
        &self,
        py: Python<'py>,
        name: String,
        from_: Option<String>,
        to: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.branch_interdiff(&name, from_.as_deref(), to.as_deref()))
    }

    /// The operation log, newest first: spruce operations of this clone that moved refs.
    #[pyo3(signature = (limit=None))]
    fn op_log<'py>(&self, py: Python<'py>, limit: Option<usize>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.op_log(limit))
    }

    /// Undo operation `n` (default: the newest one not undone yet).
    #[pyo3(signature = (n=None, force=false))]
    fn op_undo<'py>(&self, py: Python<'py>, n: Option<u64>, force: bool) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.op_undo(n, force))
    }

    /// Check the landings on main against branch metadata and `.spruce/people.toml`.
    fn verify<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || self.inner.verify())
    }

    /// Make a worktree ready to build and test; `rules` like ["uv", "node", "cargo"], default: detected.
    #[pyo3(signature = (path, rules=None))]
    fn prepare_worktree<'py>(
        &self,
        py: Python<'py>,
        path: PathBuf,
        rules: Option<Vec<String>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let rules: Option<Vec<Rule>> = match rules {
            None => None,
            Some(names) => Some(
                names
                    .iter()
                    .map(|n| Rule::parse(n).ok_or_else(|| PyValueError::new_err(format!("unknown rule {n:?}"))))
                    .collect::<PyResult<_>>()?,
            ),
        };
        self.call(py, || Ok(self.inner.prepare_worktree(&path, rules.as_deref())))
    }

    /// Push journals as the push policy says; returns what happened. With `journal.mode = "remote"` they go to the
    /// journal repository only, with `local` nowhere, whatever the policy. A refusal of safe mode is raised.
    fn journal_push<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || spruce_vcs_core::journal::try_push_journals(&self.inner))
    }

    /// The lines about pushes since the last call that went where others can read them, or nobody can tell who can.
    fn take_publication_notices<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || Ok(self.inner.take_publication_notices()))
    }

    /// Exchanges with the journal repository that failed since the last call (without secrets).
    fn take_journal_warnings<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.call(py, || Ok(self.inner.take_journal_warnings()))
    }

    // ---------- commands: what the CLI does, returning its `--json` document ----------

    /// Start a task branch, like `spruce start`: from the head of main; `on`: stacked on another open branch;
    /// `from_step`: from the snapshot of a journal step (of `session`, in `journal_source`). `worktree`: in a new
    /// worktree (at `dir`).
    #[pyo3(signature = (summary="", name=None, on=None, from_step=None, session=None, worktree=false, dir=None, journal_source=None))]
    #[allow(clippy::too_many_arguments)]
    fn start<'py>(
        &self,
        py: Python<'py>,
        summary: &str,
        name: Option<String>,
        on: Option<String>,
        from_step: Option<u64>,
        session: Option<String>,
        worktree: bool,
        dir: Option<PathBuf>,
        journal_source: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let session = spruce_vcs_core::journal_store::qualify(journal_source, session.as_deref());
        if on.is_some() && from_step.is_some() {
            return Err(PyValueError::new_err("give on or from_step, not both"));
        }
        let args = op_args(
            "start",
            &[
                ("name", name.clone()),
                ("on", on.clone()),
                ("from-step", from_step.map(|s| s.to_string())),
                ("session", session.clone()),
                ("worktree", switch(worktree)),
                ("dir", dir.as_ref().map(|d| d.to_string_lossy().into_owned())),
            ],
            &[summary.to_string()],
        );
        let origin = match (on, from_step) {
            (Some(p), _) => br::Origin::On(p),
            (None, Some(step)) => br::Origin::Step { session, step },
            (None, None) => br::Origin::Main,
        };
        let dir = dir.map(|d| if d.is_absolute() { d } else { self.inner.cwd.join(d) });
        let place = if worktree { br::Place::Worktree(dir) } else { br::Place::Here };
        self.run_out(py, || self.inner.op("start", &args, || br::start_from(&self.inner, summary, name, place, origin)))
    }

    /// Checkpoint every change (or only `paths`) on the current branch, like `spruce commit`; `push` it too.
    #[pyo3(signature = (paths=None, push=false, no_verify=false))]
    fn commit<'py>(
        &self,
        py: Python<'py>,
        paths: Option<Vec<String>>,
        push: bool,
        no_verify: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let paths = paths.unwrap_or_default();
        let args = op_args("commit", &[("push", switch(push)), ("no-verify", switch(no_verify))], &paths);
        self.run_out(py, || self.inner.op("commit", &args, || work::commit(&self.inner, paths, push, no_verify)))
    }

    /// Push the current branch and its metadata, like `spruce push`. `dry_run`: send nothing, return who would get what.
    #[pyo3(signature = (force=false, dry_run=false))]
    fn push<'py>(&self, py: Python<'py>, force: bool, dry_run: bool) -> PyResult<Bound<'py, PyAny>> {
        if dry_run {
            return self.run_out(py, || work::push_preview(&self.inner, force));
        }
        let args = op_args("push", &[("force", switch(force))], &[]);
        self.run_out(py, || self.inner.op("push", &args, || work::push(&self.inner, force)))
    }

    /// Merge main into the current branch, like `spruce pull`. Conflicted files are committed with markers and
    /// listed in `conflicts`: remove the markers, then `resolve()`. `continue_` / `abort`: finish or drop a pull
    /// git stopped in the middle of.
    #[pyo3(signature = (continue_=false, abort=false))]
    fn pull<'py>(&self, py: Python<'py>, continue_: bool, abort: bool) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("pull", &[("continue", switch(continue_)), ("abort", switch(abort))], &[]);
        self.run_out(py, || self.inner.op("pull", &args, || work::pull(&self.inner, continue_, abort)))
    }

    /// Mark conflicted files as resolved after their markers are gone (default: every such file), like
    /// `spruce resolve`. A `pull` with conflicts commits the markers and lists them in `conflicts`.
    #[pyo3(signature = (paths=None))]
    fn resolve<'py>(&self, py: Python<'py>, paths: Option<Vec<String>>) -> PyResult<Bound<'py, PyAny>> {
        let paths = paths.unwrap_or_default();
        let args = op_args("resolve", &[], &paths);
        self.run_out(py, || self.inner.op("resolve", &args, || work::resolve(&self.inner, paths)))
    }

    /// Where the worktree stands, like `spruce status`.
    fn status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.run_out(py, || work::status(&self.inner))
    }

    /// The current branch's description; with `text`, set it (`append`: add a paragraph), like `spruce desc`.
    #[pyo3(signature = (text=None, append=false))]
    fn desc<'py>(&self, py: Python<'py>, text: Option<String>, append: bool) -> PyResult<Bound<'py, PyAny>> {
        let Some(text) = text else {
            return self.run_out(py, || br::desc(&self.inner, vec![], None, false));
        };
        let args = op_args("desc", &[("append", switch(append))], std::slice::from_ref(&text));
        self.run_out(py, || self.inner.op("desc", &args, || br::desc(&self.inner, vec![], Some(text), append)))
    }

    /// Mark the current branch ready at its head (`off`: not ready), like `spruce ready`.
    #[pyo3(signature = (off=false))]
    fn ready<'py>(&self, py: Python<'py>, off: bool) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("ready", &[("off", switch(off))], &[]);
        self.run_out(py, || self.inner.op("ready", &args, || br::ready(&self.inner, off)))
    }

    /// Commit, push, set the description (if given) and mark ready, like `spruce finish`. `dry_run`: do none of
    /// it, return who would get what.
    #[pyo3(signature = (description=None, dry_run=false))]
    fn finish<'py>(&self, py: Python<'py>, description: Option<String>, dry_run: bool) -> PyResult<Bound<'py, PyAny>> {
        if dry_run {
            return self.run_out(py, || br::finish_preview(&self.inner, description));
        }
        let args = op_args("finish", &[("desc", description.clone())], &[]);
        self.run_out(py, || self.inner.op("finish", &args, || br::finish(&self.inner, description)))
    }

    /// Squash-merge a branch (default: the current one) into main, like `spruce merge`. `stack`: land the open
    /// branches it is stacked on first. A dry run only says whether it would land; there is none of a stack. What the
    /// merge policy refuses raises with kind `merge_policy`; `override_reason` lands it anyway and is kept in the record,
    /// but does not let path owners (`.spruce/owners`) past.
    #[pyo3(signature = (branch=None, dry_run=false, offline=false, stack=false, override_reason=None))]
    fn merge<'py>(
        &self,
        py: Python<'py>,
        branch: Option<String>,
        dry_run: bool,
        offline: bool,
        stack: bool,
        override_reason: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if stack && dry_run {
            return Err(PyValueError::new_err("give stack or dry_run, not both"));
        }
        let args = op_args(
            "merge",
            &[
                ("dry-run", switch(dry_run)),
                ("offline", switch(offline)),
                ("stack", switch(stack)),
                ("override", override_reason.clone()),
            ],
            branch.as_slice(),
        );
        let repo = &self.inner;
        let go = move || {
            let name = match branch {
                Some(b) => b,
                None => repo.require_branch()?,
            };
            if stack {
                mg::merge_stack_with(repo, name, override_reason)
            } else {
                mg::merge_in(repo, name, &mg::MergeOpts { dry_run, offline, override_reason, ..Default::default() })
            }
        };
        if dry_run { self.run_out(py, go) } else { self.run_out(py, || repo.op("merge", &args, go)) }
    }

    /// Record the result of a check, like `spruce check record`: `outcome` is "success" or "failure"; `task` defaults to
    /// the current one, `commit` to HEAD, `completed_at` to now. The last result of a name at a commit counts.
    #[pyo3(signature = (name, outcome, task=None, commit=None, completed_at=None, link=None, output=None))]
    #[allow(clippy::too_many_arguments)]
    fn record_check<'py>(
        &self,
        py: Python<'py>,
        name: String,
        outcome: &str,
        task: Option<String>,
        commit: Option<String>,
        completed_at: Option<String>,
        link: Option<String>,
        output: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let outcome = match outcome {
            "success" => Outcome::Success,
            "failure" => Outcome::Failure,
            _ => return Err(PyValueError::new_err("outcome is \"success\" or \"failure\"")),
        };
        let new = NewCheck { task, commit, completed_at, link, output, ..NewCheck::new(name, outcome) };
        let repo = &self.inner;
        self.run_out(py, || {
            repo.record_check(&new).map(|r| Out::new(r.human(), serde_json::json!({ "check": r.json() })))
        })
    }

    /// Every recorded result of a task, oldest first (no fetch).
    fn checks<'py>(&self, py: Python<'py>, task: &str) -> PyResult<Bound<'py, PyAny>> {
        let repo = &self.inner;
        call(py, || repo.checks(task).map(|all| all.iter().map(|c| c.json()).collect::<Vec<_>>()))
    }

    /// Close branches (default: the current one) without merging, like `spruce close`.
    #[pyo3(signature = (names=None, reason=None))]
    fn close<'py>(
        &self,
        py: Python<'py>,
        names: Option<Vec<String>>,
        reason: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let names = names.unwrap_or_default();
        let args = op_args("close", &[("reason", reason.clone())], &names);
        self.run_out(py, || self.inner.op("close", &args, || br::close(&self.inner, names, reason)))
    }

    /// Reopen a closed branch, like `spruce branch reopen`.
    fn reopen<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("branch reopen", &[], std::slice::from_ref(&name));
        self.run_out(py, || self.inner.op("reopen", &args, || br::reopen(&self.inner, name)))
    }

    /// Switch the worktree to a branch, or `detach` to look at main, like `spruce switch`.
    #[pyo3(signature = (name=None, detach=false))]
    fn switch<'py>(&self, py: Python<'py>, name: Option<String>, detach: bool) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("switch", &[("detach", switch(detach))], name.as_slice());
        self.run_out(py, || self.inner.op("switch", &args, || br::switch(&self.inner, name, detach)))
    }

    /// Like `spruce restore`: put `paths` back as they are in `source` (default: the branch head); or, with
    /// `step`, roll the working tree (or only `paths`, exactly) back to that journal step of `session` (recorded as
    /// a step, so it can be undone). `journal_source`: where the session is (`source` is a revision).
    #[pyo3(signature = (paths=None, source=None, step=None, session=None, journal_source=None))]
    fn restore<'py>(
        &self,
        py: Python<'py>,
        paths: Option<Vec<String>>,
        source: Option<String>,
        step: Option<u64>,
        session: Option<String>,
        journal_source: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let session = spruce_vcs_core::journal_store::qualify(journal_source, session.as_deref());
        let paths = paths.unwrap_or_default();
        if step.is_some() && source.is_some() {
            return Err(PyValueError::new_err("give source or step, not both"));
        }
        match step {
            Some(n) => self.run_out(py, || spruce_vcs_core::journal::restore_step(&self.inner, n, session, &paths)),
            None => self.run_out(py, || work::restore_paths(&self.inner, paths, source)),
        }
    }

    // ---------- marks: what `spruce mark ...` does, returning its `--json` document ----------

    /// Every mark: target, the target's title, how far behind main, paused; like `spruce mark list`.
    fn mark_list<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.run_out(py, || marks::list_cmd(&self.inner))
    }

    /// One mark and its events, newest first, like `spruce mark show`.
    fn mark_show<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        self.run_out(py, || marks::show_cmd(&self.inner, &name))
    }

    /// Create a mark at `at` (default: the head of main), which must be on main, like `spruce mark create`.
    /// `paths`: what the mark cares about.
    #[pyo3(signature = (name, at=None, paths=None))]
    fn mark_create<'py>(
        &self,
        py: Python<'py>,
        name: String,
        at: Option<String>,
        paths: Option<Vec<String>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let paths = paths.unwrap_or_default();
        let mut args = op_args("mark create", &[("at", at.clone())], std::slice::from_ref(&name));
        if !paths.is_empty() {
            args.push("--paths".into());
            args.extend(paths.iter().cloned());
        }
        self.run_out(py, || {
            self.inner.op("mark create", &args, || marks::create_cmd(&self.inner, &name, at.as_deref(), &paths))
        })
    }

    /// Move a mark forward to `commit` (default: the head of main), like `spruce mark move`.
    #[pyo3(signature = (name, commit=None))]
    fn mark_move<'py>(&self, py: Python<'py>, name: String, commit: Option<String>) -> PyResult<Bound<'py, PyAny>> {
        let pos: Vec<String> = std::iter::once(name.clone()).chain(commit.clone()).collect();
        let args = op_args("mark move", &[], &pos);
        self.run_out(py, || {
            self.inner.op("mark move", &args, || marks::move_cmd(&self.inner, &name, commit.as_deref()))
        })
    }

    /// Move a mark back to `commit`, a strict ancestor of its target, like `spruce mark rollback`.
    #[pyo3(signature = (name, commit, reason=None))]
    fn mark_rollback<'py>(
        &self,
        py: Python<'py>,
        name: String,
        commit: String,
        reason: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("mark rollback", &[("reason", reason.clone())], &[name.clone(), commit.clone()]);
        self.run_out(py, || {
            self.inner
                .op("mark rollback", &args, || marks::rollback_cmd(&self.inner, &name, &commit, reason.as_deref()))
        })
    }

    /// Keep a mark from moving forward until it is resumed, like `spruce mark pause`.
    #[pyo3(signature = (name, reason=None))]
    fn mark_pause<'py>(&self, py: Python<'py>, name: String, reason: Option<String>) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("mark pause", &[("reason", reason.clone())], std::slice::from_ref(&name));
        self.run_out(py, || {
            self.inner.op("mark pause", &args, || marks::pause_cmd(&self.inner, &name, reason.as_deref()))
        })
    }

    /// Let a paused mark move again, like `spruce mark resume`.
    fn mark_resume<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("mark resume", &[], std::slice::from_ref(&name));
        self.run_out(py, || self.inner.op("mark resume", &args, || marks::resume_cmd(&self.inner, &name)))
    }

    /// Add an entry to a mark's log at its current target, like `spruce mark log`.
    fn mark_log<'py>(&self, py: Python<'py>, name: String, text: String) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("mark log", &[], &[name.clone(), text.clone()]);
        self.run_out(py, || self.inner.op("mark log", &args, || marks::log_cmd(&self.inner, &name, &text)))
    }

    /// Delete a mark (both refs), like `spruce mark delete`.
    fn mark_delete<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        let args = op_args("mark delete", &[], std::slice::from_ref(&name));
        self.run_out(py, || self.inner.op("mark delete", &args, || marks::delete_cmd(&self.inner, &name)))
    }
}

#[pymodule(name = "spruce")]
fn spruce_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Repo>()?;
    m.add_function(wrap_pyfunction!(init, m)?)?;
    m.add("SpruceError", m.py().get_type::<SpruceError>())?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}

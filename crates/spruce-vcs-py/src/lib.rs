//! Python bindings for spruce-vcs-core: `import spruce`.
//!
//! Every method returns plain Python data (dicts, lists, strings, numbers), converted through JSON from the
//! library's serializable types; failures raise `spruce.SpruceError`. Git work runs with the GIL released.

use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyValueError};
use pyo3::prelude::*;
use serde::Serialize;
use spruce_vcs_core::prepare::Rule;
use spruce_vcs_core::{Adopt, ErrorKind, Identity, JournalPush, Options, Step};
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

/// A spruce repository: any directory inside one of its worktrees.
#[pyclass(frozen, module = "spruce")]
struct Repo {
    inner: spruce_vcs_core::Repo,
}

#[pymethods]
impl Repo {
    /// Open the repository containing `path`. `name` + `email` (+ `signing_key`) set the author of what spruce
    /// writes; otherwise git's `user.name` / `user.email`. `journal_push`: "none" | "metadata" | "all"; default:
    /// `journal.push` from `.spruce/config.toml`.
    #[new]
    #[pyo3(signature = (path, name=None, email=None, signing_key=None, journal_push=None))]
    fn new(
        py: Python<'_>,
        path: PathBuf,
        name: Option<String>,
        email: Option<String>,
        signing_key: Option<String>,
        journal_push: Option<&str>,
    ) -> PyResult<Self> {
        let identity = match (name, email) {
            (Some(name), Some(email)) => Some(Identity { name, email, signing_key }),
            (None, None) => None,
            _ => return Err(PyValueError::new_err("give both name and email, or neither")),
        };
        let journal_push = match journal_push {
            None => None,
            Some("none") => Some(JournalPush::None),
            Some("metadata") => Some(JournalPush::Metadata),
            Some("all") => Some(JournalPush::All),
            Some(other) => return Err(PyValueError::new_err(format!("journal_push: unknown policy {other:?}"))),
        };
        let opts = Options { identity, journal_push, ..Options::from_config() };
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

    fn __repr__(&self) -> String {
        format!("spruce.Repo({:?})", self.inner.root)
    }

    /// Every task branch's metadata.
    fn branches<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || Ok(self.inner.branch_list()?.into_iter().map(branch).collect::<Vec<_>>()))
    }

    /// One task branch's metadata.
    fn branch<'py>(&self, py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.branch(name).map(branch))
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
        call(py, || self.inner.branch_ready(name, head, description).map(branch))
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
        call(py, || self.inner.branch_merged(name, merged_as, merged_by).map(branch))
    }

    /// Track a branch another program made.
    #[pyo3(signature = (name, description, base=None, external_id=None, push=false))]
    fn branch_adopt<'py>(
        &self,
        py: Python<'py>,
        name: String,
        description: String,
        base: Option<String>,
        external_id: Option<String>,
        push: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.branch_adopt(Adopt { name, base, description, external_id, push }).map(branch))
    }

    /// Ids of all journal sessions.
    fn journal_sessions<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.journal_sessions())
    }

    /// A session's events, oldest first.
    fn journal<'py>(&self, py: Python<'py>, session: &str) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.journal(session))
    }

    /// Append a step to a session's journal; with `worktree`, snapshot its files (minus `exclude`). Returns the event.
    #[pyo3(signature = (session, kind, summary, data=None, agent=None, worktree=None, exclude=None, branch=None, time=None))]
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
    ) -> PyResult<Bound<'py, PyAny>> {
        let data = match from_py(py, data)? {
            serde_json::Value::Null => serde_json::json!({}),
            v => v,
        };
        let step =
            Step { session, kind, summary, agent, data, worktree, exclude: exclude.unwrap_or_default(), branch, time };
        call(py, || self.inner.journal_record(step))
    }

    /// What step `step` of a session changed: the snapshots and the patch.
    fn journal_diff<'py>(&self, py: Python<'py>, session: &str, step: u64) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.journal_diff(session, step))
    }

    /// Roll the working tree back to a step's snapshot (recorded as a step itself, so it can be undone).
    fn restore_step<'py>(&self, py: Python<'py>, session: &str, step: u64) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.restore_step(session, step))
    }

    /// Where line `line` of `path` came from: commit, task branch, the agent step and its prompt.
    #[pyo3(signature = (path, line, rev=None))]
    fn why<'py>(&self, py: Python<'py>, path: &str, line: usize, rev: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.why(path, line, rev))
    }

    /// First-parent commits of main, newest first, with who landed each.
    #[pyo3(signature = (limit=None))]
    fn log<'py>(&self, py: Python<'py>, limit: Option<usize>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.log(limit))
    }

    /// File locks of open branches: path, branch, owner, time, reason.
    fn locks<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.locks())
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
        call(py, || self.inner.branch_split(&name, &paths, new.as_deref(), &summary))
    }

    /// Revisions of a task: the heads it was marked ready at.
    fn branch_revisions<'py>(&self, py: Python<'py>, name: String) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.branch_revisions(&name))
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
        call(py, || self.inner.branch_interdiff(&name, from_.as_deref(), to.as_deref()))
    }

    /// The operation log, newest first: spruce operations of this clone that moved refs.
    #[pyo3(signature = (limit=None))]
    fn op_log<'py>(&self, py: Python<'py>, limit: Option<usize>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.op_log(limit))
    }

    /// Undo operation `n` (default: the newest one not undone yet).
    #[pyo3(signature = (n=None, force=false))]
    fn op_undo<'py>(&self, py: Python<'py>, n: Option<u64>, force: bool) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.op_undo(n, force))
    }

    /// Check the landings on main against branch metadata and `.spruce/people.toml`.
    fn verify<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || self.inner.verify())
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
        call(py, || Ok(self.inner.prepare_worktree(&path, rules.as_deref())))
    }

    /// Push journals as the push policy says; returns what happened.
    fn journal_push<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        call(py, || Ok(self.inner.journal_push()))
    }
}

#[pymodule(name = "spruce")]
fn spruce_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Repo>()?;
    m.add("SpruceError", m.py().get_type::<SpruceError>())?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}

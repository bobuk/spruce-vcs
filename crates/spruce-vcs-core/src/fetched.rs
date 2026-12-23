//! When this clone last fetched: commands that only show what is on the remote do not ask it again within
//! `git.fetch_fresh_secs`, and say in their JSON how old what they show is (`fetched_secs_ago`).
//!
//! `<common dir>/spruce/fetched.json` has the time a good fetch began, of everything ([`Repo::fetch`]) and of one
//! branch's record (`spruce status`), and the address it went to. Two fetches ending together may lose one of the
//! times: then the next command fetches.

use crate::repo::Repo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Fetched {
    url: String,
    /// Milliseconds since the epoch; 0: never.
    all: u64,
    branch: String,
    branch_at: u64,
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn url(repo: &Repo) -> String {
    let url = repo.git.config_get(&format!("remote.{}.url", repo.remote)).unwrap_or_default();
    // not the address itself, which may carry a password
    crate::revisions::desc_hash(&format!("{} {url}", repo.remote))
}

fn path(repo: &Repo) -> std::path::PathBuf {
    repo.common_dir.join("spruce").join("fetched.json")
}

fn read(repo: &Repo) -> Fetched {
    let kept = std::fs::read(path(repo)).ok().and_then(|b| serde_json::from_slice::<Fetched>(&b).ok());
    let url = url(repo);
    kept.filter(|f| f.url == url).unwrap_or(Fetched { url, ..Fetched::default() })
}

/// A fetch that began at `since` succeeded: of everything, or of the record of `branch`.
pub(crate) fn note(repo: &Repo, branch: Option<&str>, since: u64) {
    // (with local records only code is fetched)
    if repo.local_records() || !repo.has_remote() {
        return;
    }
    let mut f = read(repo);
    match branch {
        None => f.all = since,
        Some(b) => (f.branch, f.branch_at) = (b.into(), since),
    }
    let p = path(repo);
    let _ = serde_json::to_vec(&f).map(|b| crate::journal::write_atomic(&p, &b));
}

/// What was fetched may be out of date by something this clone did itself: the next command that shows the remote asks it.
pub(crate) fn forget(repo: &Repo) {
    let f = Fetched { url: url(repo), ..Fetched::default() };
    let _ = serde_json::to_vec(&f).map(|b| crate::journal::write_atomic(&path(repo), &b));
}

/// Milliseconds since the last good fetch of everything or, with `branch`, of its record. `None`: there was none, or
/// the clock was set back.
fn age(repo: &Repo, branch: Option<&str>) -> Option<u64> {
    if repo.local_records() || !repo.has_remote() {
        return None;
    }
    let f = read(repo);
    let of_branch = if branch == Some(f.branch.as_str()) { f.branch_at } else { 0 };
    Some(f.all.max(of_branch)).filter(|t| *t > 0).and_then(|t| now_ms().checked_sub(t))
}

pub(crate) fn is_fresh(repo: &Repo, branch: Option<&str>) -> bool {
    age(repo, branch).is_some_and(|a| a < repo.config.git.fetch_fresh_secs.saturating_mul(1000))
}

/// `fetched_secs_ago` of a command's JSON.
pub(crate) fn secs_ago(repo: &Repo, branch: Option<&str>) -> Value {
    json!(age(repo, branch).map(|a| a / 1000))
}

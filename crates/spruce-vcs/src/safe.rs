//! `--safe`, `SPRUCE_SAFE` and `spruce safe check`: the CLI's side of safe mode (the rules are in the core's
//! `safe.rs`).

use clap::Subcommand;
use serde_json::{Value, json};
use spruce_vcs_core::error::{Error, Result};
use spruce_vcs_core::output::Out;
use spruce_vcs_core::{Repo, safe};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Subcommand)]
pub enum SafeCmd {
    /// Look for secrets, unknown binary files and oversized files in what a commit or a snapshot would take now.
    /// Works with safe mode off; changes nothing. Exit 1: found something; 8: something could not be inspected
    Check {
        /// Instead: everything HEAD, the branches, the tags, the remote-tracking refs and spruce's own refs reach
        #[arg(long)]
        history: bool,
    },
}

/// `--safe` or `SPRUCE_SAFE`: every repository this process opens is in safe mode.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Some repository this process opened is in safe mode, or a refusal was seen: nothing printed may hold a secret.
static ON: AtomicBool = AtomicBool::new(false);

/// The process was started in safe mode.
pub fn from_env() {
    if std::env::var(safe::ENV).is_ok_and(|v| safe::truthy(&v)) {
        ASKED.store(true, Relaxed);
        ON.store(true, Relaxed);
    }
}

/// `--safe`. Processes started from here (agents, hooks, commands, spruce in the background) follow.
pub fn ask() {
    ASKED.store(true, Relaxed);
    ON.store(true, Relaxed);
    // SAFETY: called at the start of `main`, before any other thread exists
    unsafe { std::env::set_var(safe::ENV, "1") };
}

/// A process started from here found a repository in safe mode.
pub fn turn_on() {
    ON.store(true, Relaxed);
}

pub fn asked() -> bool {
    ASKED.load(Relaxed)
}

pub fn on() -> bool {
    ON.load(Relaxed)
}

/// What opening a repository gave.
pub fn seen(repo: Result<Repo>) -> Result<Repo> {
    match &repo {
        Ok(r) if r.is_safe() => ON.store(true, Relaxed),
        Err(e) if is_policy(e) => ON.store(true, Relaxed),
        _ => {}
    }
    repo
}

/// The config that says whether safe mode is on, or what it forbids, cannot be read.
pub fn is_policy(e: &Error) -> bool {
    e.slug == "bad_safe_policy" || (e.slug == "config" && (asked() || !e.data["safe_policy"].is_null()))
}

/// A process started for `repo` is in safe mode when `repo` is, whatever the config where it runs says.
pub fn pass_on(repo: &Repo, c: &mut std::process::Command) {
    if repo.is_safe() {
        c.env(safe::ENV, "1");
    }
}

/// `text` as it may be shown.
pub fn shown(text: &str) -> String {
    if on() { safe::scrub(text) } else { text.to_string() }
}

/// A line for the person, on stderr.
pub fn say(text: &str) {
    eprintln!("spruce: {}", shown(text));
}

/// An error as it may be shown.
pub fn shown_error(e: Error) -> Error {
    if on() || safe::is_refusal(&e) { safe::scrub_error(e) } else { e }
}

pub fn shown_out(mut out: Out) -> Out {
    if on() {
        out.human = safe::scrub(&out.human);
        out.data = safe::scrub_json(&out.data);
        out.next = out.next.iter().map(|n| safe::scrub(n)).collect();
    }
    out
}

/// `spruce safe check`. Whatever keeps it from looking is a failed inspection, never clean.
pub fn cmd(repo: Result<Repo>, cmd: &SafeCmd) -> Result<Out> {
    ON.store(true, Relaxed);
    let SafeCmd::Check { history } = cmd;
    repo.and_then(|r| r.safe_check(*history)).and_then(|a| a.out()).map_err(|e| {
        if e.data.get("safe").is_some() {
            return e;
        }
        let mut e = safe::scrub_error(e);
        let failure = json!({ "what": e.slug, "reason": e.message });
        let safe = json!({
            "status": "inspection_failed", "history": history, "findings": [], "failures": [failure],
            "source_exemptions": [],
        });
        match &mut e.data {
            Value::Object(o) => {
                o.insert("safe".into(), safe);
            }
            d => *d = json!({ "safe": safe }),
        }
        e
    })
}

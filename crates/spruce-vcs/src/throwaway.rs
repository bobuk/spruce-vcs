//! `spruce run [--rev R] [--take R:PATH]... [--keep] -- CMD ARGS`: CMD in a throwaway worktree (decision d-0016).
//! The worktree itself is `spruce_vcs_core::ops::throwaway`; here the command runs with the terminal passed
//! through, signals go to it, and the worktree is removed when it ends.

use crate::{color, print};
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
use signal_hook::iterator::SignalsInfo;
use signal_hook::iterator::exfiltrator::WithOrigin;
use spruce_vcs_core::ops::throwaway::{self, Ran, Throwaway};
use spruce_vcs_core::{Out, Repo, journal_store};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
use std::time::Instant;

pub struct Args {
    pub rev: Option<String>,
    pub takes: Vec<String>,
    pub keep: bool,
    pub command: Vec<String>,
}

/// The exit code when the command cannot start.
const CANNOT_START: i32 = 127;

/// Signals to spruce go to the command: SIGTERM and SIGHUP always, SIGINT and SIGQUIT when a process sent them
/// (from the terminal they reach the command by themselves: it is in spruce's process group). spruce itself waits
/// for the command and cleans up; `got` is the first signal seen.
struct Relay {
    child: Arc<AtomicI32>,
    got: Arc<AtomicI32>,
}

impl Relay {
    fn start() -> std::io::Result<Relay> {
        let child = Arc::new(AtomicI32::new(0));
        let got = Arc::new(AtomicI32::new(0));
        let mut signals = SignalsInfo::<WithOrigin>::new([SIGINT, SIGTERM, SIGHUP, SIGQUIT])?;
        let (c, g) = (child.clone(), got.clone());
        std::thread::spawn(move || {
            for o in signals.forever() {
                let _ = g.compare_exchange(0, o.signal, SeqCst, SeqCst);
                let from_tty = matches!(o.signal, SIGINT | SIGQUIT) && o.process.is_none();
                let pid = c.load(SeqCst);
                if pid > 0 && !from_tty {
                    // SAFETY: kill(2) with a pid of our own child that we have not waited for yet
                    unsafe { libc::kill(pid, o.signal) };
                }
            }
        });
        Ok(Relay { child, got })
    }

    fn got(&self) -> i32 {
        self.got.load(SeqCst)
    }
}

/// Run it; returns the exit code for the process.
pub fn main(repo: &Repo, a: Args, json: bool, when: color::When) -> i32 {
    let started = Instant::now();
    let relay = match Relay::start() {
        Ok(r) => r,
        Err(e) => return fail(&e.into(), json, when),
    };
    let t = match throwaway::create(repo, a.rev.as_deref(), &a.takes) {
        Ok(t) => t,
        Err(e) => return fail(&e, json, when),
    };
    for s in t.prepared.steps.iter().filter(|s| !s.ok) {
        crate::safe::say(&format!(
            "prepare: {} {} failed{}",
            s.rule,
            s.action,
            s.note.as_deref().map(|n| format!(": {n}")).unwrap_or_default()
        ));
    }
    let exit = if relay.got() != 0 { 128 + relay.got() } else { run_command(repo, &t, &a.command, &relay) };
    let ran = Ran { command: &a.command, exit, seconds: started.elapsed().as_secs_f64(), kept: a.keep };
    match finish(repo, &t, &ran, json, when) {
        // the command did what it did; that the journal refused it must not pass for success
        Err(e) => {
            let code = fail(&e, json, when);
            if exit == 0 { code } else { exit }
        }
        Ok(()) => exit,
    }
}

/// Start the command in the worktree and wait for it: its exit code, 128 + the signal that ended it, or 127 when
/// it cannot start.
fn run_command(repo: &Repo, t: &Throwaway, command: &[String], relay: &Relay) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    let Some((program, args)) = command.split_first() else { return CANNOT_START };
    let mut c = std::process::Command::new(program);
    crate::safe::pass_on(repo, &mut c);
    let mut child = match c.args(args).current_dir(&t.workdir).spawn() {
        Ok(c) => c,
        Err(e) => {
            crate::safe::say(&format!("cannot run {program}: {e}"));
            return CANNOT_START;
        }
    };
    relay.child.store(child.id() as i32, SeqCst);
    // a signal that came while the command was starting
    if relay.got() != 0 {
        // SAFETY: as in the relay: our own child, not waited for yet
        unsafe { libc::kill(child.id() as i32, relay.got()) };
    }
    let status = child.wait();
    relay.child.store(0, SeqCst);
    match status {
        Ok(s) => s.code().or_else(|| s.signal().map(|n| 128 + n)).unwrap_or(1),
        Err(e) => {
            crate::safe::say(&format!("waiting for {program}: {e}"));
            1
        }
    }
}

/// Remove the worktree (or unlock it with `--keep`), record the run, print the result. An error: safe mode refused the
/// record.
fn finish(repo: &Repo, t: &Throwaway, ran: &Ran, json: bool, when: color::When) -> spruce_vcs_core::Result<()> {
    let cleaned = if ran.kept { throwaway::keep(repo, &t.dir) } else { throwaway::remove(repo, &t.dir) };
    if let Err(e) = cleaned {
        crate::safe::say(&format!("warning: {}: {}", t.dir.display(), e.message));
    }
    let recorded = throwaway::record(repo, std::env::var("SPRUCE_SESSION").ok(), t, ran);
    if let Err(e) = &recorded {
        if repo.is_safe() {
            return Err(e.clone());
        }
        crate::safe::say(&format!("warning: the journal did not take the run: {}", e.message));
    }
    if json {
        let mut data = throwaway::to_json(t, ran);
        data["journal"] = match &recorded {
            Ok(e) => serde_json::json!({ "source": journal_store::active_id(repo), "session": e.session, "step": e.seq,
                                         "error": null }),
            Err(e) => serde_json::json!({ "source": null, "session": null, "step": null, "error": e.message }),
        };
        let out = crate::safe::shown_out(Out::new(String::new(), data));
        println!("{}", spruce_vcs_core::output::ok_json(&out));
    } else if ran.kept {
        print::print_ok(&Out::new(t.dir.display().to_string(), serde_json::Value::Null), false, when);
    }
    Ok(())
}

fn fail(e: &spruce_vcs_core::Error, json: bool, when: color::When) -> i32 {
    print::print_err(e, json, when);
    e.code()
}

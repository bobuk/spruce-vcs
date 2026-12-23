//! What spruce cleans up by itself (d-0017): worktrees and journals of finished tasks. `status`, `start`, `commit` and
//! `serve` hand each to a detached `spruce ... prune --auto` at most once an hour. The check is a look at the
//! configuration and a stat-sized file in the common git dir (`worktree_gc::due`, `journal_gc::due`); removing a
//! worktree with its build caches, reading journals or asking a server can take long, so it never runs in the command
//! itself: the child has its own process group and no terminal, the command does not wait for it, and nothing it does
//! can fail the command.

use spruce_vcs_core::Repo;
use spruce_vcs_core::journal_gc;
use spruce_vcs_core::ops::worktree_gc;
use std::process::{Command, Stdio};

/// The arguments of the background prune of journals.
const JOURNALS: [&str; 3] = ["journal", "prune", "--auto"];

/// Start the background prunes that are due.
pub fn kick(repo: &Repo) {
    let now = chrono::Utc::now().timestamp();
    if worktree_gc::due(repo, now) {
        worktree_gc::claim(repo, now);
        launch(repo, &["worktree", "prune", "--auto"]);
    }
    // (many worktrees may ask at once: one of them gets the hour)
    if journal_gc::due(repo, now) && journal_gc::claim(repo, now) {
        launch(repo, &JOURNALS);
    }
}

fn launch(repo: &Repo, args: &[&str]) {
    let Ok(exe) = std::env::current_exe() else { return };
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(exe);
    crate::safe::pass_on(repo, &mut c);
    let child = c
        .args(args)
        // the worktree the command ran in: prune keeps the current directory
        .current_dir(&repo.root)
        // a hook's git environment would point the child at another index or work tree
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        // nobody is there to be asked for a password
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .env("SSH_ASKPASS", "true")
        .env("SSH_ASKPASS_REQUIRE", "force")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    // reaped where the command lives on (`serve`); a short command exits first and init reaps it
    if let Ok(mut c) = child {
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
}

/// First thing in `main`: tests hold the background prune here, before it looks at anything.
pub fn at_start() {
    if cfg!(debug_assertions) && std::env::args().skip(1).take(JOURNALS.len()).eq(JOURNALS) {
        journal_gc::started();
    }
}

/// For `serve`: look every ten minutes (`kick` still runs each prune at most once an hour).
pub fn every_while_serving(root: std::path::PathBuf) {
    std::thread::spawn(move || {
        loop {
            if let Ok(repo) = crate::open_at(&root) {
                kick(&repo);
            }
            std::thread::sleep(std::time::Duration::from_secs(600));
        }
    });
}

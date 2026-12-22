//! The background prune of finished worktrees (d-0017): `status`, `start`, `commit` and `serve` hand it to a
//! detached `spruce worktree prune --auto` at most once an hour. The check is a stat-sized look at the common git
//! dir (`worktree_gc::due`); removing a worktree with its build caches can take long, so it never runs in the
//! command itself: the child has its own process group and no terminal, the command does not wait for it, and
//! nothing it does can fail the command.

use spruce_vcs_core::Repo;
use spruce_vcs_core::ops::worktree_gc;
use std::process::{Command, Stdio};

/// Start the background prune when it is due.
pub fn kick(repo: &Repo) {
    let now = chrono::Utc::now().timestamp();
    if !worktree_gc::due(repo, now) {
        return;
    }
    worktree_gc::claim(repo, now);
    let Ok(exe) = std::env::current_exe() else { return };
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(exe);
    crate::safe::pass_on(repo, &mut c);
    let child = c
        .args(["worktree", "prune", "--auto"])
        // the worktree the command ran in: prune keeps the current directory
        .current_dir(&repo.root)
        // a hook's git environment would point the child at another index or work tree
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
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

/// For `serve`: look every ten minutes (`kick` still runs the prune at most once an hour).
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

spruce run: a command in a throwaway worktree (d-0016)

What:
- `spruce run [--rev R] [--take R:PATH]... [--keep] [--json] -- CMD ARGS` (the name `run` was free at the top
  level; `spruce agent run` stays as it is). A detached worktree at R (default HEAD: committed work only) is made
  next to the others (`worktree.dir`) with a `run-<sha>-<rand>` name and locked with
  `git worktree lock --reason "spruce run (pid N)"`. Each --take restores PATH (file or folder, from the root) from
  R2 (`git restore --source --staged --worktree`; R2 may be a task, `main`, any revision); revisions are resolved
  before anything is made. Then the existing `Repo::prepare_worktree(dir, None)` (so the path-class change of
  d-0015 applies), CMD runs without a shell in the matching subdirectory, stdio inherited.
- Signals (signal-hook with origin info): SIGTERM/SIGHUP are forwarded to CMD; SIGINT/SIGQUIT only when a process
  sent them (from the terminal they reach CMD directly). spruce waits for CMD, then removes the worktree
  (`worktree remove -f -f`, else rm -rf + `worktree prune`). --keep unlocks it and prints its path.
- Exit code = CMD's, 128+N for signal N, 127 when it cannot start. --json: one line after CMD's output
  {rev, rev_name, takes, dir, exit, seconds, kept, command}. The journal gets one `run` event with the same data
  (session SPRUCE_SESSION, else the current task's, else `spruce-run`).
- `spruce worktree prune` keeps a locked run worktree while its pid lives and removes it once the process is gone
  (SIGKILL, crash). Because the worktree is locked, other removers (d-0017 auto-prune) cannot remove it by mistake.
- Library: new module `ops::throwaway`; `ops::worktree::prune` calls it (2 lines). No public item changed.
  CLI: `src/throwaway.rs`, new deps signal-hook 0.3 (extended-siginfo) and libc.
- Docs: README row (+ prune note), SPEC.md section 6c (Russian), docs/json.md section, CHANGELOG, one line in
  the agent skill.

Checked:
- New tests `crates/spruce-vcs/tests/run_throwaway.rs` (5): exit code passthrough, dirty change not visible,
  subdirectory, 127, journal event; --rev main with --take from a task (file and folder, removal of what R2
  lacks), bad rev/take errors leave nothing; --keep (unlocked, path printed); --json shape; SIGTERM to spruce is
  forwarded to CMD (exit 143) and the worktree is gone, prune keeps it while running; SIGKILL of spruce leaves
  it and prune removes it. No sleeps for timing (the tests wait on a ready file).
- cargo fmt --all; cargo clippy --workspace --all-targets -D warnings: clean.
- cargo test -p spruce-vcs-core -p spruce-vcs: all pass (macOS). Not run on Linux.

Left:
- SIGINT from a terminal (no sender pid) is not tested automatically; it relies on the shared process group.
- A worktree kept with --keep at a task head is not pruned automatically (like any detached worktree off main).
- Liveness check is `kill -0 <pid>`: a reused pid keeps a dead run's worktree until the next prune.
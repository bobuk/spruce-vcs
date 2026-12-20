spruce run: a command in a throwaway worktree (d-0016); d-0017's prune uses d-0015's cache class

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
- `spruce worktree prune` and the background `prune --auto` (d-0017, merged from main) look at locked run
  worktrees first (`throwaway::prune`, called from `worktree_gc::prune`): pid alive -> kept with
  `kind: "running"`; pid gone (SIGKILL, crash) -> removed at once, at any age (`--auto` logs a line in
  worktree-prune.log). The d-0017 rules skip those paths. A --keep worktree has no `made-for` marker, so d-0017
  takes it as `not_spruce` and leaves it until `spruce worktree remove`.
- Library: new module `ops::throwaway`; `ops::worktree_gc::prune` calls it (a few lines, plus a `log_line`
  helper). No public item changed.
  CLI: `src/throwaway.rs`, new deps signal-hook 0.3 (extended-siginfo) and libc.
- Extra (asked by the coordinator after d-0015 and d-0017 landed): `ops::worktree_gc::cache_paths` (a fixed
  target/node_modules + worktree.copy list) is replaced by `cache_rules(repo) -> paths::PathRules`
  (`PathRules::lenient`), and `touched_after(dir, since, &PathRules)` skips paths whose first matching rule has
  class `cache` (so `[paths] rules`, `worktree.copy` and the built-in cache rules all count; a project's
  `source target/` makes target count again). Unit test `cache_class_from_the_config`; the existing walk test
  uses PathRules. README, SPEC 6c and the d-0017 CHANGELOG line say "paths of class cache".
- Docs: README row (+ prune note with `running`), SPEC.md section 6d (Russian; 6c is d-0017's), docs/json.md section, CHANGELOG, one line in
  the agent skill.

Checked:
- New tests `crates/spruce-vcs/tests/run_throwaway.rs` (5): exit code passthrough, dirty change not visible,
  subdirectory, 127, journal event; --rev main with --take from a task (file and folder, removal of what R2
  lacks), bad rev/take errors leave nothing; --keep (unlocked, path printed); --json shape; SIGTERM to spruce is
  forwarded to CMD (exit 143) and the worktree is gone, prune and prune --auto keep it while running
  (kind running); SIGKILL of spruce leaves it, prune --dry-run lists it and prune --auto removes it. No sleeps for timing (the tests wait on a ready file).
- cargo fmt --all; cargo clippy --workspace --all-targets -D warnings: clean.
- After merging main with d-0017 and d-0015 (conflicts in CHANGELOG, README, SPEC, worktree.rs resolved keeping
  both; SPEC sections: 6c d-0017, 6d this, 6e d-0015):
  cargo test -p spruce-vcs-core -p spruce-vcs: all pass (macOS). Not run on Linux.

Left:
- SIGINT from a terminal (no sender pid) is not tested automatically; it relies on the shared process group.
- A worktree kept with --keep at a task head is not pruned automatically (like any detached worktree off main).
- Only class `cache` is skipped by the touched check (as asked); `hidden` paths such as .DS_Store or
  __pycache__ still count as a change and keep a worktree.
- Liveness check is `kill -0 <pid>`: a reused pid keeps a dead run's worktree until the next prune.
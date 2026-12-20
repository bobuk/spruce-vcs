Worktrees of finished tasks go away by themselves (d-0017)

## What

- `worktree.prune_after` (default `"24h"`, `"0"` off). A worktree spruce made is removed when its task was merged or
  closed at least that long ago, `git status` in it is clean (run with `GIT_OPTIONAL_LOCKS=0`), its HEAD has no
  commit that is neither on a remote, main nor the task's record, and no file outside the cache paths (`target`,
  `node_modules` at any depth, the `worktree.copy` list: one function `worktree_gc::cache_paths`, for d-0015 to
  replace) changed after the task ended. The end is the last meta commit's time, or a later HEAD move of the
  worktree (the detach `spruce merge` does from inside). The local branch goes with it when it is at or behind the
  task's last head; the task record and journal stay.
- Only spruce's own worktrees: `start --worktree` / `worktree add` / `agent run` now write the task name to
  `<worktree git dir>/spruce/made-for`; older ones count when their path matches `worktree.dir`. Others (CM's) and
  the main worktree are never touched, by the manual `worktree prune` either. Also kept: the current directory, a
  locked worktree.
- `spruce status`, `start`, `commit` and `spruce serve` (every 10 minutes) look at most once an hour: the stamp
  `<common git dir>/spruce/worktree-prune`. The check reads the config, lists `<git dir>/worktrees` and reads the
  stamp (no git process; no linked worktrees: nothing). When due, the command writes the stamp and spawns a
  detached `spruce worktree prune --auto` (own process group, null stdio, hook GIT_* variables removed) and does not
  wait: removing a big target/ can take long, so the command is never slower and can never fail because of it.
  The child does no fetch, runs one at a time (`worktree-prune.lock`), records only the branches it deletes in the
  operation log (a full scan would take in the foreground command's changes), and logs each removal in
  `<common git dir>/spruce/worktree-prune.log`.
- `spruce worktree prune` uses the same rules without the age; `--dry-run` lists what would go (and when it would go
  by itself) and why each other worktree stays (`kept[].kind`: not_spruce, current, locked, open, no_task, fresh,
  dirty, unsaved, touched, missing). JSON only gained fields and entries.
- `spruce worktree remove NAME --if-touched TIME` (RFC 3339 or unix seconds) refuses with exit 4 `touched`;
  `--if-head SHA` with exit 4 `head_moved`. Both hold with `--force`.
- Core: new module `ops::worktree_gc`; `worktree::prune(repo, dry_run)` keeps its signature and delegates.
  `config::Worktree`, `Options`, `Identity`, `Adopt` did not change (the key is read on its own). README (config
  row, commands, worktree section), SPEC.md §6c, CHANGELOG under Unreleased.

## Checked

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test -p spruce-vcs-core -p spruce-vcs`: all passed, none failed. New tests: `tests/worktree_prune.rs` (old
  merged, closed and merged-from-inside worktrees go, journal/record stays, local branch goes; keep reasons dirty,
  unsaved, touched, open, not spruce's, current dir, too fresh; dry-run human output; the once-an-hour stamp and
  `prune_after = "0"`; `--if-touched` / `--if-head` refusals and the passing case) with time through a hidden
  `--now`, no sleeps; unit tests in `worktree_gc` (stamp rule, time parsing, the walk, reflog time).
- By hand: a merged worktree with `prune_after = "1s"`; `spruce status` took 40 ms and the background child
  removed the worktree and wrote the log line.

## Left

- Cache paths are the fixed list plus `worktree.copy` until d-0015's path classes land; switch `cache_paths`.
- The temporary `run-` worktrees of d-0016 get the marker only if they are made through `start_with`; that task
  should decide whether they go through this prune or remove themselves.
- Not run here: the whole workspace suite and Linux (runs later).
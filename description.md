restore --step N -- PATH: roll back only some paths

What:
- `spruce restore --step N [PATHS...]` (paths relative to the current directory): only those paths go back to the
  step's snapshot, exactly — files under them that the snapshot lacks are removed, ignored files stay, everything
  else is untouched. Without paths it is the whole tree, as before. For programs that keep several independent
  things in one tree (one model or package per folder) and roll back one of them.
- The undo step recorded first carries the paths (`data.paths`), and the output gains `paths` (root-relative;
  empty = whole tree). Paths outside the worktree are refused (`outside_worktree`); `--source` together with
  `--step` is a usage error instead of `--source` being silently ignored.
- Library: `Repo::restore_step_paths(session, step, paths)`; `Restored.paths`. Python: `restore_step(..., paths=)`
  and `restore(step=, paths=)`.
- README and SPEC updated.

Checked:
- cargo fmt, clippy --workspace --all-targets -D warnings clean; cargo test --workspace: 137 passed, 0 failed
  (new: restore_step_only_some_paths — one folder back from a subdirectory, its new file removed, its ignored
  output and the other folder kept, the undo step restores it, the usage errors).
- crates/spruce-vcs-py/run-tests.sh: 12 passed (new: test_restore_step_paths).

Left: nothing.
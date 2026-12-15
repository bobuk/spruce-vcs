Python bindings: the task workflow commands

What:
- `spruce.init(path, remote=, create_remote=, local_main=, name=, email=)` and, on `Repo`, the commands of the task
  workflow: `start` (`on`, `from_step`, `session`, `worktree`, `dir`), `commit`, `push`, `pull`, `resolve`, `status`,
  `desc`, `ready`, `finish`, `merge` (`dry_run`, `offline`, `stack`), `close`, `reopen`, `switch`, `restore`
  (`paths` + `source`, or `step` + `session`). A program can now run the whole workflow without the binary (the
  first user: Xique, a CAD app that keeps one spruce repository per model, replacing Oak).
- Each returns the same document as the command's `--json` (`ok`, its fields, `recommended_next_commands`), and the
  commands that move refs go into the operation log like the CLI's, with the equivalent command line as `args`.
- `Repo(..., agent=)`: who the journal events a command records itself are attributed to.
- Core fix: `restore --step` wrote its undo event as `user` regardless of `Options.agent`, which is documented to
  cover restore and undo (undo already used it).
- `init` from Python does not configure the lock-file merge driver: it runs the `spruce` binary
  (`spruce merge-driver install` does it).
- Stub (`spruce.pyi`) and the bindings' README updated.

Checked:
- cargo fmt, clippy --workspace --all-targets -D warnings clean; cargo test --workspace: all passed, 0 failed.
- crates/spruce-vcs-py/run-tests.sh: 10 passed (4 new: a full task lifecycle on a local-main repository made from
  Python, switch + pull with a committed conflict + resolve, restore by source and by journal step with the agent
  name, close/reopen, argument and usage errors; the op log shows the commands with their arguments).

Left: wheels on PyPI (a separate task); `keep` for journal sessions and `restore --step N -- PATH` (separate tasks).
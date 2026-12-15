# Changelog

## 0.2.0

**Python bindings on PyPI.** `pip install spruce-vcs`: abi3 wheels (Python 3.9+) for manylinux x86_64/aarch64 and
macOS arm64/x86_64, built and published by the release workflow, and attached to the GitHub release.

**The task workflow from Python.** `spruce.init` and `Repo.start`, `commit`, `push`, `pull` (with `continue_` /
`abort`), `resolve`, `status`, `desc`, `ready`, `finish`, `merge`, `close`, `reopen`, `switch` and `restore`. They
return the same documents as `--json` and are recorded in the operation log, so `spruce op undo` works on them.
`Repo(..., agent=)` names the agent in the journal steps they record.

**Kept journal sessions.** `spruce journal record --keep` (`journal_record(keep=True)`) marks a session that
`journal prune` must never remove; `journal`, `sessions` and `serve` show the mark.

**Restore a step for some paths.** `spruce restore --step N -- PATH…` (`restore_step(session, step, paths=)`) puts
back only the named paths as they were at step N, exactly (files under them that the step did not have are removed),
and records an undo step like a full restore. `--source` with `--step` is now a usage error.

## 0.1.0

The first public release.

**Tasks as branches.** `spruce start` / `checkpoint` / `finish` / `merge`: a branch per task, checkpoints without
messages, a description written once, a human squash-merge into `main` (one commit per task, the description is its
message). Stacked tasks (`start --on`, restack after the parent lands), task revisions and interdiff, splitting a task
in two by paths, starting a task from a journal step, an operation log with undo, file locks for unmergeable files.

**The agent journal.** Hooks for Claude Code, Codex CLI, Gemini CLI and Cursor record every prompt, tool call, reply
and a snapshot of the working tree into `refs/spruce/journal/*`. `spruce journal`, `search`, `why FILE:LINE` (which
task, step and prompt wrote a line), `restore --step`, undo of a single step, tokens and estimated cost per task and
session, redaction of secrets, pruning and metadata-only push.

**Parallel agents.** `spruce agent run` gives each task its own worktree, with build caches cloned copy-on-write and
dependencies prepared per language; detached agents.

**Fewer conflicts between agents.**
- A structural merge driver for JavaScript/JSX, TypeScript/TSX, Python, Rust, Go, Lua, Ruby, JSON and TOML: merged
  declaration by declaration; order-free lists element by element; a declaration's signature and body separately;
  changes follow a declaration renamed or moved on the other side; markers name the declaration and carry the base;
  results that do not parse or keep a line a wrong number of times are refused.
- Lock files merged by regenerating them (`spruce merge-driver lock`).
- An agent is warned as soon as its edit would conflict with another open task, and `main` is pulled into its task
  at the end of each turn when that merges cleanly.
- Conflicts as state: a conflicted pull is a checkpoint, resolved later; `spruce conflict explain` shows both sides
  with their task, description and the prompt that wrote them.

**Viewer.** `spruce serve`: branches, diffs, descriptions, the journal and worktrees, review with actions, search,
light and dark themes, a read-only mode.

**For programs.** `--json` on every command with fixed exit codes and `recommended_next_commands`; the `spruce-vcs-core`
library (Rust) and Python bindings; adopting branches and recording landings made by other programs; `spruce verify`
and `spruce log`.

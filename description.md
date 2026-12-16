Fast session history read with changed paths, no git on repeat (journal_history)

Why: CM's `history list` / `history tools` on spruce take 448 ms (oranges) and 2392 ms (Mac) on a Task with 150 steps, against 0.2-0.4 ms on jj. Each call opens a Repo (rev-parse, config -l), runs for-each-ref, and runs one `git diff --name-only` per step. This Ticket gives spruce-vcs-core a call CM can use instead. CM itself is not changed here.

What to build, in a new public module `spruce_vcs_core::journal_history` (registered in `lib.rs`):
- A reader opened from a clone path WITHOUT `Repo::open` and without reading git config. It finds the git dir and common dir from files (`.git` dir, gitfile `gitdir:`, `commondir`).
- Sessions by prefix (e.g. `<ticket>-run-`): from loose refs plus `packed-refs` under `refs/spruce/journal/` and the metadata prefix (`journal_sync::META_PREFIX`). Full vs metadata copy is picked by the same rule as `journal::events` / `all_events_where` (the metadata copy wins only when its seq is ahead).
- Steps of a session: each `Event` together with the paths its snapshot changed. The rule is the same as `journal::step_diff`: compare with the previous snapshot in the session, else with `<snap>^`. The first snapshot of the repository has no paths, and a step without a snapshot has no paths. Paths come from `--no-renames` (a rename lists the old and the new path), so `diff.renames` in the user's config does not change them. All pairs of one call go to ONE git process (`git diff-tree -r --name-only --no-renames --stdin`).
- Memory: results are kept in process memory keyed by the journal ref's tip event blob, like `journal::events_cache`, and bounded the same way (cleared past 512 journals). A grown journal computes only its new steps. A rewritten journal (seq gap or overlap) is read again.
- Tip events are read from loose objects (reuse `git::Files` / `fast_rev`). When the files do not answer (packed objects after `git gc`, another object format, `GIT_DIR` set in env), the reader asks git and returns the same result.
- Do not change the journal format, `Repo::journal`, `journal_diff`, `step_diff`, the CLI or the Python bindings. Do not add fields to `Options`, `Identity` or `Adopt`, and do not rename or remove public items.
- `CHANGELOG.md`, under the existing `## Unreleased`: a note for CM that names `journal_history` and says what CM changes in `crates/cm-api/src/history_spruce.rs`: `rows`/`session_groups` take the paths from the new call instead of `changed()`, `ticket_sessions` uses it instead of `for-each-ref`, and there is no `Spruce::open` per call.

Criteria (all in the new test `crates/spruce-vcs-core/tests/journal_history_cost.rs`; count processes with `GIT_TRACE2_EVENT` as `journal_turn_cost.rs` does; run under `GIT_CONFIG_GLOBAL=/dev/null`):
- Same paths as git: a session of 150 steps (prompt, tool with a snapshot, turn, a step without a snapshot, restore, one step with a file rename) gives, for every step, exactly the paths of `git diff --name-only --no-renames <previous snapshot> <snapshot>` (the first snapshot is compared with `<snap>^`). The result is the same after `git gc`.
- First call: at most 5 git processes for 150 steps, and the same number for 10 steps.
- Repeat call with no journal change: 0 git processes. This includes listing sessions by prefix with two Runs and one metadata copy.
- After one new step is recorded: at most 3 git processes, and the new step with its paths is in the answer.
- The median of 20 repeat calls on 150 steps is under 5 ms.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass.
- The `## Unreleased` section of `CHANGELOG.md` has the note naming `journal_history`. The diff shows no change to `Options`, `Identity` or `Adopt`.

Not in this Ticket: any change in CM, the version bump in CM and a new `cargo xtask vcs-bench` run (a separate CM Request), a release, new CLI commands, Python bindings, reading pack files without git.

## Files

- `crates/spruce-vcs-core/src/journal_history.rs`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/git.rs`
- `crates/spruce-vcs-core/tests/journal_history_cost.rs`
- `CHANGELOG.md`

## Plan check notes

A check of the plan found these problems before it was applied. Fix each one in your work: add the test a check filter points to, fix a check line, close the gap it names. In your Report add `## Plan check notes`: one line per note, what you did with it.

- Two non-«you check» criteria in Ticket 0 are not enforced by `checks`.
- Ticket 0 (Fast session history read with changed paths, no git on repeat (journal_history)): Enforce the criterion "The diff shows no change to `Options`, `Identity` or `Adopt`" automatically—either require `journal_history_cost.rs` to construct `Options`, `Identity`, and `Adopt` as exhaustive struct literals without `..` (so `cargo test -p spruce-vcs-core --test journal_history_cost` fails if any field is added, renamed, or removed), or add a check verifying those structs are unchanged.
- Ticket 0 (Fast session history read with changed paths, no git on repeat (journal_history)): Prefix the new test check with `GIT_CONFIG_GLOBAL=/dev/null` (`GIT_CONFIG_GLOBAL=/dev/null cargo test -p spruce-vcs-core --test journal_history_cost`) so the check enforces the criterion "run under `GIT_CONFIG_GLOBAL=/dev/null`".
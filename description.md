Marks: `spruce mark follow` and `spruce mark watch`

## What

`spruce mark follow NAME --run CMD [--check CMD] [--interval SECS] [--once]`: a local runner that moves a mark along
main by itself (SPEC §2, §5). Each iteration: fetch; a paused mark waits; the candidate is main's head. Decisions:

- **paths**: when the mark has `paths` and main changed none of them since its target, the mark is moved to the
  candidate *without running anything* (what it deploys is unchanged, and the mark stays "at main"). Documented.
- **check**: `--check` (`sh -c`) runs on the candidate; the result is a meta commit `check: pass <sha>` /
  `check: fail <sha>`. A failure keeps the mark; that commit is not checked again while it is main's head — the
  history is scanned back to the last move/rollback/create/resume, so the rule also holds across `--once` runs from
  cron, and pause+resume allows a retry. Pass → `move`, then `--run`.
- **deploy failure**: the mark is *paused first* (so no other follower moves it), then rolled back to the previous
  target with `marks::rollback` (skipped if someone else moved it meanwhile); the reason
  `run failed (exit N) at <sha>` is in both events.
- **cwd**: the root of the working tree follow was started in; the candidate is in the env, a command that needs its
  files checks it out itself. Env: `SPRUCE_MARK`, `SPRUCE_COMMIT`, `SPRUCE_PREVIOUS`, `SPRUCE_MARK_PATHS`
  (newline-separated), `SPRUCE_EVENT` (`check`/`run`).
- **output**: the commands' stdout/stderr is streamed line by line; `::step NAME` lines become mark log entries
  `log: step: NAME (run <sha>)`. With `--json`, stdout is one JSON line per event (plus the result line) and the
  commands' output goes to stderr.
- **`--once` exit codes** ("where the mark stands"): 0 `deployed` / `moved` / `up_to_date`; 1 `check_failed` (also when
  the head failed before: `recorded_before: true`); 5 `mark_paused` / `run_failed`. Without `--once`, errors with
  exit 2 (unknown mark, no main) stop it, others (offline, races) are reported as `error` events and it goes on;
  state events (`up_to_date`, `paused`, `held`) are printed only when they change.

`spruce mark watch NAME [--timeout SECS] [--interval SECS] [--from COMMIT]`: polls with a fetch until the target or
paused state changes, prints the mark with `before` and `changed`; exit 3 `timeout`. `--from COMMIT` (not in the
brief, cheap) avoids the race of an agent starting to watch after the move already happened.

Code: new `crates/spruce-vcs-core/src/mark_follow.rs` (the library prints nothing: events and command output go to a
`Sink` trait; the CLI implements it in `print.rs`). It reuses `marks::{read, events, mutate, move_to, pause,
rollback, log, view, title}`; `marks::resolve` became `pub`, `parse_event` gives `check` events their text
(`pass <sha>`), and `mark show` shortens the sha of check events. `follow`/`watch` are not in the operation log (the
mark history records what follow did).

## Checked

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: all pass, including the new `crates/spruce-vcs/tests/marks_follow.rs` (6 tests: check +
  move + deploy with env/cwd/`::step` and history; failed check not retried until main moves; failed deploy → pause +
  rollback, then `mark_paused`, `verify` clean, resume → deploy; `paths` → move without running, then run on a change
  under the path; unknown mark and human output ordering; `watch` timeout exit 3, move from another clone, `--from`,
  pause).
- By hand: the loop (no `--once`) in a temp repo with a failing deploy — streamed output, events, rollback + pause,
  `mark show` history as expected.

## Left

- SPEC.md §11 still says "Осталось: `mark follow` / `mark watch`", and the CHANGELOG "Deploy marks" paragraph says
  they "come next": not edited, since those lines are shared with the parallel viewer / Python agents.
- No `Repo::mark_follow` / `mark_watch` wrappers in `api.rs` and nothing in the Python bindings (another agent's
  scope); the core functions are public.
- Not done: SPEC's `--match P --jobs N` for follow, webhooks (`mark.checked`), and running the commands in a checkout
  of the candidate (documented as the command's job).
- `--interval` is whole seconds (minimum 1).
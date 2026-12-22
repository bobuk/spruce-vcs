Коммит с отправкой сообщает, ушёл ли журнал

`spruce commit --push --json` does not report the journal exchange, but docs/json.md:158 says that it does.

Cause: `ops::work::commit` in crates/spruce-vcs-core/src/ops/work.rs:64 calls `push_in(repo, false)?` and drops the returned `Out`. Its JSON has only `committed`, `commit`, `files`, `pushed` and `resolved`. `push_in` already puts the exchange result in `journal`. A program that reads the JSON cannot see that the journals were not sent; only stderr has the warning.

Fix the code, not the document: keep the `Out` of `push_in` and copy its `journal` value into the JSON of `commit` when `push` is true.

Criteria:
- After `spruce commit --push` that made a commit, the JSON has `journal` with the same content as `spruce push` gives: `pushed`, `mode`, `source`, and `error` and `pending` when the exchange failed.
- A failed journal exchange does not fail the command: exit code 0, the code is pushed, and the warning stays on stderr.
- `spruce commit` without `--push` and the `nothing to commit` answer stay as they are. All existing fields keep their names and meaning; `pushed` stays the boolean it is now.
- docs/json.md:158 agrees with the behaviour and says that `journal` is there only when a commit was made and pushed. Update the JSON shape snapshot only if it covers this command.
- Add a line under `## Unreleased` in CHANGELOG.md: the JSON gains a field, CM has nothing to change.

Test: add `commit_push_reports_the_journal_exchange` to crates/spruce-vcs/tests/journal_modes.rs. Use the setup of `offline_work_is_kept_and_sent_once` in the same file: remote mode, the journal repository moved away. `commit --push` must exit 0 with `journal.pushed` false and a string in `journal.error`. Move the repository back, change a file, run `commit --push` again: `journal.pushed` must be true.

A Finding of the review after main of jmode#01.

Severity: low
Place: docs/json.md:158

docs/json.md:158 states that `spruce push` (and `spruce commit --push`) report the journal exchange in a `journal` JSON field, but `ops::work::commit` in crates/spruce-vcs-core/src/ops/work.rs:64-72 discards the `Out` returned by `push_in(repo, false)?` and returns only `committed`, `commit`, `files`, `pushed`, and `resolved` without a `journal` field (stderr warnings are still printed). Either remove `(and spruce commit --push)` from docs/json.md:158 or include the `journal` field in `work::commit`'s JSON when `push` is true.
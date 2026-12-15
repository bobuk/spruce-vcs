Journal: keep a session from prune

What:
- A step can mark its session kept: `spruce journal record --keep`, `"keep": true` in a step given as JSON,
  `Step.keep` in the library, `journal_record(..., keep=True)` in Python. `journal prune` never deletes a kept
  session (reason "marked keep"). For programs whose journal is their history rather than a trace of finished work:
  Xique records a model's versions as journal steps outside any branch, which prune would otherwise delete after 30
  days.
- The mark is sticky: every later step of the session carries it, so the newest event tells (cheap for `sessions`,
  `serve` and prune). It is an optional field of `event.json` (`keep`, written only when true): the event format
  stays 1, older readers ignore it.
- Shown in `spruce journal` (`keep` for the session and per event), `spruce journal sessions` (`keep`, "(kept)"),
  and `serve` (a "kept" pill in the journal list and on the session page).
- `journal::record_cmd` takes the `Rec` to record instead of its fields.
- README, SPEC (prune rules), docs/json.md, the JSON shape snapshot, the Python stub updated.

Checked:
- cargo fmt, clippy --workspace --all-targets -D warnings clean; cargo test --workspace: 136 passed, 0 failed
  (new: prune_spares_kept_sessions — sticky mark, sessions/journal JSON, prune and dry-run spare kept sessions, a
  JSON step with keep).
- crates/spruce-vcs-py/run-tests.sh: 11 passed (new: test_journal_keep).

Left: no way to drop the mark (delete the session's ref by hand); not needed so far.
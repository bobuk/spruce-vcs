Marks: named deploy pointers on main (core, CLI, verify)

## What

A mark is a named pointer to a commit on main (`prod`, `staging`) for deploys: it moves only forward along main,
going back is an explicit rollback, it can be paused, and it keeps a free-form log.

- `crates/spruce-vcs-core/src/marks.rs` (new), modelled on `meta.rs` / `locks.rs`: `Mark` (`mark.toml`, versioned
  `FORMAT = 1`, `util::check_format`), `Event`, `Changed`; `read`, `list`, `events` (newest first, stops at `create`,
  main's history excluded from the walk), `mutate` (fetch → one meta commit → one CAS push of
  `refs/spruce/marks/<m>` + `refs/marks/<m>`, retried on `remote_moved` with jittered backoff, 8 attempts),
  `create`, `move_to`, `rollback`, `pause`, `resume`, `log`, `delete`, `verify`, plus the `*_cmd` functions of the
  CLI. Meta commit parents: [previous meta, target] (first: [target]); message = event (`create <sha>`,
  `move <old>..<new>`, `rollback <old>..<new>[: reason]`, `pause[: reason]`, `resume`, `log: <text>`). `main`,
  `main~N` resolve to main where it lives (remote-tracking or local). Works with a local main, with and without a
  remote (through `Repo::push`).
- `api.rs`: `Repo::marks`, `mark`, `mark_events`, `mark_create/move/rollback/pause/resume/log/delete` (the mutating
  ones recorded in the operation log) for the coming `mark follow`, viewer and Python work.
- CLI `spruce mark list|show|create|move|rollback|pause|resume|log|delete` (`spruce mark` and `spruce marks` list),
  every one with `--json`, `recommended_next_commands`. Exit codes: 2 for `bad_mark_name`, `mark_exists`,
  `unknown_mark`, `unknown_commit`, `not_on_main`, `no_main`, `no_text`; 5 for `not_forward`, `not_backward`,
  `mark_paused`, `remote_moved`. Mutating subcommands are in `op_name` ("mark move", …).
- `spruce verify` checks marks (`landing::Report.marks`, counted in `violations`, JSON `marks[]`, human `ok/!! mark`
  lines): `move_not_forward`, `rollback_not_back`, `silent_move` (another event changed the target), `ref_mismatch`
  / `ref_missing` (`refs/marks/<m>` moved with plain git), `target_off_main`, `no_meta` (`refs/marks/<m>` without
  metadata).
- **Bug fix in `Repo::push` (affects every CAS push: branch metadata, locks, marks).** The refspecs had a `+` next to
  `--force-with-lease=<ref>:<expect>`; with it, two pushes from different clones that leased the same value could
  both succeed, the later silently dropping the earlier's change. Reproduced with plain git 2.50 (6 clones × 3
  writes, forced: 18 reported successes, 8–9 commits in the chain; without `+`: equal). The `+` is removed — a
  matching lease alone allows non-fast-forward updates, deletes and creates (checked by hand). Also `git.rs`
  `classify`: a `[remote rejected] … cannot lock ref` (lost the race inside receive-pack) is now `remote_moved`
  (retried) instead of `remote_rejected`.
- Docs: README (marks in Core concepts and the refs layout, a "Marks (deploy pointers)" command table, `verify`,
  library table, roadmap), `docs/json.md` (`spruce verify`, `spruce mark`, op names), CHANGELOG `## Unreleased`,
  SPEC.md §4 (mark meta commit) and §11 (plan).

## Checked

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace --no-fail-fast`: 144 passed, 0 failed.
- New `crates/spruce-vcs/tests/marks.rs` (5 tests, two clones of one remote): create/move/forward-only refusal/
  rollback/pause/resume/log/show/list/delete with exit codes and slugs; concurrent `create` of one name from both
  clones (exactly one wins) and 6 concurrent `mark log` writers from both clones (none lost; ran 6 times in a row);
  plain `git push` of `refs/marks/prod`, a rogue `refs/marks/rogue`, a forged backwards `move` and a target off main
  caught by `verify` (exit 1, one violation each); `spruce op undo` of `mark move` puts both refs back on the remote
  and locally (and undoing the undo, and undo of `mark delete`); local main without and with a remote.
- Unit tests in `marks.rs` (event message parsing, TOML round trip). `json_shapes` snapshot gained `mark list`,
  `mark show`, `verify`; docs/json.md names every field.
- Human output looked at by hand (create, list, move, rollback, show, verify).

## Left

- `mark follow` / `mark watch`, marks in the viewer and in the Python bindings (separate tasks; the core API is in
  `spruce_vcs_core::marks` and `Repo::mark_*`).
- `spruce op undo` of a mark change rewinds both refs (the event disappears from the history) rather than writing a
  `rollback` event; `verify` stays clean either way.
- `mark delete` drops the history with the refs (it stays recoverable only through `op undo` in the clone that deleted
  it).
- "On main" means an ancestor of main's head (as the brief says), not strictly the first-parent chain.
- The `+` removal in `Repo::push` changes behaviour for every CAS push; covered by the whole suite, but worth a look
  by a reviewer.
Marks in the Python bindings

**What.** `spruce.Repo` gets the `spruce mark ...` commands as methods: `mark_list`, `mark_show`, `mark_create(name,
at=None, paths=None)`, `mark_move(name, commit=None)`, `mark_rollback(name, commit, reason=None)`,
`mark_pause(name, reason=None)`, `mark_resume(name)`, `mark_log(name, text)`, `mark_delete(name)`. They call the
`*_cmd` functions of `spruce_vcs_core::marks` (nothing re-implemented), so they return the same documents as
`--json` and raise `SpruceError` with the same slugs. Every method that changes a mark runs inside `Repo::op` under
the CLI's op name (`mark create`, `mark move`, ...) with the equivalent command line as args, like `start`/`commit`/
`merge`; `mark_list`/`mark_show` are not recorded (as in the CLI). The names carry a `mark_` prefix (like `branch_*`,
`journal_*`) because `Repo.log` already exists. `spruce.pyi` has the signatures and docstrings with the document
fields and error slugs; the Python README, "From Python" in the main README and CHANGELOG (Unreleased) describe them.

**Checked.** `crates/spruce-vcs-py/run-tests.sh`: 14 passed, two new tests: the whole cycle on a local-main repo
(create with `at` + `paths`, move, no-op move, pause/rollback/move refused with `mark_paused` exit 5/resume/log, show's
events newest first, op log names and args, `verify` with no mark violations, delete then `op_undo` brings it back),
and errors (`mark_exists`, `bad_mark_name`, `unknown_commit`, `unknown_mark`, `not_backward`, `no_text`,
`not_forward` with `data.requested`). `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`: clean.

**Left.** Shared lines written by others were not edited: the CHANGELOG "Deploy marks" entry still says the Python
bindings come next, and the README Roadmap still lists "marks in the Python bindings"; whoever merges can drop those
words. Not tested against a remote (the core handles remote vs local main; the CLI tests cover races). The core's
`Repo::mark_*` record odd args (`mark_create`, name) in the op log; the bindings do not use them, left as is
(outside this scope).

Merged with main after the viewer and follow tasks landed: CHANGELOG conflict resolved (all three entries kept), the
stale "come next" / roadmap / SPEC §11 lines about marks updated. Re-checked on the combined tree: fmt, clippy -D
warnings, cargo test --workspace and run-tests.sh (14 passed) all clean.
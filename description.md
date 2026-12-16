serve status/stop/serve find the server when the spruce binary path has a space

Problem: `spruce serve status` returns `running: []` for a live server when the spruce binary lives in a path with a space (CM deploy folder on the Mac: `~/Library/Application Support/CM/machine/deploy/r10/target/debug/spruce`). This breaks `full_cycle_conflicts_and_journal` in crates/spruce-vcs/tests/e2e.rs:282. Cause: `is_server_command` in crates/spruce-vcs-web/src/control.rs takes `split_whitespace().next()` as the program; `ps` prints the path unquoted, so the program becomes `/Users/x/Library/Application` and both lookups in `control::running` (pid from `.git/spruce/serve.json` via `ps -p pid -o command=`, and the `ps -Ao pid=,command=` scan) skip the live server.

Change:
- `is_server_command` finds the first word whose file name is exactly `spruce` (the prefix before it is the program path, which may hold spaces), then requires `serve` after it, not followed by `stop` or `status`, as now. Both lookups in `running` use it.
- Add `#[cfg(test)] mod tests` in control.rs: a path with spaces (`/Users/x/Library/Application Support/CM/deploy/r10/target/debug/spruce serve --port 0`) is recognised; `spruce serve status` and `spruce serve stop` are not; `vim spruce serve` and `/usr/bin/sprucex serve` are not.
- In `serve` in crates/spruce-vcs-web/src/lib.rs, call `control::write_info` before the `eprintln!` that prints the URL, so a caller that waited for that line already sees serve.json.
- New integration test in crates/spruce-vcs/tests/serve.rs whose name contains `space` (e.g. `lifecycle_with_space_in_binary_path`): copy `CARGO_BIN_EXE_spruce` into a temp folder with a space in its name (`.../with space/spruce`), start `serve --port 0 --fetch-interval 0` from that copy in a repository, wait for the URL line on stderr, then `serve status` lists that pid with its url, a second `serve` answers already running, `serve stop` stops that pid and serve.json is gone. Kill the server by its own pid on panic (Drop guard, as in e2e). Do not use the user's git config.

Bounds: serve.json format and the JSON of `serve status`/`serve stop` do not change. No public API of spruce-vcs-core changes. `full_cycle_conflicts_and_journal` is not disabled or weakened.

Criteria:
- The new space test fails without the control.rs change (`running: []`) and passes with it; the Worker shows both runs in the report.
- `cargo test -p spruce-vcs-web control` passes with the new unit tests.
- `cargo test -p spruce-vcs --test e2e` passes.
- The Worker runs `CARGO_TARGET_DIR="$TMPDIR/spruce target dir" cargo test -p spruce-vcs --test e2e full_cycle_conflicts_and_journal` once and puts the result in the report.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` are green.
- «you check» [check: agent] The next «Выложить spruce-vcs» deploy on the Mac (real CM deploy folder with a space) gets past `cargo test --workspace`.

## Files

- `crates/spruce-vcs-web/src/control.rs`
- `crates/spruce-vcs-web/src/lib.rs`
- `crates/spruce-vcs/tests/serve.rs`
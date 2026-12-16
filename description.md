Fake clock for marks retry tests; --from for background waits

The marks retry test failed on macOS CI for 76cb4ba (run 49708604274) with "3 attempts". It counts attempts with wall-clock time. Make the tests of `retry` and of the background waits independent of how long a thread really sleeps. Do not change behaviour.

Criteria:
- In crates/spruce-vcs-core/src/marks.rs, move the loop of `retry` into a private function (for example `retry_with`). It takes three things: the elapsed time since start (`FnMut() -> Duration`), the sleep (`FnMut(Duration)`) and the pick of a pause inside a step (`Fn(Duration) -> Duration`). `retry(name, limit, attempt)` keeps its signature and calls it with `Instant`, `std::thread::sleep` and `jitter`. PATIENCE, FIRST_PAUSE, MAX_PAUSE, `jitter`, `busy` and the behaviour and JSON of mark/watch/branch wait do not change. No public item changes, so there is no CHANGELOG entry.
- The tests module of marks.rs uses fake time only, with no `Instant` and no `thread::sleep`. The fake sleep adds the pause to "now" and records it, and the pause pick is `|step| step`.
- `retry_gives_up_with_busy_after_the_limit`: with limit 200 ms the recorded pauses are exactly [25, 50, 100, 25] ms (the last one is cut to what is left), there are exactly 5 attempts, the error is `busy` (LOCKED) with `elapsed_ms` == 200, and message/mark/next are checked as before.
- New test: with a large limit (for example 5 s) the step doubles up to MAX_PAUSE (1 s) and then stays there, and the sum of pauses equals the limit.
- `retry_returns_another_error_at_once` runs on fake time: another error gives 1 attempt and no pause, and a win on the third attempt gives exactly 2 pauses. `pauses_stay_inside_their_step` stays as it is.
- crates/spruce-vcs/tests/branch_wait.rs: `spawn_wait` first takes `state` from `branch wait --timeout 0` (same clone, same branch and --for args) and passes `--from <state>` to the background wait. The 1.5 s pause may stay.
- crates/spruce-vcs/tests/marks_follow.rs `watch_waits_for_a_change`: the background watch for the move gets `--from <first>`. The pause case keeps its 1.5 s sleep because there is no --from for pause state, and no new CLI flag is added.
- `t.elapsed() < 20 s` in branch_wait.rs stays. If you find another hard upper time bound in marks.rs, marks_follow.rs, serve_marks.rs or branch_wait.rs, relax it the same way and name it in the report. Other tests with sleep (for example worktree.rs) are out of scope.
- Under load: run `cargo test -p spruce-vcs-core marks::tests` 20 times in a row while `cargo test --workspace` runs in parallel, with no failure. Put the result in the report.
- Train checks pass: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- «you check» [check: agent_account] After landing, the GitHub `ci` workflow for main is green on macos-latest (`gh run list --workflow ci --branch main`, read-only).

## Files

- `crates/spruce-vcs-core/src/marks.rs`
- `crates/spruce-vcs/tests/branch_wait.rs`
- `crates/spruce-vcs/tests/marks_follow.rs`
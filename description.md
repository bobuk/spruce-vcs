Concurrent mark writes: time-limited retry, busy after 30 s, patient fetch and push_remote

Concurrent `spruce mark log/move/rollback/pause/resume/create/delete` from several clones (and from one clone) must not lose events, and must exit 0 while the race fits in reasonable time. Today `crates/spruce-vcs-core/src/marks.rs` repeats fetch → write → push in three copies of a loop (`mutate`, `create`, `delete`). Each copy stops after `ATTEMPTS = 8` with a short `backoff`, which is about 1 s in total, and then returns `remote_moved` (exit 5). Because of this, `concurrent_writers_from_two_clones_lose_nothing` in `crates/spruce-vcs/tests/marks.rs` fails on some runs and turns `cargo test --workspace` red.

Criteria:
1. Diagnosis first. The concurrent-write tests stop sending writer output to `Stdio::null()`. Each writer's stdout/stderr is kept, and on a non-zero exit the assert prints the exit code and the JSON error. Before the fix, run the test in a loop under load. The report's What names the error the losing `mark log` returned (exit code, `kind`, place in code: CAS retries, `Repo::fetch` lock retries, the local ref update after push, or something else) and says what closes it. If the cause is none of these three, fix it as well and describe it.
2. One retry helper in `marks.rs` replaces the three loops in `mutate`, `create` and `delete`, and the `ATTEMPTS` constant is removed. The helper retries only `remote_moved`; any other error is returned at once. It is limited by time, not by a number of attempts: 30 s in production, with the limit passed as a parameter so a unit test can use a short one. The pause starts at 25 ms and doubles up to 1 s, with a random value inside each step.
3. After the limit, the error is `busy` with exit 3 (the `LOCKED` code, like `busy` in `locks.rs`). The message is "mark NAME keeps changing on the remote; try again". The data holds `mark` and how long the attempt lasted, and the hint is `spruce mark show NAME`.
4. `Repo::push_remote` (`repo.rs`): when the remote push succeeded but the local `update-ref` of the copy fails, the command does not fail and prints nothing extra, because the event is written and the next fetch fixes the copy. `Repo::fetch`: the retry on local ref lock conflicts is limited by time (up to 10 s, with a growing pause) instead of 5 attempts. If the diagnosis shows that a remote's race refusal comes with text that `classify` (`git.rs`) does not treat as a race, that text maps to `remote_moved`.
5. Tests. A new `ten_writers_from_three_clones_lose_nothing` in `crates/spruce-vcs/tests/marks.rs`: three clones run 10 concurrent `mark log prod` (4+3+3). All exit 0, all ten texts are in `mark show`, and `verify` is ok. A non-zero exit prints the code and JSON. A unit test in `marks.rs`: with a limit of about 200 ms and an action that always returns `remote_moved`, the helper returns `busy` with exit 3, after at least the limit and at most the limit plus one pause. Another error comes back after the first attempt, with no retries. The tests are not made weaker: no longer timeouts in the tests and no fewer writers.
6. Docs. README (the `spruce mark` errors paragraph, which now says "after eight attempts … `remote_moved` (exit 5)") and `docs/json.md` (mark errors) name the 30 s limit and `busy` (exit 3) for marks, and drop the eight attempts and `remote_moved` for marks. `CHANGELOG.md` gets a `## Unreleased` section (or an entry in it, if one exists by then): mark writes retry for up to 30 s, then return `busy` (exit 3) instead of `remote_moved` (exit 5).
7. Bounds. The retry loops in `locks.rs`, `meta.rs`, `review.rs` and `journal_prune.rs` stay as they are. CM's public structs (`Options`, `Identity`, `Adopt`), the signatures of `marks::*_cmd` and the format of mark refs and events do not change. The limit is not a config setting.
8. `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `sh crates/spruce-vcs-py/run-tests.sh` pass.

## Files

- `crates/spruce-vcs-core/src/marks.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/src/git.rs`
- `crates/spruce-vcs/tests/marks.rs`
- `README.md`
- `docs/json.md`
- `CHANGELOG.md`
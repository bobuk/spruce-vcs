Train calls: one fetch per operation, narrow refspecs, a bench in spruce

Make the calls CM's merge train makes (branch_adopt, branch_ready, branch_merged, update_local, verify, the merge driver) faster. Do it by talking to the remote less often and starting fewer git processes. Public API and behaviour stay the same.

1. New example `crates/spruce-vcs-core/examples/train_bench.rs`, modelled on `record_steps.rs`. It builds a temp repo with a bare remote (a local path) and three branches; one has a conflict in a Rust file that spruce's structural merge resolves. Then it runs the train chain: `branch_adopt` x3, `branch_ready` x3, a Batch merge through `git merge-tree` with the spruce merge driver (binary from `target/`, or `SPRUCE_BIN`), `Repo::update_local` of main, `branch_merged` x3, `verify`. It accepts `--runs N` (default 20). It prints the median and p95 of the whole chain and of each step. It also prints, per step, the number of git processes, fetches and pushes, counted from `GIT_TRACE2_EVENT` passed through `Options.git_env` (no counting hooks in the library code).
2. At most one fetch per operation. `branch_merged` (api.rs `branch_merged_now`) no longer calls `fetch_soft` before `meta::mutate`; the 'commit is on main' check runs after the fetch inside `mutate`. `branch_ready` / `mark_ready` (ops/branch.rs) do not fetch a second time either.
3. The fetch inside `meta::mutate` takes only what the operation needs: main, the metadata ref of this branch, and the branch itself when its head is needed. It does not take all `refs/heads/*`, marks, locks and journals. `Repo::fetch` (repo.rs) stays as it is for the commands that need everything.
4. Fewer git processes on the hot path: batch one-by-one `rev-parse` calls, and avoid the double `for-each-ref refs/heads/` in `op()` (oplog.rs), where the result does not change. If the bench shows the merge driver start-up costs real time, trim it too.
5. Guarantees stay: CAS push of metadata, three retries on `remote_moved`, `not_on_main` in `branch_merged`, the lock check in `branch_ready`. Errors and JSON stay the same (JSON may only gain fields). No new fields and no renames in `Options`, `Identity`, `Adopt` or other public items. Nothing depends on the user's git config.

Criteria:
- `cargo run --release -p spruce-vcs-core --example train_bench` prints the median/p95 of the chain and of each step, plus git/fetch/push counts per step. The report gives the numbers before (main at the start) and after, on the Worker's machine; the chain median is at least 2.5x faster than before. If it is not, the report says so and gives per-step numbers for a next Request.
- New test `crates/spruce-vcs-core/tests/train_calls.rs` (counts from `GIT_TRACE2_EVENT` via `Options.git_env`): `branch_merged` and `branch_ready` each run at most one `fetch` and one `push` against a remote. Their fetch has no `refs/heads/*` refspec.
- New tests in `crates/spruce-vcs-core/tests/api.rs`: `branch_merged` with a commit not on main fails with `not_on_main`. When another clone moves the metadata ref between fetch and push, `branch_merged` and `branch_ready` retry and succeed (`remote_moved` path). Existing CLI tests for `not_on_main` (`crates/spruce-vcs/tests/adopt.rs`, `marks.rs`) still pass.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` are green (tests under `GIT_CONFIG_GLOBAL=/dev/null`).
- «you check» [check: agent] [cost: 30 min, bumps the pinned spruce in a CM checkout and runs vcs-bench on oranges.team and the Mac] After landing, bump the spruce version in CM (`cm-git/src/spruce.rs`). Then run `cargo xtask vcs-bench --rev e8b6de4c78803202ae19da66e2554390e8a87c9f --linux` (oranges.team) and `--here` (Mac): the «train batch» row is at most 1.2x jj (or at most +5 ms) by median and by p95. This needs the oranges.team machine and the CM repository, which are outside this Project.

## Files

- `crates/spruce-vcs-core/examples/train_bench.rs`
- `crates/spruce-vcs-core/tests/train_calls.rs`
- `crates/spruce-vcs-core/tests/api.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/src/ops/branch.rs`
- `crates/spruce-vcs-core/src/oplog.rs`
Train row of CM: spruce overhead at least 6x smaller

Goal: the CM bench row "train batch" (three branches enqueued, then the Batch lands on main, no remote) must cost spruce at least 6x less than on main before this Ticket. CM needs this on Linux: 582 -> <=97 ms of spruce overhead over plain git. The work is in spruce only. CM code is not touched, and the release is not part of this Ticket.

1. Bench. Add a `--cm-row` mode to `crates/spruce-vcs-core/examples/train_bench.rs`. It repeats the order of calls CM's train makes in spruce mode, with no remote, and opens Repo again in the places where CM opens it:
- enqueue x3: `Repo::open`, adopt through `meta::write` + `Repo::update_local`, `Repo::open`, `branch_ready`;
- Batch build: per branch `Repo::open`, `branch` + `meta::trailers`, the ticket's journal sessions (`journal_history::Reader::sessions`);
- merges with an attr tree and spruce drivers: `git merge-tree` of each branch on base x3 (gate on enqueue), base+A+B+C folded through merge-tree twice (gate and Luau), `git merge --no-ff` x3 in the Batch work copy;
- `update_local` of main;
- `git log --first-parent` over the landings, `Repo::open`, `branch_merged` x3.
Branches: A and B change two neighbouring functions of one 400-800 line Rust file and both add a helper at the same place between them. C changes another file. The same chain also runs on plain git, with no spruce calls and no drivers. The bench prints the median and p95 of both chains and their difference (the spruce overhead). Per step it prints the time and the number of git and spruce processes, taken from `GIT_TRACE2_EVENT`.

2. Cut the overhead where the bench shows it. Candidates: `spruce merge-driver code` (`code_driver` in `crates/spruce-vcs/src/main.rs`) runs `git rev-parse` to load `.spruce/config.toml` before any merge; it should read the config only when the line merge is not clean and a structural merge is needed. Next: one temp dir and one `git merge-file` process per line merge (`merge_file` in `crates/spruce-vcs-merge/src/lib.rs`). Last: the cost of `Repo::open`, `branch`, `branch_ready` and `branch_merged` with no remote. Before/after numbers back each change. Do the line merge in-process only if the bench shows a large share of `git merge-file`. It must then match `git merge-file -p --diff3` byte for byte, markers and labels included, on the merge corpus: every case under `crates/spruce-vcs-merge/tests/fixtures/` (all language folders) and the inline cases in `crates/spruce-vcs-merge/src/tests.rs`. A test shows this. New public calls that make CM's sequence cheaper are allowed (new items only), and `--cm-row` measures the new sequence.

3. CHANGELOG `## Unreleased`: before/after numbers (median, p95, processes per step, machine, git version), the bench command, and what CM must change for the gain (`crates/cm-api/src/spruce_life.rs`, `crates/cm-train/src/spruce.rs`, `spruce_retry.rs`, `crates/cm-git/src/spruce.rs`) and how much it gives.

Bounds: `Options`, `Identity`, `Adopt` are unchanged. No public item is removed or renamed. JSON only gains fields. Merge results do not change: same text, same conflicts, same choice between structural and line merge. Records, trailers and journal format do not change. Remote behaviour (fetch, push, CAS, retries on `remote_moved`) does not change. No dependence on the user's git config: tests pass under `GIT_CONFIG_GLOBAL=/dev/null`, Linux included.

Criteria:
- A new test `crates/spruce-vcs/tests/train_row_cost.rs` runs the `--cm-row` sequence with the built `spruce` binary as the merge driver (`CARGO_BIN_EXE_spruce`, so it lives in the spruce-vcs crate, not core). It counts git and spruce processes per step from `GIT_TRACE2_EVENT` and pins the new counts, like `crates/spruce-vcs-core/tests/journal_history_cost.rs`.
- A test in the same file shows that `spruce merge-driver code` on a clean line merge starts no `git rev-parse`.
- `cargo test -p spruce-vcs-merge` passes (fixtures and `src/tests.rs` cases give the same results as before).
- If an in-process line merge is added, a test in `spruce-vcs-merge` shows it matches `git merge-file -p --diff3` byte for byte on the whole merge corpus named above.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` under `GIT_CONFIG_GLOBAL=/dev/null`, and `sh crates/spruce-vcs-py/run-tests.sh` are green.
- «you check» [check: agent] `cargo run --release -p spruce-vcs-merge --example replay -- .` on this repository, run on main before the Ticket and on the branch, gives no new differences from what the committer wrote. The Report lists both outputs.
- «you check» [check: agent] `cargo run --release -p spruce-vcs-core --example train_bench -- --cm-row --runs 30` runs on the main commit before the Ticket and on the branch, on one machine, back to back. The spruce overhead (median and p95) is at least 6x smaller. Both tables are in the Report and in the CHANGELOG.

## Files

- `crates/spruce-vcs-core/examples/train_bench.rs`
- `crates/spruce-vcs/tests/train_row_cost.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs-merge/src/lib.rs`
- `crates/spruce-vcs-merge/src/tests.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `CHANGELOG.md`

## Plan check notes

A check of the plan found these problems before it was applied. Fix each one in your work: add the test a check filter points to, fix a check line, close the gap it names. In your Report add `## Plan check notes`: one line per note, what you did with it.

- Ticket 0's benchmark `«you check»` criterion asks to run `--cm-row` on `main` before the Ticket, where `--cm-row` does not exist.
- Ticket 0 (Train row of CM: spruce overhead at least 6x smaller): clarify the `train_bench -- --cm-row --runs 30` `«you check»` criterion so the baseline is runnable back to back (e.g., add `--cm-row` with the pre-Ticket CM call sequence as a separate first commit on top of `main` before any optimizations or new public APIs, and compare that baseline commit against the final branch commit, naming both commits in the Report).
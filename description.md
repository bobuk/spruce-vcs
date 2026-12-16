Journal step: at most 3 git processes per snapshot step

Make one journal step cheaper: `Repo::journal_record` → `journal::append_from` → `snapshot_tree` (crates/spruce-vcs-core/src/journal.rs) now starts about 5 git processes per step with a snapshot: `ls-files` in `untracked_caches`, `cat-file --batch` in `read_tip` via `Git::read_many_ids`, `add -A --sparse`, `write-tree` and `update-ref`. Keep `git add`, `write-tree` and the `update-ref` CAS, so what a snapshot holds does not change (.gitignore, sparse, exclude, racy git).

1. Read the journal tip without `cat-file` when possible. Read the ref from its loose file or from `packed-refs`. Read `event.json` of the tip commit's tree as a loose object, inflated with `miniz_oxide`, which is already a dependency (spruce writes it loose through `Odb`, git.rs). Read HEAD and `HEAD^{tree}` the same way. If anything is not readable that way (reftable, a packed object, a non-sha1 object format, a symbolic ref it cannot follow), fall back to the current `read_many_ids` path. The result must be the same.
2. Cache what `untracked_caches` gets from `ls-files` in a file under `<git dir>/spruce/`. Key it by the real index's mtime and size and by the snapshot_ignore set, so the cache works across processes. Any change to the index runs `ls-files` again.
3. Result: in a normal (non-sparse) worktree, ≤3 git processes per step with a snapshot (add, write-tree, update-ref) and ≤1 per step without one (update-ref), counted after `Repo::open` with `Options` that set identity and main. A sparse worktree may add its `config core.sparseCheckout` call (`sparse::is_sparse`), so ≤4 there. A CAS retry after a concurrent ref move may take more.
4. New test `crates/spruce-vcs-core/tests/journal_turn_cost.rs` counts git processes with `GIT_TRACE2_EVENT` (lines with `"event":"start"`) for one turn: open, a step with a snapshot after editing a file, a step without one. It asserts the limits in point 3. It also checks two more cases: a sparse worktree, and a repository after `git gc` (refs and objects packed, so the old path runs). In both the recorded events (except time) and the snapshot trees must equal those of a run that is forced onto the old path, or of plain git. The test sets `GIT_CONFIG_GLOBAL=/dev/null` and does not depend on the user's git config.
5. New example `crates/spruce-vcs-core/examples/journal_bench.rs`: `cargo run --release -p spruce-vcs-core --example journal_bench -- <repo> [--turns N]`. It clones `<repo>` into a temporary folder, makes N turns there (the same turn as in point 4) and prints the median and p95 turn time in ms and the git processes per turn. In the Report, give the numbers before and after on the Mac, for a clone of spruce-vcs.
6. CHANGELOG.md has no `## Unreleased` section yet: add one at the top with an entry saying journal steps start fewer git processes, the public API does not change, and CM only needs to bump the version.

Bounds: the event format, the journal ref, snapshots and the `changed` field stay as they are (same inputs give byte-identical events except time). `Step`, `Options`, `Identity`, `Adopt` and other public structs gain no fields. Any new pub function is only an addition. No new dependencies (no gix, no git2). No git-free snapshot. No code of CM.

Criteria:
- `journal_turn_cost` passes with the limits above, and the sparse and after-`git gc` cases give the same events and trees.
- The existing journal tests pass unchanged.
- `journal_bench` runs and prints median, p95 and processes per turn; the before/after numbers are in the Report.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` are green.
- «you check» [check: agent] [cost: 20 min, builds the CM bench on the Mac and on oranges.team] In CM, after bumping spruce-vcs-core to this version, run `cargo xtask vcs-bench --rev e8b6de4c78803202ae19da66e2554390e8a87c9f --here` (Mac) and `--linux` (oranges.team). In the «journal turn» row spruce must be ≤1.2× jj, or at most 5 ms slower, by median and by p95. If it is still slower, the next step is a git-free snapshot, which is a separate Request.

## Files

- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/git.rs`
- `crates/spruce-vcs-core/tests/journal_turn_cost.rs`
- `crates/spruce-vcs-core/examples/journal_bench.rs`
- `CHANGELOG.md`
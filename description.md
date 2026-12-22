Evaluate Git quarantine for safe commits and journal snapshots on Linux

Run a small Linux experiment on a branch. Replace byte prediction in safe staging with real Git staging in a temporary index and the existing Quarantine, for spruce commit and journal snapshots. Check the resulting index and import only checked objects by ID through the existing deferred-write mechanism. Preserve snapshot exclusions, index reuse and mtime, other Stage callers and safe-off behavior.

1. Add automated temporary-repository tests for partial selections, previously staged contents, tracked ignored files, Git conversions and a file changed during the operation. Verify the resulting trees contain the checked bytes. Exercise a transforming clean filter and Git LFS behavior with separate payload storage. Permit filters only where content checks and refusal guarantees hold. Keep unsafe or uninspectable filters refused. If changing the current unconditional filter refusal test, retain coverage of both safe success and refusal.
2. On refusal, including a journal step refused after preparing its snapshot, compare the complete object store, refs, index, worktree and publication state before and after. Preserve independent file edits. Temporary objects outside the store are allowed. Cover separate journal storage too.
3. Require green safe tests for landing, including core safe unit tests, both Rust safe integration targets and sh crates/spruce-vcs-py/run-tests.sh --debug crates/spruce-vcs-py/tests/test_safe.py. Run the Python check during the Worker Run. Do not weaken existing guarantees.
4. During the Worker Run, run cargo run --release -p spruce-vcs --example safe_bench -- --json on main and the final candidate on the same Linux machine with identical default parameters. Record revisions, parameters, median and p95 milliseconds and deltas for commit, snapshot and history with cold and warm caches. Smoke results alone do not qualify.
5. Count added and removed lines against main separately for production code and tests. Explain which logic disappeared and exclude mere code moves from savings.
6. Give a short Report with numbers, filter findings and a clear change-or-keep recommendation. Land code only if guarantees hold, all safe tests pass, production code is clearly smaller and neither warm commit median nor p95 exceeds main. Otherwise leave no repository changes, including experimental tests or helpers, and deliver the Report only. Do not search for detector gaps, change detectors or run mutation checks.
- «you check» [check: person, risk of secret disclosure] Review the Report and changes for secret retention or publication on refusal, including external filter side effects.

## Files

- `crates/spruce-vcs-core/src/safe/stage.rs`
- `crates/spruce-vcs-core/src/safe/quarantine.rs`
- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/tests/safe.rs`
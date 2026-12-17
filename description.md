Journal step with no git processes: in-process snapshot, ref update and cached Repo::open

Make a usual journal step (`journal::append_from` in crates/spruce-vcs-core/src/journal.rs) start no git process. Today a step runs rev-parse and git config in `Repo::open`, then `git add -A`, `git write-tree` and `git update-ref`.

1. In-process snapshot. spruce reads and writes its own private index `<git dir>/spruce/snapshot-*.index`, the same file `git add` keeps now, in git index format v2/v3. It walks the worktree by stat against that index and rereads only changed files, keeping the racy-git rule (an entry must be older than the index itself). New blobs and trees go through `Odb`. Trees of unchanged folders come from a cache. Ignore rules follow git: .gitignore per folder, `.git/info/exclude`, `core.excludesFile`, the step's `exclude` and `journal.snapshot_ignore`. A tracked file goes into the snapshot even when it is ignored. The tree must be byte for byte the one `git add -A --sparse` + `write-tree` give on the same index. Write it in-house in the style of `git::Files`/`Odb`, with no new large dependency.
2. In-process ref update. Create `<ref>.lock` with O_EXCL, check the old value (loose ref or packed-refs), write it and rename. Write the reflog only when git would (`core.logAllRefUpdates`). Compare-and-swap and the retry on a race stay as they are.
3. A second `Repo::open` of the same path with the same Options starts no git: keep the rev-parse result and the config list in process memory. Reread the config when the size or mtime of its files changes (the repo's own, the worktree's, global, system). Do not cache the config list when it has `include`/`includeIf`. Read `.spruce/config.toml` every time, as now.

Fall back to git, exactly as now, when spruce cannot be sure of the same result: a sparse worktree; an object format other than SHA-1; reftable; `GIT_DIR`/`GIT_INDEX_FILE`/`GIT_OBJECT_DIRECTORY` overrides; `.gitattributes` with filter/text/eol/ident/working-tree-encoding; `core.autocrlf` not false; `core.fileMode=false`; `core.symlinks=false`; `core.ignorecase=true`, or `core.precomposeunicode` with a non-ASCII name; a submodule or nested repository (gitlink); a split index, index v4 or an unknown extension; `force_git_reads(true)`. `journal::force_git_reads` (doc-hidden) now turns off both the in-process snapshot and the in-process ref update, so tests can compare the two paths.

Add a `--cm` mode to `crates/spruce-vcs-core/examples/journal_bench.rs` (it works with `--turns N` and `--git-reads`). It repeats what CM does and calls `Repo::open` again for every step. A turn = a `prompt` step with no snapshot + a `turn` step with a snapshot. A call = change one `.rs` file in the worktree, then a `tool` step with a snapshot and `exclude` (for example `target`). The default is 50 turns of 2 calls. It prints the median and p95 for turn and for call, the number of git processes per step, and the limits for the machine: Linux turn <= 11.2/12.5 ms, call <= 12.6/13.8 ms (median/p95); mac turn <= 21.0/32.6 ms, call <= 59.0/73.2 ms. It exits non-zero when a step fails.

Bounds: change only spruce-vcs, not CM. The event format, snapshots and journal refs, the JSON and the public structs (`Options`, `Identity`, `Adopt`, `Step`) stay the same. Do not touch the user's index or branch. Add a note under `## Unreleased` in CHANGELOG.md: what got faster, that CM needs no change, and which cases go through git.

Criteria:
- `tests/journal_turn_cost.rs` (counts processes with GIT_TRACE2_EVENT): in a usual repository a second `Repo::open` starts 0 git processes, a step with no snapshot 0, a step with a snapshot after a file edit 0. Update the existing test `a_turn_starts_at_most_three_git_processes` to the new limits. In each fallback case (sparse, attributes with filter, autocrlf, gitlink, after `git gc`) the steps are the same as through git.
- New `crates/spruce-vcs-core/tests/journal_snapshot_same.rs`: for each worktree state, the in-process snapshot tree equals the tree with `force_git_reads(true)`. The states: nested .gitignore with `!`, `**` and character classes; a tracked but ignored file; info/exclude; the executable bit; a symlink; empty folders and folders with only untracked files; a deleted file; a file changed in the same second with the same size; the step's `exclude`; `snapshot_ignore`; several steps in a row.
- `journal_record` tests in both crates: parallel writers to one session work as before (CAS, retry, no step lost).
- `journal_bench . --cm --turns 2` runs on this repository (in its temporary clone) and prints turn and call median/p95, git processes per step and the machine's limits.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `sh crates/spruce-vcs-py/run-tests.sh` all pass.
- «you check» [check: agent] `cargo run --release -p spruce-vcs-core --example journal_bench -- <CM clone at 1633c35aece6ef5d31c73bef229a3d049fff2e53> --cm` (on a Mac the clone is ~/GitHub/cm) shows turn and call median and p95 at or under the machine's limits. Put the mac numbers in the Report, and the Linux numbers if the Worker's machine is Linux. This line names the risk: on Linux the turn limit (<= 11.2 ms median) is tight.

## Files

- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/git.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/examples/journal_bench.rs`
- `crates/spruce-vcs-core/tests/journal_turn_cost.rs`
- `crates/spruce-vcs-core/tests/journal_snapshot_same.rs`
- `CHANGELOG.md`
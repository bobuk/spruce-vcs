Journal step from an existing tree: Step.tree

Add `pub tree: Option<String>` to `spruce_vcs_core::Step` (`crates/spruce-vcs-core/src/api.rs`). It is any git name that resolves with `<name>^{tree}`: a tree id, a commit id, or a ref such as `refs/cm/history/t/3`. The JSON step of `spruce journal record STEP|-` gets the field on its own, because `main.rs` reads it with serde into `Step`. A step with `tree` must behave like a worktree step for `journal`, `journal diff`, `restore --step`, `undo`, `why` and `serve`.

Criteria:
- `journal::SnapshotOf` (`crates/spruce-vcs-core/src/journal.rs`), or a type next to it, gets a second source: a ready tree instead of a directory. With `tree`, `append` does not call `snapshot_tree` and does not read the worktree's HEAD.
- With `tree` the event's branch is only `Step.branch`. Without `Step.branch` it is `null`, never `head_branch`, even when the worktree has a branch checked out.
- The snapshot commit's parent: when `tree` names a commit, it is that commit's first parent (none for a root commit). When `tree` names a bare tree, there is no parent.
- `changed` is computed against the previous step's tree, as now. When there is no previous step, a commit step compares with its parent commit's tree and a bare-tree step has `changed = true`. When the tree equals the previous step's tree, the previous snapshot is reused and `changed = false`, as now.
- `tree` together with `worktree` is a usage error (exit 2, kind `usage`). `tree` together with a non-empty `exclude` is a usage error too.
- A name that does not resolve to a tree (a missing object, a blob) is `Error::not_found("tree", ...)`, which gives `unknown_tree` and exit 2. Add `tree` to the list of `NotFound` kinds in the comment in `crates/spruce-vcs-core/src/error.rs`. After any of these errors the journal ref is unchanged.
- Library tests in `crates/spruce-vcs-core/tests/journal_record.rs`:
  - `step_tree_from_commits`: three commits with different trees are recorded as steps of one session with `tree` and `time`. `journal` lists them in order with those times. Each snapshot's tree equals its commit's tree. `journal_diff` of step 2 is exactly the diff of trees 1→2. Step 1 diffs against the commit's parent. `restore --step 2` in a worktree gives the tree of commit 2.
  - `step_tree_branch_only_from_step`: the branch equals `Step.branch`, and is `null` without it while a branch is checked out.
  - `step_bare_tree_has_no_parent`: `journal_diff` gives `from = None`.
  - `step_tree_errors`: covers `tree`+`worktree`, `tree`+`exclude`, a missing id and a blob id, each with the right kind and exit code 2, and the journal unchanged after each.
- CLI test `journal_record_step_tree` in `crates/spruce-vcs/tests/journal_record.rs`: run `spruce journal record --session S -` with `{"kind":"checkpoint","tree":"refs/...","time":...,"branch":...}` on stdin. `journal diff 2` and `restore --step 2` work as in the library test. A missing tree gives exit 2 and `error.kind = unknown_tree` in `--json`.
- Python: `journal_record(..., tree=None)` in `crates/spruce-vcs-py/src/lib.rs`. The `Step` literal at line 290 gets the field, and `spruce.pyi` gets the argument. Existing calls are unchanged. Test `test_journal_record_tree` in `crates/spruce-vcs-py/tests/test_spruce.py` records a step with `tree=<commit id>` and checks that its snapshot has that tree.
- Docs:
  - README, rows of `spruce journal record`: the `tree` field and the rule «`tree` or `worktree`».
  - `docs/json.md`: the input fields of the JSON step with `tree`, and the error `unknown_tree`.
  - `CHANGELOG.md`: it has no `## Unreleased` yet, so add one on top. It says `Step` has a new field `tree` and that CM builds `Step` with `..Default::default()`, so CM needs no change.
- Not in this Ticket: converting `refs/cm/history`, a release, new event fields, a `--tree` flag for `journal record --type`. No other public API, event format or worktree-step behaviour changes.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `sh crates/spruce-vcs-py/run-tests.sh` pass.

## Files

- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/error.rs`
- `crates/spruce-vcs-core/tests/journal_record.rs`
- `crates/spruce-vcs/tests/journal_record.rs`
- `crates/spruce-vcs-py/src/lib.rs`
- `crates/spruce-vcs-py/spruce.pyi`
- `crates/spruce-vcs-py/tests/test_spruce.py`
- `README.md`
- `docs/json.md`
- `CHANGELOG.md`
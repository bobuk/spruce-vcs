Sparse and partial checkouts: `spruce clone --path`, `spruce sparse`

What
- `spruce clone URL [DEST] --path DIR...`: partial clone (`--filter=blob:none --no-checkout`), cone-mode sparse
  checkout of the directories, then `read-tree -mu HEAD` (a plain switch from an empty index would carry the
  "deletions" over). `--json` adds `sparse`, `partial`, `missing`. Library: `setup::clone_paths` (`clone` delegates).
- `spruce sparse [list] | set DIR... | add DIR... | disable` (new module `spruce_vcs_core::sparse`): thin wrappers over
  `git sparse-checkout --cone`, paths relative to the root. `set` refuses with exit 4 (`dirty_outside`, paths in
  `--json`) when uncommitted or untracked files would be left outside the new cone; a file is refused
  (`not_a_directory`), a directory the tree lacks is allowed and reported in `missing`; `add` refuses in a full
  worktree (`not_sparse`) or over hand-written patterns (`not_cone`).
- New worktrees (`start --worktree`, `worktree add`, `agent run`) inherit the sparse paths (git copies them on
  `worktree add`); `--path DIR...` sets them, `--full` gives a full checkout (`--no-checkout` + set/disable +
  `read-tree -mu`). `branch::start_with` takes a `sparse::Checkout`; `start_from` keeps its signature (Inherit).
  `start` output has `sparse`.
- `status` shows the paths (`sparse` in `--json`, also when detached).
- Audit of the rest in a sparse worktree, and what was broken:
  - `commit`: `git add -A` exits 1 as soon as an untracked file exists outside the cone, so `spruce commit` failed.
    All `add` calls (commit, pull merge commit, `pull --continue`, `conflict take`, `restore --step`) now pass
    `--sparse`: the file is committed; skip-worktree files are left as they are (checked: no deletions staged).
  - journal snapshots: built in a private index that starts empty, so every file outside the cone was recorded as
    deleted, and `restore --step` / `undo` would then delete them from the branch. In a sparse worktree the snapshot
    now starts from a copy of the worktree's own index (mtime kept for racy-git), and that copy is not kept.
    The new test fails without this change.
  - `undo`: its own working-tree snapshot (`undo.index`) had the same problem; it now uses `journal::working_tree`.
    A path outside the cone (skip-worktree, not on disk) is taken at its index version instead of "deleted after the
    step"; deleting such a file goes through `git rm --cached --sparse`.
  - `why FILE:LINE` on a file not on disk failed (`git blame` cannot lstat it): it now reads `HEAD`.
  - Checked and unchanged: `pull`/`merge` (git's ort merge handles skip-worktree; a conflict outside the cone puts
    the file on disk, `add --sparse` takes it), `finish`, `merge` and stacks (trees only), `split` (`reset --keep`
    honours the cone), the lock-file driver (reads `merge-tree`/`archive` objects, lazily fetched in a partial
    clone), the code driver (temp files only), `diff`. `prepare.rs` needs no change: it only looks at top-level
    manifests, and cone mode always checks out top-level files.
- Skill text: one line on sparse worktrees. README (command reference, "Sparse worktrees" section), docs/json.md,
  CHANGELOG, SPEC §11.

Checked
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace --no-fail-fast`: all pass (49 test binaries ok, also after `spruce pull` of main); json-shapes snapshot updated for the
  added `status.sparse` field.
- New `crates/spruce-vcs/tests/sparse.rs` (4 tests, over a `file://` remote with `uploadpack.allowFilter`): clone
  `--path` (partial: missing blobs present, only the cone on disk), a full task cycle in the sparse worktree (a file
  written outside the cone committed, pull of a main change outside the cone, `why` on it, finish, merge: everything
  outside the cone intact on main), journal snapshot holds the full tree + `undo` + `restore --step`, `sparse
  add/set/disable` with the dirty refusal, inheritance / `--full` / `--path` for `start --worktree`, `worktree add`
  and `agent run`, nested cone (`lib/core` brings `lib/top.txt`, not `lib/extra`). Unit tests for cone matching and
  path normalization.
- Experiments with git 2.50 on the behaviours relied on (`add -A --sparse`, merges and conflicts outside the cone,
  `restore` over skip-worktree entries, `worktree add` copying sparse settings, git clearing skip-worktree when a
  file reappears).

Left
- `--shallow` is not implemented: `why` (blame back to the step that wrote a line), `verify` (every landing on
  main), merge bases for merges and stacks, and `revert` read history; a shallow clone would silently give wrong
  answers (blame stops at the boundary) or fail. The partial clone already leaves out file contents and keeps
  commits and trees.
- Paths are root-relative, not relative to the current directory.
- `restore --step` to a step before a pull reverts the pull's changes outside the cone in the index too (as in a full
  worktree, where they are reverted on disk); `undo` of steps spanning a pull writes those files back onto disk.
- In a partial clone, reading many files outside the cone (`why` on them, large merges) fetches blobs on demand and
  needs the network.
- Not tested: snapshots in a sparse worktree with `core.splitIndex` or `index.sparse` (sparse index) enabled, and
  git older than 2.50 (the minimum, 2.38, has `add --sparse` and copies sparse settings on `worktree add`).
  Python bindings do not expose `sparse`.
Journal snapshot no longer fails on an exclude that names an ignored path

Bug: a journal step with a snapshot and an `exclude` that names a path in `.gitignore` that exists on disk (`target/**`, `target`, `target/`) fails. The error is `git add -A --sparse -- :/ :(top,exclude)target/** …` → `The following paths are ignored by one of your .gitignore files: target`. Cause: `git add` without `-f` collects ignored paths that match the literal prefix of any pathspec, including `exclude` pathspecs (git dir.c `exclude_matches_pathspec`, builtin/add.c `add_files`). CM sends `snapshot_excludes` with every step, so every `tool`/`turn` snapshot in a Rust slot with a warm `target/` fails.

What to change:
- `crates/spruce-vcs-core/src/journal.rs`, `snapshot_tree` (the `args.extend(exclude…)` line): one helper builds each exclude pathspec. It strips a leading `./` and, for a literal path, a trailing `/`. It puts the first character in brackets and escapes the other glob characters of a literal path, so the pathspec has an empty literal prefix: `target/**` → `:(top,exclude)[t]arget/**`. A literal path `target` gives two entries, `[t]arget` and `[t]arget/*` (no `glob` magic, so `*` crosses `/`, and it matches the same paths as today). A path that starts with a glob character stays as it is. The built-in cache excludes (`:(top,exclude,glob)**/<name>/**`) stay as they are.
- `restore_to` in `journal.rs` (the internal `git add` before `git restore` when paths are given): do not pass paths that `git check-ignore` reports as ignored to `git add`. `git restore` still gets all paths.
- `commit <paths>` (`crates/spruce-vcs-core/src/ops/work.rs`) stays as it is: naming an ignored file there still fails with git's error, as in git.
- No `-f`, no `advice.*`, no dependence on git config. The public API (`Step`, `SnapshotOf`, JSON) does not change, so no CHANGELOG note is needed. No release.

Criteria:
- New test `ignored_excludes_snapshot` in `crates/spruce-vcs-core/tests/journal_record.rs`. It makes a repository with `.gitignore` `target/` and `node_modules/` and files in `target/`, `node_modules/` and the nested `a/target/x`. It calls `Repo::journal_record` with `exclude`, first one at a time, then all together: `target/**`, `**/target/**`, `target`, `target/`, `./target`, `node_modules/**`. Every step is `Ok`. The snapshot tree has no `target/`, `node_modules/` or `a/target/` and does have the normal files. One more step excludes a literal directory that is not ignored (like `secret`), and its contents are not in the snapshot. `Repo::restore_step` returns the step's tree. The test fails before the fix with `ignored by one of your .gitignore files`.
- New test `ignored_excludes_snapshot` in `crates/spruce-vcs/tests/journal_record.rs` runs the same scenario through the CLI (`spruce journal record --json -`, `spruce restore --step N`), plus `spruce restore --step N target`, which succeeds.
- `excluded_paths_are_in_no_snapshot` and the `undo` tests (`restore_step_only_some_paths`) stay green.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` are green.
- «you check» [check: person, утечка секретов в снимок] Risk: secrets. The change rewrites the excludes that keep files such as secrets out of journal snapshots; you accept that the new form keeps every excluded secret out of a snapshot as before.

## Files

- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/tests/journal_record.rs`
- `crates/spruce-vcs/tests/journal_record.rs`
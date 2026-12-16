Fewer git processes on the CM slot-repeat path (meta::write through Odb, Git::rev from ref files)

Goal: on the path CM runs when it reuses a slot and writes the branch record, spruce-vcs-core starts at most 3 git processes instead of about 11. The public API stays the same. CM pins spruce-vcs-core =0.4.0 and builds Options, Identity and Adopt as struct literals, so do not add fields to them or change their signatures.

The sequence CM runs (cm-git/src/spruce.rs at CM e8b6de4c, write_adopt):
- Repo::open with Main::Local and an Identity;
- meta::read of a branch record that does not exist yet;
- local_head (twice), Git::rev of the base;
- meta::write of a new record;
- Repo::update_local (one `update-ref --stdin`);
- prepare::detect on the work tree.

Changes:
1. `Git` gets a private, optional handle to the `Odb` that Repo::open already builds (repo.rs:171-172). There is one only when the repository is sha1 and git_env sets neither GIT_OBJECT_DIRECTORY nor GIT_INDEX_FILE. `Git` keeps its public API.
2. `meta::write` / `meta::write_with` (meta.rs) write the two blobs, the tree and the commit through that Odb.
   - Use the git path as now (`hash-object`, `mktree`, `commit-tree`) when there is no Odb, or when the repository wants signed commits (commit.gpgsign / a signing key in the repository's git config).
   - Find the signing setting without starting a git process per write. It is fine to read it once in Repo::open, or from the config files.
   - The commit's author, committer and message are the same as `git commit-tree` gives today.
   - The record format (branch.toml, description.md, carried-over extra files) does not change.
3. `Git::rev` (git.rs:95), for a full ref name under refs/heads/, refs/remotes/ or refs/spruce/:
   - reads the loose ref file in the common git dir, then packed-refs;
   - when the ref is in neither, it does not exist (no git process);
   - follows symbolic refs or falls back to `rev-parse` for them;
   - uses `rev-parse` as now for anything else (HEAD, short names, `x^`, ids), and when the repository uses reftable (extensions.refStorage) or is not sha1.
   - The result is the same commit id that `rev-parse --verify -q <ref>^{commit}` gives.
4. New test `crates/spruce-vcs-core/tests/slot_repeat.rs`:
   - It runs the CM sequence above in a temporary clone and counts git processes. To count, set `GIT_TRACE2_EVENT` to a file through `Options.git_env` and count the `start` events.
   - Work under GIT_CONFIG_GLOBAL=/dev/null and do not depend on the user's git config.
5. New example `crates/spruce-vcs-core/examples/slot_repeat.rs`:
   - It runs the same sequence N times (default 50) in a temporary clone.
   - It prints the median, the p95 and the git process count per repeat.
6. `CHANGELOG.md`: add `## Unreleased` above 0.4.0.
   - Say the slot-repeat path starts fewer git processes and that CM must change nothing but the version.
   - Add one tip for CM: its publish step (remote get-url + rev-parse + push) and the second local_head in write_adopt cost git processes of their own.

Criteria:
- `cargo test -p spruce-vcs-core --test slot_repeat` passes, and the test asserts:
  - at most 3 git processes per repeat (Repo::open: rev-parse and config; update-ref);
  - a record written by the new path reads back equal through `Repo::branch`;
  - its commit id gives `commit` from `git cat-file -t`;
  - with commit.gpgsign set in the repository config, the record commit goes through `git commit-tree` (seen in the trace);
  - in a reftable repository the result is the same. Skip this case when the installed git cannot create reftable.
- The existing tests of spruce-vcs-core and spruce-vcs pass unchanged, `spruce verify` tests included.
- `cargo run --release -p spruce-vcs-core --example slot_repeat` runs and prints the median, the p95 and the process count.
- The report gives the process count and the example's median and p95 before the change (on the base commit) and after it, and names the machine (macOS if the Worker runs there). It also lists what is left to CM: lease and publish.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` are green.
- «you check» [check: agent] [cost: 30 min, needs a spruce release, a version bump in CM and the oranges.team machine] Once the spruce release and the CM version bump are done, run `cargo xtask vcs-bench --rev e8b6de4c78803202ae19da66e2554390e8a87c9f --linux` (oranges.team) and `--here` (mac) in the CM repository. Read the «slot repeat» row: on both machines spruce is within 20% or 5 ms of jj, by median and by p95.

## Files

- `crates/spruce-vcs-core/src/git.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/tests/slot_repeat.rs`
- `crates/spruce-vcs-core/examples/slot_repeat.rs`
- `CHANGELOG.md`
slot::reuse: повтор слота в режиме spruce за ≤3 процесса git, плюс замер

Add a new public module `spruce_vcs_core::slot` (crates/spruce-vcs-core/src/slot.rs, registered in lib.rs) with a request struct that has `Default` and a function `slot::reuse`. In spruce mode it does the whole repeat of a CM slot. Today CM 1633c35 does this with `release_branch` + `reuse_slot` + `spruce_life::run_started`, about 12 git processes. Only add code: `Options`, `Identity`, `Adopt` and the existing public functions do not change, and JSON only gains fields. Do not touch CM code.

What `slot::reuse` does:
- Frees the branch in other slots by reading `<common>/worktrees/*/HEAD`.
- Finishes an unfinished merge, rebase, cherry-pick or revert, found from files. git runs only when such an operation is there.
- Sets the branch to `start`, and makes the index and the files match `start`.
- Removes untracked and ignored files except the `keep` paths. Options are passed explicitly (`clean --force --force`, so `clean.requireForce` does not matter); nothing depends on the user's git config.
- Writes the branch record the same way cm-git `write_adopt` writes it (see tests/slot_repeat.rs).
- In the usual case it starts at most 3 git processes and does not call `Repo::open`. Guide: `update-ref --stdin` for the branch and the record, `reset --hard`, `clean`.
- Where files cannot give a sure answer (reftable, SHA-256, `GIT_DIR` or other `GIT_*` in the environment, signing), it falls back to git with the same result.

Criteria:
- New test crates/spruce-vcs-core/tests/slot_reuse.rs. A slot goes through the old CM path (the git commands of `release_branch`, `reuse_slot`, writing the record), and a twin slot goes through `slot::reuse`. Afterwards both have the same HEAD, branch, files, branch record, and empty `git status --porcelain --ignored` (except `keep`). Cases: plain repeat, unfinished merge, unfinished rebase, branch checked out in another slot, untracked and ignored files, `keep` paths, branch already exists.
- The same test counts git processes through `GIT_TRACE2_EVENT`: at most 3 in the usual case. With reftable (skip when git does not support it) and with `commit.gpgsign` set, the result equals the git path.
- Tests run under `GIT_CONFIG_GLOBAL=/dev/null` and `GIT_CONFIG_NOSYSTEM=1`, and pass on Linux, where file times compare to the second.
- New example crates/spruce-vcs-core/examples/slot_reuse_bench.rs: `cargo run --release -p spruce-vcs-core --example slot_reuse_bench -- <repo> [--runs N]`. It clones `<repo>` into a temp folder, makes `cm/*` branches, worktree slots and a local bare remote. Then it runs both paths: the old CM 1633c35 sequence (`worktree prune/list`, settle, `switch --force -C`, `clean -dxff`, the hook's `git config` x2, `rev-parse`, `config -l`, `update-ref`, `remote get-url`, push of the record to the bare remote) and `slot::reuse`. For each step it prints the median, the p95 and the number of git processes.
- `CHANGELOG.md` under `## Unreleased` describes `slot::reuse`: its fields, what it does, how many git processes it starts, and the example's Linux numbers. A separate note says what CM must change: in spruce mode, replace `release_branch` + `reuse_slot` + `spruce_life::run_started` with one call. Hooks and the slot's signing stay with CM. Advice for CM: the push of the record can wait until `ready`, because `ready` publishes the record anyway.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` are green.
- «you check» [check: agent] Run `cargo run --release -p spruce-vcs-core --example slot_reuse_bench -- <clone of the CM tree>` (Linux, and mac when the Worker is on one) and put its output in the Report: the step breakdown of the old path and the median/p95 of `slot::reuse`. Target: new path ≤25 ms median on Linux (jj is 20.7 ms).
- «you check» [check: agent] Risk of the Request: from the example's breakdown, see whether most of the old path's time is the git steps that `slot::reuse` replaces, or CM's hooks and config that it does not replace. If it is the second, the Report says so plainly and gives the numbers.

## Files

- `crates/spruce-vcs-core/src/slot.rs`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs-core/tests/slot_reuse.rs`
- `crates/spruce-vcs-core/examples/slot_reuse_bench.rs`
- `CHANGELOG.md`
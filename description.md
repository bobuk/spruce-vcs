Красное в main на Linux: fsmonitor a_commit_that_wrote_the_index_is_not_run_again

The test `fsmonitor a_commit_that_wrote_the_index_is_not_run_again` is red in main on the Machine oranges (Linux), on commit f05f3d7b175d93f02c939803fb0803542a209cf7.

Runs on that Machine saw it red, then ran it alone on main: red there too. Until it is fixed, those Runs do not count it as theirs.

Test command: `cargo test --test fsmonitor -- a_commit_that_wrote_the_index_is_not_run_again --exact`

Criteria:
1. `cargo test --test fsmonitor -- a_commit_that_wrote_the_index_is_not_run_again --exact` passes on Linux.
2. The test still checks what it checked: fix the cause, not the test.

Output on main:

```text
test git::tests::packed_sha256_refs_are_left_to_git ... ok
test git::tests::a_ref_packed_after_the_reader_was_made_is_found ... ok
test redact::tests::idempotent ... ok
test redact::tests::env_files_and_extra_patterns ... ok
test redact::tests::leaves_code_and_prose_alone ... ok
test git::tests::packed_sha1_refs_are_read ... ok
test redact::tests::tokens ... ok
test redact::tests::assignments_and_headers ... ok
test oplog::tests::head_branch_from_files_agrees_with_git ... ok
test lockmerge::tests::configure_git_dir_writes_the_four_keys_bare_and_not_and_again_changes_nothing ... ok

test result: ok. 46 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

     Running tests/api.rs (/home/bobuk/cm/eed9eca0/train/r10.build/target/debug/build/spruce-vcs-core/4cd87d9e3858e674/out/api-4cd87d9e3858e674)

running 8 tests
test every_exit_code_has_a_kind ... ok
test repo_is_send_and_sync ... ok
test trailers_name_branch_head_and_lander ... ok
test local_main_without_remote_compare_and_swap ... ok
test library_default_pushes_no_journal ... ok
test branch_merged_wants_a_commit_on_main ... ok
test two_identities_in_two_threads ... ok
test branch_ready_and_merged_retry_when_the_metadata_moves ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.27s

     Running tests/configure_git_dir.rs (/home/bobuk/cm/eed9eca0/train/r10.build/target/debug/build/spruce-vcs-core/2d4d4639234e2086/out/configure_git_dir-2d4d4639234e2086)

running 1 test
test lockmerge_configure_git_dir_with_relative_git_dirs ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s

     Running tests/fsmonitor.rs (/home/bobuk/cm/eed9eca0/train/r10.build/target/debug/build/spruce-vcs-core/49b6a87b0dfea368/out/fsmonitor-49b6a87b0dfea368)

running 7 tests
test network_commands_never_use_fsmonitor ... ok
test auto_turns_it_on_for_big_repositories_only ... ok
test prune_stops_the_daemon_of_a_worktree_it_removes ... ok
test a_stuck_daemon_is_stopped_and_the_read_runs_again_without_it ... ok
test a_commit_that_left_no_trace_runs_again ... ok
test a_commit_that_wrote_the_index_is_not_run_again ... FAILED
test without_fsmonitor_a_slow_command_is_waited_for ... ok

failures:

---- a_commit_that_wrote_the_index_is_not_run_again stdout ----

thread 'a_commit_that_wrote_the_index_is_not_run_again' (2582462) panicked at crates/spruce-vcs-core/tests/fsmonitor.rs:103:67:
called `Result::unwrap_err()` on an `Ok` value: "ok"
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    a_commit_that_wrote_the_index_is_not_run_again

test result: FAILED. 6 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s

error: test failed, to rerun pass `-p spruce-vcs-core --test fsmonitor`
```
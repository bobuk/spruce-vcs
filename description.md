Enforce readiness and review policy across merge entry points

Implement one merge policy in spruce-vcs-core and use it from the CLI, Repo::branch_merge, merge_in, merge_stack, the viewer and Python merge.

- On every attempt after refresh and applicable PR sync, compare ready_head with the actual head_to_land result, including explicit MergeOpts.head and local mode. Read review.toml from the same metadata commit using review::read_at. Recheck after a retry changes the inputs.
- Replace Review::open_request's ready-based dismissal. The last non-comment verdict on the selected head blocks landing when it is RequestChanges. Comments and repeated ready cannot dismiss it. A later approval clears it. A new head needs fresh readiness. Keep review, status and viewer displays consistent.
- Add [merge].required_approvals to repository config and its generated example, default 0. Reject negative and non-integer values. Personal config cannot lower the repository threshold. Count distinct Comment.author values whose latest non-comment verdict on that head is Approve, including existing synced PR reviews. Preserve old config and record compatibility.
- Return typed merge_policy errors with exit 9. Report every applicable blocker with branch, head, actual and required approvals, stable JSON identifiers not_ready, changes_requested and missing_approvals, and separate actionable hints. Suggest spruce ready on the target branch, spruce review <branch> and spruce finish after fixes, or spruce review <branch> --approve by a reviewer. Preserve successful JSON fields, conflict 5 and network 6. Dry runs enforce the same policy. Neither refusal nor preview moves main, deletes the branch or records a landing.
- Preflight every open branch from stack::chain before landing the first branch with safe mode both on and off. Recheck each landing bottom up. Keep existing safe checks. Show blockers beside the viewer merge action, revalidate on POST and direct overrides to the CLI.
- Add --override <reason> and explicit optional Rust and Python parameters, including stack propagation and Python type hints. Reject empty, whitespace-only and multiline reasons. Bypass only the three policy conditions. Persist the reason and bypassed conditions in each affected task's landing metadata, readable after branch deletion. Show them in JSON and dry-run previews without writing a preview record. Preserve conflicts, branch state, expected main/tree, locks and safe mode. Ensure Python cannot perform a real stack landing when dry_run is requested.
- Keep branch_merged as registration after an external landing. Add a temporary-repository CM train regression covering branch_adopt, branch_ready, Repo::update_local, branch_merged and verify, following examples/train_bench.rs and examples/cm_row/mod.rs. Report the result and where CM must enforce policy before moving main if needed. Do not change CM, require GitHub, add reviewer identities, protect main on a server or run project checks during merge.
- Add focused integration targets named merge_policy in core and CLI and test_merge_policy.py in Python. Automatically cover missing, stale and pushed heads, default success, repeated ready and comments after a change request, approval and new-head recovery, thresholds 0/1/2, duplicate authors, verdict changes, stale and synced reviews, malformed and weakened config, multiple blockers and hints, JSON compatibility, exit codes and unchanged refs/records. Exercise successful and refused Rust, CLI, Python and viewer POST paths, explicit/local heads, retry changes, blocked upper branches and successful stacks in both safe modes, valid and invalid overrides, durable per-branch audit data, preview immutability and non-bypassable safeguards. Use temporary repositories and mock PR data. Update existing merge fixtures and replace the old same-head ready dismissal assertion in tests/review.rs. Keep tests of unrelated failures exercising their original failure paths.
- Update CLI help, SPEC.md, docs/json.md, the configuration example and CHANGELOG.md under Unreleased, including Rust API compatibility guidance for CM. Add help and documentation assertions to the focused CLI target.

## Files

- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/review.rs`
- `crates/spruce-vcs-core/src/ops/review.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/pr/sync.rs`
- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/error.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs-web/src/review.rs`
- `crates/spruce-vcs-web/src/pages.rs`
- `crates/spruce-vcs-py/src/lib.rs`
- `crates/spruce-vcs-py/spruce.pyi`
- `crates/spruce-vcs-core/tests/merge_policy.rs`
- `crates/spruce-vcs-core/tests/merge_api.rs`
- `crates/spruce-vcs-core/tests/api.rs`
- `crates/spruce-vcs-core/tests/safe.rs`
- `crates/spruce-vcs-core/tests/pr.rs`
- `crates/spruce-vcs/tests/merge_policy.rs`
- `crates/spruce-vcs/tests/review.rs`
- `crates/spruce-vcs/tests/stacks.rs`
- `crates/spruce-vcs/tests/e2e.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `crates/spruce-vcs/tests/safe.rs`
- `crates/spruce-vcs/tests/pr.rs`
- `crates/spruce-vcs-py/tests/test_merge_policy.py`
- `crates/spruce-vcs-py/tests/test_spruce.py`
- `.spruce/config.toml`
- `SPEC.md`
- `docs/json.md`
- `CHANGELOG.md`
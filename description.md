Require path owner approvals for the exact changes landing on main

Extend the shared merge policy from mergepolicy#01 (decision d-0035). Keep the existing review records and general approval rules. Add the following automatic acceptance tests in temporary repositories.

- Parse .spruce/owners from the main commit immediately before each landing. Support root-relative patterns, directories, *, **, ?, blank lines, comments and last matching rule wins. Default to one approval. Reject nonpositive thresholds and thresholds exceeding the number of distinct owners. Accept CODEOWNERS lines directly and expand include .github/CODEOWNERS in place from the same main tree. An ownerless CODEOWNERS rule clears protection. Fail closed with source file and line for invalid rules, missing includes, unsupported syntax and unresolved @org/team. CODEOWNERS alone has no effect.
- Match full spruce identities, exact email addresses and @login against synced github:@login. Count each reviewer once per path, using their latest non-comment verdict and existing review ordering. Test duplicate identities, outsiders, changed verdicts and comments. General and path thresholds both apply and may share an approval.
- In ops/merge.rs compare main_old with the actual merged_tree result on every attempt. Cover additions, edits, mode and type changes, deletions and both sides of renames with different owners. Branch edits to rules apply only to subsequent landings. Recompute after main moves.
- For each protected path prove the reviewed change was present in Comment.head relative to its applicable base and matches the final object and mode or an actual deletion. Absence alone cannot prove deletion. Reject unverifiable reviews. Test that unrelated edits preserve approval while protected edits and different automatic merge results require fresh approval. Preserve the existing head-based general policy.
- Share evaluation across Repo::merge_blockers, Repo::branch_merge, merge_in, normal and local CLI merges, explicit heads, --dry-run, --stack, Python and viewer POST. Preflight the full projected stack before moving any ref and recheck each step. A missing approval at the top must prevent partial landing. Return a distinct owner blocker under merge_policy, exit 9. Restrict --override to not_ready, changes_requested and missing_approvals. Test refusal and success after approval through each entry point, unchanged main and branch refs on refusal and dry runs, and revalidation after the viewer page was loaded.
- Show protected paths, eligible owners, valid and stale approvals, remaining counts, possible approvers and spruce review <branch> --approve in status, branch HTML and merge diagnostics. Show requirements before ready, including satisfied paths. Do not describe every alternative as mandatory or suggest override for owner blockers. Add equivalent JSON data without removing existing fields. Assert text, HTML, status JSON, dry-run success and refusal JSON and compatibility with existing JSON shapes.
- Bind the landing record to the exact review metadata commit evaluated at landing. In landing::verify use each landing's first-parent rules, actual tree delta and pinned review evidence. Report commit and paths for bypassed or unverifiable protected changes, including external landings. Keep branch_merged as registration only. Test valid landings after branch deletion, missing evidence, later approvals, subsequent rule changes, history before protection and the existing CM flow without .spruce/owners.
- Correct SPEC.md §8 and related statements, README.md, CLI and binding guidance and docs/json.md. Document syntax, CODEOWNERS compatibility and limits, client enforcement versus server write access, override limits, evidence and additive JSON fields. Add documentation assertions against tested examples and field names. Record public API compatibility implications under CHANGELOG.md Unreleased where required by AGENTS.md. No CM changes, network team lookup, server authorization or new review type.
- Create the path_owners core and CLI integration targets, viewer library tests named with path_owners and test_path_owners.py for the focused checks below.
- «you check» [open: file SPEC.md] [check: person, payment risk flagged by payments] Confirm that /payments/ is only an example of a protected directory and that the change introduces no payment operation or financial authorization.

## Files

- `crates/spruce-vcs-core/src/owners.rs`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs-core/src/policy.rs`
- `crates/spruce-vcs-core/src/review.rs`
- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/landing.rs`
- `crates/spruce-vcs-core/src/safe.rs`
- `crates/spruce-vcs-core/tests/path_owners.rs`
- `crates/spruce-vcs-core/tests/merge_policy.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/tests/path_owners.rs`
- `crates/spruce-vcs/tests/merge_policy.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `crates/spruce-vcs-web/src/pages.rs`
- `crates/spruce-vcs-web/src/review.rs`
- `crates/spruce-vcs-web/src/lib.rs`
- `crates/spruce-vcs-py/src/lib.rs`
- `crates/spruce-vcs-py/spruce.pyi`
- `crates/spruce-vcs-py/README.md`
- `crates/spruce-vcs-py/tests/test_path_owners.py`
- `SPEC.md`
- `README.md`
- `docs/json.md`
- `CHANGELOG.md`
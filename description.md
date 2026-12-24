Close landed GitHub PRs with durable retries and preserved authorship

Implement PR completion in spruce after autoland r402, verified Done. Keep one Ticket because publication, retry, cancellation and attribution share the landing identity.

Grounding and decisions:
- Extend the existing pr module and Gh adapter. ops/merge.rs::landing currently includes published-branch deletion in the atomic push; change that behavior for PR tasks. Preserve deletion for tasks without PRs and preserve local worktree cleanup.
- Extend existing co_authors/trailers_of rather than adding another attribution mechanism. Current co_authors covers commit authors but not a distinct PR author.
- Keep CM responsible for its own PR completion. The inspected CM code in crates/cm-api/src/github/fixed.rs offers completion after Done or deploy and writes only after the person's Close action; it uses spruce pr reply followed by gh pr close. CM's pr_work.rs obtains trailers through pr_trailers. Record this boundary in the report and docs; change only spruce.

Live experiment, before implementation:
Use the already authorized gh login and temporary clones of only bobuk-io/spruce-pr-lab and its fork bobuk/spruce-pr-lab. Create one PR into the upstream main from an upstream branch and one from the fork. Land each as one squash commit using the current spruce binary. Record PR URLs, source repositories/branches/head SHAs, actual published main SHAs, and PR state immediately after main publication. Separately delete only the upstream test source branch and record the resulting PR state. Confirm the fork branch remains. Do not delete either repository, change visibility, touch other remote repositories, install the binary, or push this CM checkout. Record observations before changing implementation; do not infer GitHub behavior from the mocks.

Implementation and automatic acceptance criteria:
1. After confirmed publication of main, validate the associated PR's host, repository, number, target branch, source identity and landed head. For an unchanged open PR, publish one short comment linking its actual squash commit in main, then close that PR. Cover ordinary merge and the agent landing path introduced by autoland. Closed or GitHub-merged PRs receive no completion comment or close request. A changed head, wrong repository/number or different target remains untouched with an explanation.
2. Save pending completion durably in the clone, keyed by task, PR identity, landed PR head and squash commit. It must survive process failure around publication and completion. A later network merge retries pending work; spruce pr sync TASK also retries it for an already merged task. GitHub failure leaves main published and produces a warning with the exact retry command. Use gh authentication without storing tokens or adding a service.
3. Before every retry, revalidate current task metadata, the landing in published main, configuration and PR state. Serialize completion attempts across processes and worktrees sharing the clone. Mark comments with a stable PR-and-landing identifier and search existing comments before posting, including pagination. Losing the response after GitHub accepted a comment, failure between comment and close, process restart, and concurrent/repeated retries must yield exactly one completion comment. Validate ownership before editing a marked comment.
4. A cancelled publication attempt cannot later close a PR. Integrate cancellation with the existing revert workflow: preparing a revert is not a published cancellation. When the cancelling commit is published, cancel obsolete pending closure; if spruce already commented, edit only its own comment to explain cancellation and link the cancelling commit. Persist failed corrections for retry. Do not edit other comments or reopen a PR. A later landing of the same task has a new commit identity and cannot reuse stale closure state. Test cancellation before completion, after a comment, after closure, during an uncertain response, and across restart.
5. Add project settings pr.close_after_merge = true and pr.delete_branch_after_merge = false with backward-compatible defaults. Disabling closure suppresses landing comments and closure, including queued retries; it must not prevent correction of an already published false landing comment. Preserve PR source branches by default. With explicit deletion permission, delete only after closure, only in the same repository and only if the exact source branch still has the landed head. Protect forks, unrelated same-named branches and newly advanced heads with an expected-head guard. Branch deletion failures remain retryable without another comment.
6. No GitHub writes from dry-run, local_only/local-main landing, refused publication, cancelled attempts, branch_merged or pr_trailers. CM-recorded landings must not acquire automatic completion merely through later pr sync or another task's merge. Test that CM retains sole ownership of its completion comment and close action. Preserve existing non-PR remote branch deletion and local cleanup behavior.
7. Preserve PR and Co-authored-by trailers, the fork PR author's identity and commit authors without duplicates, including a PR author absent from the commit authors, hidden email and failed final sync. Cache enough GitHub identity data during adoption/sync to support those cases. Preserve human/agent landing attribution and responsible-person records. Keep existing public API compatibility; document any necessary public change under CHANGELOG.md Unreleased with the CM migration required. JSON output only gains fields.
8. Create focused offline integration targets crates/spruce-vcs-core/tests/pr_close.rs and crates/spruce-vcs/tests/pr_close.rs. Use temporary homes/repositories, local bare remotes and a stateful fake gh with request logs, failure injection and process barriers. Cover criteria 1–7, exact comment counts/content, remote refs, metadata, restart and concurrent behavior. The CLI target covers merge, the autoland agent path, merged-task pr sync, warnings and retry commands. Include executable configuration/default and documentation-example assertions. Adapt existing PR tests where their request counts change; retain existing attribution and non-PR regressions.
9. Update SPEC.md and command/GitHub/configuration documentation for both settings, retry triggers, cancellation, branch retention/deletion, and CM ownership. Add pr to the CONFIG allowlist in crates/spruce-vcs/tests/quickstart/reference.rs and retain its checks of documented defaults, commands, examples and links. Extend JSON contract scenarios where new output needs coverage, document additive fields in docs/json.md, and update tests/snapshots/json-shapes.json only for intentional additive changes. Both quickstart reference tests and json_shapes must pass. Run cargo fmt --all before final verification; the checks field enforces formatting with --check, workspace clippy and scripts/test_changed.py. Run only focused tests while working; never the full suite.

Live verification after implementation:
The Worker repeats the authorized experiment with the built binary and two new PRs in the same two repositories. Both PRs must end closed with exactly one spruce comment linking the respective published squash commit; a repeated pr sync adds no comment. Default behavior preserves both source branches. Record separate evidence for the deliberate upstream test-branch deletion, without presenting it as default behavior. Keep the live experiment outside Ticket check commands and CI. Report URLs, original heads, main commits, comment counts, branch states, before/after observations and the inspected CM completion boundary. Report in English as What / Checked / Left; unavailable live evidence is unfinished verification.

- «you check» [check: agent_account] [open: url https://github.com/bobuk-io/spruce-pr-lab] Read the Worker's before/after evidence and verify it through read-only gh queries: PR heads and published squash commits match the report, both post-change PRs are closed with exactly one spruce completion comment each, and recorded repeated sync did not add comments. Check the recorded default branch retention separately from deliberate upstream test-branch deletion. Confirm both authorized repositories remain private and present, the fork source branches remain, and the experiment's recorded remote-write targets are confined to bobuk-io/spruce-pr-lab and bobuk/spruce-pr-lab. Use an isolated temporary home with only the required gh login material; do not create PRs, publish, close, delete, or run write-capable pr sync during this read-only check. The Worker performs the preauthorized writes during the experiment above and supplies their evidence.

## Files

- `crates/spruce-vcs-core/src/pr/close.rs`
- `crates/spruce-vcs-core/src/pr/mod.rs`
- `crates/spruce-vcs-core/src/pr/data.rs`
- `crates/spruce-vcs-core/src/pr/gh.rs`
- `crates/spruce-vcs-core/src/pr/sync.rs`
- `crates/spruce-vcs-core/src/pr/cmd.rs`
- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/ops/revert.rs`
- `crates/spruce-vcs-core/tests/pr_close.rs`
- `crates/spruce-vcs-core/tests/pr.rs`
- `crates/spruce-vcs/tests/pr_close.rs`
- `crates/spruce-vcs/tests/pr.rs`
- `crates/spruce-vcs/tests/quickstart/reference.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `crates/spruce-vcs/tests/snapshots/json-shapes.json`
- `SPEC.md`
- `docs/github.md`
- `docs/configuration.md`
- `docs/commands.md`
- `docs/json.md`
- `CHANGELOG.md`

## Plan check notes

A check of the plan found these problems before it was applied. Fix each one in your work: add the test a check filter points to, fix a check line, close the gap it names. In your Report add `## Plan check notes`: one line per note, what you did with it.

- Ticket 0 misses the existing `spruce op undo` merge-cancellation path in `oplog.rs` (which already records `BranchMeta.reverted` and reopens the task for re-landing)
- Ticket 0 (Close landed GitHub PRs with durable retries and preserved authorship): Clarify cancellation across both `spruce op undo` (`crates/spruce-vcs-core/src/oplog.rs`, which already lands a revert via `revert_on_main`, writes `BranchMeta.reverted`, and reopens the task for a second landing) and `spruce revert` (`crates/spruce-vcs-core/src/ops/revert.rs` + `ops/merge.rs`), reuse `BranchMeta.reverted` instead of adding a second revert-tracking/reopen path, and add `crates/spruce-vcs-core/src/oplog.rs` (and `crates/spruce-vcs/src/main.rs` if `op undo` runs `gh` directly) to `files`.
- Ticket 0 (Close landed GitHub PRs with durable retries and preserved authorship): the «you check» line «Read the Worker's before/after evidence and verify it through read-only gh queries: PR heads and published squash commits match the report, both post-change PRs are closed with exactly one spruce completion comment each, and recorded repeated sync did not add comments. Check the recorded default branch retention separately from deliberate upstream test-branch deletion. Confirm both authorized repositories remain private and present, the fork source branches remain, and the experiment's recorded remote-write targets are confined to bobuk-io/spruce-pr-lab and bobuk/spruce-pr-lab. Use an isolated temporary home with only the required gh login material; do not create PRs, publish, close, delete, or run write-capable pr sync during this read-only check. The Worker performs the preauthorized writes during the experiment above and supplies their evidence.» has a sign-in in it, so the agent does not check it: mark it `[check: person, <why not the agent, one line>]`, and write its objective part, when it has one, as a line of its own.
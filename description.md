Let authorized agents finish and land verified work by default

Use the shared merge policy from mergepolicy#01. Keep CM's merge train and existing public API compatible.

- Write `[merge] agent = true` on first init of a new project only. Missing means manual landing with migration guidance. Explicit false means manual landing without that suggestion. Repeated init and upgrades preserve existing projects. Show the mode, eligibility and blocking reason in status text and JSON. Neither personal settings nor branch edits can grant permission.
- Add `spruce merge <task> --agent <email>` and an equivalent core entry point. Authorize against the accepted main configuration and resolve the exact registered agent email using people.toml from main with the existing local fallback. Reuse Person.on_behalf_of and People::sponsor for role agent. Require a registered person as sponsor. Explain missing registration or sponsorship without assigning either automatically. Preserve person and external_agent behavior.
- Enforce authorization and the existing readiness, review and approval policy against the actual head being landed, including retries, dry-run, stack and library calls. Reject agent overrides and self-approval as a bypass. Refusals leave main unchanged and work open. Preserve public struct literal compatibility and existing JSON fields.
- Record the agent in merged_by and Spruce-Merged-By even under a human local identity. Persist the agent landing method and sponsor in task metadata and commit trailers. Expose both in verify text and JSON. Evaluate versioned permission and sponsorship against main immediately before each landing. Preserve local policy fallback and document its historical limits. Retain agent_landed and no_sponsor diagnostics where applicable. Read old records and preserve CM train attribution.
- Update the shared instructions and installation/update paths for Claude Code, Codex, Gemini CLI and Cursor. Resolve each project's mode on every task, including global installations. Explain the human-owned registration step. In agent mode read status and review, prepare the description, run project checks, finish with --desc-file and merge with --agent for the checked head. In manual mode stop at finish. Inside CM Runs follow CM instructions and leave landing to the train. Keep finish, Stop hooks and branch pushes from landing automatically. Spruce itself never runs project checks or stores check results.
- Instruct agents to fix failed checks, conflicts and requested changes, then repeat checks and finish. Invalidate checks when the head changes. Stop with an open task, reason and next step when approval, a human decision or an unavailable check blocks progress. Reconcile actual landing and remote state before retrying failed delivery. Report success only after confirming the main commit. Respect local-main mode.
- Update agent run, finish, merge, status, revert and verify help and hints, README.md, SPEC.md, docs/ci.md, docs/json.md, configuration and people examples, and CHANGELOG.md under Unreleased. Explain migration, instruction reinstallation, CM compatibility and the CM Run exception. Keep this repository's existing permissions unchanged.
- Create core and CLI autoland integration test targets using isolated temporary repositories, homes and local remotes. Cover new, missing, true and false settings, repeated init, privilege escalation attempts, missing and invalid identities and sponsors, dry-run, stack and direct library calls. Assert no main movement or closure on refusal. Verify exactly one remote landing of the checked head, local-main behavior, metadata and trailer attribution, historical policy changes, self-authorizing branches, legacy records, person and external_agent regressions.
- Exercise the installed instructions with a simulated agent and controllable checks against the real CLI. Assert command order and outcomes for failed checks, conflicts, requested changes, changed heads, missing approvals and failed pushes, including recovery without duplicate landing or premature success. Check manual and CM behavior, finish and Stop hook isolation, installation and updates for all four clients, global use across projects, help, migration examples and documentation. Update JSON shape snapshots and conflicting legacy assertions.

## Files

- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/people.rs`
- `crates/spruce-vcs-core/src/policy.rs`
- `crates/spruce-vcs-core/src/ops/setup.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/ops/branch.rs`
- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/ops/revert.rs`
- `crates/spruce-vcs-core/src/ops/history.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/landing.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/agent.rs`
- `crates/spruce-vcs/src/run.rs`
- `crates/spruce-vcs-core/tests/autoland.rs`
- `crates/spruce-vcs/tests/autoland.rs`
- `crates/spruce-vcs/tests/verify.rs`
- `crates/spruce-vcs/tests/local_policy.rs`
- `crates/spruce-vcs/tests/snapshots/json-shapes.json`
- `.spruce/config.toml`
- `.spruce/people.toml`
- `README.md`
- `SPEC.md`
- `docs/ci.md`
- `docs/json.md`
- `CHANGELOG.md`
Record task checks and enforce required results at merge

Both prerequisites are Done and their code is in main. Extend the existing records, throwaway runner and merge policy in one Ticket.

- Add `spruce check record` and a public spruce-vcs-core method usable by CLI, CI and CM. Record task, full commit ID, check name, outcome, completion time, actor and optional link or output. Default to the current task and HEAD. Allow explicit task and commit for CI. Keep history in task records. The last recorded result wins for the same task, commit and name. Test CLI and core parity, retries, history and isolation across tasks and commits. Do not change CM.
- Extend `Cmd::Run` and the throwaway runner with `spruce run --check NAME -- CMD`. Record success only on exit zero and failure on nonzero exit, signal or launch error. Use the actual throwaway checkout commit, including `--rev`, even if the source branch moves. Preserve terminal forwarding, command exit status, cleanup and journal recording. Report persistence errors explicitly. Reject `--take` with `--check` before launching and explain why. Test these cases and unchanged plain run and `--take` behavior.
- Show current results and missing required names in status, branch list and viewer task list. Show history, stale results, names, outcomes, commits, times, actors and available details in status and viewer task pages. Preserve GitHub PR information from `pr.toml`. Escape HTML and allow only safe links. Exercise the rendered pages and CLI output for success, failure, missing and stale results. Keep JSON additive, update json_shapes fixtures, snapshot and docs/json.md, and assert new values directly.
- Add `[merge] required_checks` in `.spruce/config.toml`. Missing or empty lists never block. Extend the shared policy in policy.rs and its callers to require the latest successful result for each name at the exact candidate head on each merge attempt. Unbound PR checks cannot satisfy it. Never run project checks during merge. Report missing and failed names with remedies in refusals, dry runs and JSON. Follow the existing override reason and audit rules without weakening owner protections. Test two required names, retries, head changes, unchanged main on refusal, separate stack tasks, dry run, JSON and overrides through CLI, core, viewer and Python merge paths.
- Apply the existing Redactor and custom patterns to text and links before storage. Never capture full run output automatically. Keep supplied output local and outside publishable records. Share only summary metadata and safe links. Respect records local mode and independent journal settings. In two temporary clones verify normal sync, local mode and later `records publish`. Assert that sentinel secrets and custom matches are absent from stored text, URLs, JSON, HTML and published records, and that even harmless local output never reaches the other clone.
- Document commands, core API, configuration, attribution limits and publication rules in docs/ci.md. Include a GitHub Actions example that records both successful and failed checks with the tested commit and run URL, preserves the original CI outcome and explains permissions and public repository restrictions. Exercise the documented example offline with successful and failing commands and a simulated Actions environment. Assert commit, URL, recorded outcome and exit status.
- Add the task_checks Rust integration target and test_task_checks.py for the focused checks below. Use temporary repositories and no live accounts.
- «you check» [open: file docs/ci.md] [check: person, public disclosure requires the repository owner's judgment] Review the public repository example and decide whether the published check fields and links are acceptable and cannot disclose private output or secrets.

## Files

- `crates/spruce-vcs-core/src/checks.rs`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/records.rs`
- `crates/spruce-vcs-core/src/policy.rs`
- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/ops/branch.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/ops/throwaway.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/throwaway.rs`
- `crates/spruce-vcs-web/src/pages.rs`
- `crates/spruce-vcs-web/src/control.rs`
- `crates/spruce-vcs-py/src/lib.rs`
- `crates/spruce-vcs-py/tests/test_task_checks.py`
- `crates/spruce-vcs/tests/task_checks.rs`
- `crates/spruce-vcs/tests/merge_policy.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `crates/spruce-vcs/tests/snapshots/json-shapes.json`
- `docs/json.md`
- `docs/ci.md`
- `CHANGELOG.md`
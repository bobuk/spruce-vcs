Automatically prune journals while preserving history and pending steps

Extend journal_prune and the existing background worktree pruning pattern. stepspool#01 has landed. Keep one policy evaluator for preview and execution.
- Add journal.prune_after = "30d", journal.prune_max_bytes = 0, journal.prune_local = false, journal.prune_remote_after = 0 and journal.prune_remote_max_bytes = 0. Zero disables its threshold. Reject invalid settings without deletion. Apply age first, then oldest eligible sessions until within the soft byte limit. Measure age from the later of the last event and last linked task completion. Use journal stats accounting excluding objects shared with code.
- Auto-prune only sessions with at least one linked task, all merged or closed. Protect the whole session for open, unknown or mixed tasks, --keep, unsent changes, pending steps or incomplete evidence, even over budget. Replace drop_waiting behavior and the conflicting journal_spool regression. Never prune the queue. Recheck protection and session version under the existing writer coordination immediately before deletion. Pending steps must replay successfully.
- In normal and remote, automatically remove local copies only after fresh confirmation of the complete current version on the active source's own server. Tracking refs and metadata alone are insufficient. Require explicit prune_local for automatic local-mode deletion. Apply independent server thresholds only when explicitly enabled, with version-guarded deletion on the active server. Preserve inactive sources. Fail closed on communication errors. Keep manual --older-than, --dry-run, --remote and --journal-source, including explicit local and server permission, with the same data-loss protections. Do not change publishing policy or upload journal contents to enable pruning.
- Durably retain compact session, task, provenance and usage records before deletion. A failed summary write preserves the original. Server pruning leaves summaries available to a fresh clone. Preserve why task and known step attribution with an explicit notice for removed details, usage tokens and calculated costs by model, task, session and time, log and branch list --all landing history. Prevent double counting after retries or fetching a full copy again.
- Launch detached cleanup from status, start, commit and serve at most hourly per common repository, with exclusive execution across worktrees. Foreground work is limited to a cheap due check and launch. Keep scans, size accounting and network activity in the child. Preserve safe mode and ordinary command success.
- Add journal prune --auto --dry-run showing source, session decisions and reasons, estimated bytes and unavoidable excess without deletion or advancing the schedule. Add doctor space reporting from journal stats and a local audit record with date, source, sessions, reasons, bytes and outcome, excluding step contents. Preserve existing JSON fields, prune_incomplete recovery and protection against late writes resurrecting deleted sessions. Document settings, commands, soft limits and Git object retention in README.md, SPEC.md and docs/json.md.
- Create the journal_gc CLI integration target with isolated repositories, controlled time and separate test remotes. Assert the 30-day boundary and both age anchors, each threshold alone and combined, disabled and invalid settings, oldest-first selection, every protection above, races with writers and replay, stale or unavailable remotes, metadata-only publication, source isolation and explicit permissions. Compare history and filtered usage before and after pruning, retries, refetch and fresh clone. Inject summary and partial deletion failures. Assert preview parity, unchanged schedule, doctor, audit privacy, manual flags, JSON compatibility and documented defaults. Exercise concurrent worktrees and all four triggers with a blocked child and instrumentation proving no foreground wait, extra journal scan or network call. Update existing spool tests to distinguish protected pending sessions from late writes to already pruned sessions.

## Files

- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/src/journal_prune.rs`
- `crates/spruce-vcs-core/src/journal_store.rs`
- `crates/spruce-vcs-core/src/journal_spool.rs`
- `crates/spruce-vcs-core/src/journal_sync.rs`
- `crates/spruce-vcs-core/src/journal_cache.rs`
- `crates/spruce-vcs-core/src/usage.rs`
- `crates/spruce-vcs-core/src/why.rs`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs/src/autoprune.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs-core/tests/journal_spool.rs`
- `crates/spruce-vcs-core/tests/journal_modes.rs`
- `crates/spruce-vcs/tests/journal_prune_left.rs`
- `crates/spruce-vcs/tests/journal_gc.rs`
- `README.md`
- `SPEC.md`
- `docs/json.md`
Persist failed journal steps and replay them safely in order

Prevent temporary storage failures and daemon stops from leaving silent gaps in agent history and spruce why.

- Extend the shared journal::append_from path used by the CLI and Repo::journal_record. Before acknowledging acceptance, durably retain a stable step ID, original time, event data, attachments and snapshot state. Replay must never recapture a changed worktree. Preserve input and configuration errors.
- Retry pending writes on the next successful spruce command in the repository, including commands that record no step. Coordinate acceptance and replay across processes, preserve per-session order and deduplicate by stable ID across restarts, including a crash after event publication before queue cleanup. Identical content with distinct IDs remains distinct. Replay itself never initiates network sync.
- Preallocate bounded space for loss records. When a step cannot be retained, record source, session, time, kind and reason without payload. When individual slots run out, retain the aggregate count and time range. If even the initial reserve cannot be written, emit a safe explicit warning and return a skipped outcome. Storage failure must not interrupt the agent.
- Apply existing safe-mode checks, secret rules, masking and journal size limits before the first disk write, including staging files, attachments and snapshots. Protect loss records and diagnostics too. Recheck stricter policies on replay and never defer a protection refusal for later publication.
- Bind pending steps and loss records to the original journal_store source. Use private project metadata for normal, ordinary files under journal-local for local and the corresponding journal-remotes/<source> store for remote. Preserve source ownership across mode and destination changes, including sessions with only queued steps. Keep internal queue and reserve data out of published history. Successful journal prune removes pending data for the pruned session and prevents stale replay from resurrecting it.
- Show exact pending and skipped step counts by source in spruce journal and spruce doctor, in text and additive JSON. Show safe loss details in the journal. Preserve existing fields, including Source.pending for remote sync. Successful replay reduces pending counts and retains permanent loss information.
- Add a compatible core API for caller-supplied stable IDs, recorded/queued/skipped outcomes, explicit replay and counters. Keep Repo::journal_record(Step) -> Result<Event> and return only real published Events on success. Document the concrete CM Machine integration in the Report, including dependency update, API calls, stable ID persistence, acknowledgement boundary and retry after daemon restart. Do not change CM or reconstruct the 68 past losses.
- Create core and CLI integration test targets named journal_spool. Use isolated temporary repositories and deterministic failure injection. Verify recovery on a successful unrelated command after worktree changes, original time, attachments, snapshot, history and why. Stop writers after durable acceptance, during publication and after publication before cleanup. Restart and assert exact IDs and order. Race two independent writer/replay processes in one session and test duplicate IDs versus equal payloads with different IDs.
- Exercise ENOSPC at journal and queue writes, reserve exhaustion, restart persistence and failure to create a reserve. Assert continued agent operation and explicit warnings. Cover normal, local and two remote destinations, mode changes, prune versus late replay, and absence of internal data from published history using temporary local destinations.
- Use synthetic secrets and size-limit cases to inspect staged and persisted data, snapshots, attachments, loss records and diagnostics before and after replay, including stricter rules and safe-mode rejection. Assert text and JSON counters before failure, while pending and after recovery, including sources with only pending or skipped steps. Exercise the public library API across reopen and same-ID retry. Update affected JSON shape fixtures while preserving prior fields.
- «you check» [open: file crates/spruce-vcs-core/src] [check: person, risk of exposing secrets through the new durable queue] Review the changes and test evidence for secret exposure or safe-mode bypass in the queue, reserve and diagnostics.

## Files

- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/journal_spool.rs`
- `crates/spruce-vcs-core/src/journal_store.rs`
- `crates/spruce-vcs-core/src/journal_private.rs`
- `crates/spruce-vcs-core/src/journal_prune.rs`
- `crates/spruce-vcs-core/src/snapshot.rs`
- `crates/spruce-vcs-core/src/fsmonitor.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/print.rs`
- `crates/spruce-vcs-core/tests/journal_spool.rs`
- `crates/spruce-vcs/tests/journal_spool.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `CHANGELOG.md`
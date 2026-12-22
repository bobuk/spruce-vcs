Add normal, local and remote journal storage with isolated snapshots and synchronization

Implement the three journal storage modes in spruce-vcs-core and use them consistently from the CLI, Rust and Python. Select storage before creating any journal object or snapshot because filtering pushes alone leaves private data in the project object database.

- Add journal.mode to the existing config and DEFAULT_CONFIG. Missing mode and normal preserve the current Git format, refs, journal.push = all | metadata | none and journal.fetch = all | none. Personal config under <git common dir>/spruce/config.toml overrides .spruce/config.toml. Accept journal.remote only from personal config. In remote mode reject new writes and synchronization without a valid personal destination and explain how to configure it.
- Store local events, attachments, transcripts and snapshot contents as ordinary files outside the worktree and Git object database. Never exchange them through Git, including explicit Repo::journal_push and Options::journal_push overrides. Store remote journals in an independent local Git database with its own objects and refs. Use separate directories under <git common dir>/spruce/ for local and each remote destination. Share stores across linked worktrees while keeping worktree state separate and concurrent appends safe.
- Route journal::append_from, Repo::journal_record, CLI recording, Python bindings, agent hooks and automatic pushes, deferred transcript processing, journal resync, spruce run events, restore and undo through the storage choice. Update ops::throwaway::record and its CLI caller in throwaway.rs to respect storage and session ownership for explicit SPRUCE_SESSION, the newest session of the current task and the spruce-run fallback. Preserve command execution results and report journal recording failures. Cover both directory snapshots and Step.tree, including snapshot.rs and its fallback. Preserve recording switches, secret masking, ignore rules and explicit exclusions. Remote snapshots must be self-contained in the spruce journal format without project commit ancestry or dependencies on the first clone.
- Restrict remote synchronization to its configured journal repository, supporting local paths, SSH and HTTPS through native Git authentication, including private GitHub repositories. Apply push and fetch policies there. Recording works offline. Report sync failures, retain pending steps and retry on the next ordinary exchange without duplicates or forced divergent updates. Reject unknown modes, invalid or substituted destinations and destinations equivalent to the project repository, including canonical local paths and equivalent GitHub SSH and HTTPS URLs. Never fall back to origin or normal, persist credentials or expose authorization secrets in diagnostics.
- Update journal_sync, setup, repository fetch, push, merge, clone, init, agent auto-push, explicit library push and journal prune --remote. In local and remote keep full journals, metadata copies, tracking refs and private Spruce-Journal trailers out of project exchange. Remove obsolete spruce-installed journal refspecs while preserving user Git settings. Preserve publication order for code, task metadata and PRs. Never send project branches or history to the journal server.
- Bind each session and its pending transcript processing to its original store. New sessions use the active store. Keep older available histories readable and restorable in place across mode and destination changes, without migration, duplicate import or republication. Require a new session when continuing would violate the current policy. Sync only the active store with its own destination. Expose a stable source identifier and explicit source selection for ambiguous session IDs in CLI and library reads and restores. Keep existing JSON fields and add source information. Preserve CM calls and the public Options, Identity and Adopt struct literals.
- Preserve journal sessions, list, show, diff, stats, prune, search, why, library journal reads and history, full-tree and selected-path restoration with undo. Report missing snapshots clearly for metadata-only histories. Remote prune must affect only the selected active destination. Do not rewrite Git history or remove previously published journals on mode changes. Explicitly restored files subsequently committed by the user follow normal Git behavior.
- Add CLI and core journal_modes integration targets using temporary HOME, isolated Git configuration, a project origin, separate bare journal repositories and a second clone. Use distinct transcript, attachment, run command and uncommitted snapshot markers. Inspect refs, tracking refs, refspecs, merge trailers and object contents including unreachable and packed objects in the project clone and origin. Assert isolation after recording, restart, push, fetch, merge, clone/init, resync, delayed hooks, explicit push, restore, undo and prune. Verify local makes no journal network calls and remote never sends project branch history. Exercise real SSH and HTTPS URL handling with mock transports and no live accounts.
- In journal_modes tests execute the actual spruce run -- CMD command with unique command argument markers in normal, local and remote, across all six directed mode changes and remote A to B. Exercise explicit SPRUCE_SESSION, current-task session lookup and the spruce-run fallback. Assert exactly one run event in the correct store for an allowed recording, with the expected command and exit status. Assert that incompatible continuation and invalid remote configuration report a recording failure without writing elsewhere. Verify old run events remain readable without duplication or republication, local run markers never enter project Git objects or either server, and remote run events synchronize only to their configured destination according to push and fetch policies. Check the original store, active store, project object database and both remote destinations so bypassing storage selection or session policy fails the tests.
- Automatically cover missing mode, explicit normal, personal precedence, each push and fetch policy, all six directed changes between modes, remote A to B, duplicate session IDs, old transcripts, stale spruce refspecs and preserved custom refspecs. Test bad configuration, project destination aliases, authorization denial, offline recovery, divergence, retry deduplication and secret-free errors. Verify cross-clone remote reads, diff and restore without access to the original clone. Test concurrent writes, linked worktrees, both snapshot inputs, redaction, exclusions, recording switches, every listed reader and cleanup operation, and unchanged code/task publication. Keep existing normal format, JSON compatibility and process-cost assertions passing.
- Add Python journal_modes tests covering recording, explicit push overrides, source-aware reads, diff, restoration and isolation. Add a focused temporary-environment runner at crates/spruce-vcs-py/test-journal-modes.sh using the current debug bindings and CLI with uv and pytest to avoid a release wheel rebuild in the Ticket checks.
- Update README.md, SPEC.md, DEFAULT_CONFIG, Rust and Python library documentation, Python stubs and JSON documentation/snapshots as applicable. Include working examples for the three modes, personal private GitHub setup, offline retry, mode changes, source selection and restoration. Explain local versus normal with push = none, previously published data, owner-managed access and the limits of isolation. Do not create repositories on GitHub, add encryption or store tokens. Add automated checks to the journal_modes targets that parse the template and documented configuration examples, exercise their settings and verify the documented limitations.
- «you check» [open: file README.md] [check: person, private repository authorization and access risk] Confirm that the documented Git authorization and destination selection give access to the private journal only to the intended people and that the proposed access boundary is acceptable.

## Files

- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/journal_store.rs`
- `crates/spruce-vcs-core/src/journal_sync.rs`
- `crates/spruce-vcs-core/src/journal_history.rs`
- `crates/spruce-vcs-core/src/journal_prune.rs`
- `crates/spruce-vcs-core/src/journal_trajectory_stats.rs`
- `crates/spruce-vcs-core/src/snapshot.rs`
- `crates/spruce-vcs-core/src/ops/setup.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/ops/undo.rs`
- `crates/spruce-vcs-core/src/ops/throwaway.rs`
- `crates/spruce-vcs-core/src/search.rs`
- `crates/spruce-vcs-core/src/why.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/agent.rs`
- `crates/spruce-vcs/src/transcripts.rs`
- `crates/spruce-vcs/src/throwaway.rs`
- `crates/spruce-vcs-py/src/lib.rs`
- `crates/spruce-vcs-py/spruce.pyi`
- `crates/spruce-vcs-core/tests/journal_modes.rs`
- `crates/spruce-vcs/tests/journal_modes.rs`
- `crates/spruce-vcs/tests/snapshots/json-shapes.json`
- `crates/spruce-vcs-py/tests/test_journal_modes.py`
- `crates/spruce-vcs-py/test-journal-modes.sh`
- `README.md`
- `SPEC.md`
- `docs/json.md`
- `crates/spruce-vcs-core/README.md`
- `crates/spruce-vcs-py/README.md`
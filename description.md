Protect journals, branch records and marks on public or unknown remotes

Implement the accepted publication policy in one Ticket.

- Add setup as an alias of init. At setup and before each publication resolve the actual push destination, including a configured push URL. For GitHub query installed gh for that specific repository non-interactively with a bounded timeout. Missing gh, failure, timeout, unrecognized output and other hosts mean unknown. Never reuse an earlier private result across publications. Report public or unknown visibility and the effective policy in one line, keeping JSON parseable.
- In normal storage mode default to metadata for public or unknown destinations and all for confirmed private destinations. Preserve explicit Options::journal_push, personal and project settings in that order, including all, metadata and none. Preserve Options::default() and Options::from_config() semantics. Remove the generated push setting from the new template. Recognize the old generated all setting as implicit, resolve ambiguous template matches safely and explain how to explicitly select all personally. Never rewrite existing configuration. Preserve local and remote storage behavior.
- Share the decision across journal_sync::check, Along::prepare, standalone push, retries and fallback, hooks and Repo::journal_push. Keep safe checks effective before publication. Preserve existing public API compatibility and additive JSON output.
- Replace journal_sync::strip's clone-and-truncate behavior with an allowlist built from journal::Event. Retain format, seq, normalized time, known event type or a neutral fallback, changed, keep and stable anonymous identifiers for linkage. Skip thinking. Exclude original session, agent and branch names, summary, data payloads, snapshots, trees, transcripts and arbitrary text. Protect metadata ref names, commit messages, author and committer. Distinguish new copies from legacy metadata and never reuse an unsafe parent chain. Keep full local history readable.
- Independently protect meta::BranchMeta and marks::Mark for public and unknown destinations, including nested records, descriptions, discussions and history. Retain only required statuses, relationships, commit IDs, normalized times and safe structured values. Protect refs/spruce/branches/, refs/spruce/marks/ and refs/marks/ names and service commit headers, messages and ancestry. Apply this to direct, combined, retried and explicit records publication through Repo, record_sync and records. Never attach original service records or their parents to sanitized copies. Preserve full local records through subsequent fetch and synchronization, and allow another clone to read published history, branch statuses and mark targets. Respect records = "local". Explicit journal all never opts records into disclosure. Leave ordinary Git commits, authorship, user branch names and source files unchanged.
- Extend the existing doctor command with destination visibility, effective policy and source. Inspect actual remote refs, distinguishing full journals, legacy potentially unsafe metadata, new metadata, branch records and marks. Give counts, affected refs and concrete removal instructions without conversation content. Distinguish an empty remote from an unreachable one. Explain that deleting refs cannot guarantee removal from server storage or other clones. Neither doctor nor doctor --fix deletes publications. Update README.md and SPEC.md with defaults, overrides, legacy template handling, diagnostics and cleanup limits.
- Create crates/spruce-vcs/tests/publicjournal.rs as an automated integration target using isolated homes, temporary repositories, local bare servers and a fake gh. Exercise init and setup, first and later sends, public/private/unknown, non-GitHub, missing gh, failure, malformed output, timeout, private-to-public transition and destination changes including differing fetch/push URLs. Assert the exact queried repository, one-line notices and parseable JSON. Cover both templates, unchanged existing files, precedence and explicit policies, storage modes, combined and fallback sends, retries, hooks and library calls on a reused Repo.
- In that target seed distinct prompt, command output, home path, hostname and account canaries across Event, BranchMeta, Mark, nested fields and service commit headers/messages. Assert the allowed serialized field sets and scan published service ref names and reachable raw objects including parents on a fresh server. Cover legacy metadata, repeated publication after visibility changes, explicit all with protected records, local preservation after fetch, second-clone reads, records local and safe rejection with no published updates. Verify private behavior and unchanged ordinary Git data.
- Test doctor and doctor --fix in text and JSON against mixed legacy/new publications, empty and unavailable servers, including stale local tracking refs. Assert classifications, counts, refs, actionable cleanup guidance, no conversation content and identical remote refs before and after both commands. Include documentation assertions for the agreed policy and cleanup limits. Update existing tests that assume implicit all on an unknown remote or the old metadata payload so full-history fixtures explicitly opt in where appropriate.

## Files

- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/ops/setup.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/journal_sync.rs`
- `crates/spruce-vcs-core/src/journal_store.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/marks.rs`
- `crates/spruce-vcs-core/src/records.rs`
- `crates/spruce-vcs-core/src/record_sync.rs`
- `crates/spruce-vcs/tests/publicjournal.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `crates/spruce-vcs-core/tests/journal_modes.rs`
- `crates/spruce-vcs-core/tests/journal_stream.rs`
- `crates/spruce-vcs-core/tests/safe.rs`
- `README.md`
- `SPEC.md`
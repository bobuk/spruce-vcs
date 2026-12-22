Protect spruce writes, publication and landing with a shared safe mode

Implement the accepted safe mode as one end-to-end change. A rejected operation must fail before its first Git object write. Removing an object afterwards is insufficient.

Policy and clients
- Add global --safe and root safe = true in .spruce/config.toml and <common git dir>/spruce/config.toml. In Config::load combine the flag and both settings by OR before normal TOML merging. Default off. False cannot override true. Fail safely on unreadable or invalid policy. --no-verify cannot bypass it.
- Put enforcement in spruce-vcs-core. Propagate explicit activation and configuration through Repo, direct library calls, CLI, Python bindings and agent subprocesses and automatic operations. Preserve existing CM Options, Identity and Adopt struct literals and public APIs. Update Python declarations. Keep existing behavior with safe off.

Detection and exceptions
- Reuse paths::is_secret, paths.rules and redact.rs recognition. Preserve snapshot selection order, then inspect every selected path and its contents regardless of tracking, ignore status or class. A source classification cannot waive a secret finding.
- Detect secret filenames, private keys, known token formats, password and key assignments, credential-bearing connection strings and cloud credentials, including multiline values and misleading extensions. Allow environment variable references.
- Add [safe_rules] with max_file_bytes (default 10 MiB), extra path and content patterns, blocked binary and archive formats. Give rules stable IDs and reject malformed rules without exposing input. Block ELF, Mach-O, PE, ZIP, TAR, GZIP, 7z and RAR by name or signature and block unknown binary formats. Permit recognized PNG, JPEG, GIF and WebP within the limit after checking accessible text and secret signatures. Do not unpack archives.
- Support [[safe_exceptions]] in both configs. Require exact path or record identifier, rule ID, SHA-256 of the complete content and a nonempty reason. Match the full tuple each time. Changes to path, content or rule invalidate the exception. Never exempt inspection errors.

Writes
- Inventory the object-producing paths through Repo, Git commands and direct ODB writers. Preflight the complete set of exact bytes before the first object write for each operation. Bind the write to the checked bytes. Refuse before writing when transformations, external writers or races prevent this guarantee.
- Cover ops/work.rs::commit_in before git add, setup's initial commit, automatic checkpoints, snapshot::take and journal::snapshot_tree's Git fallback, supplied trees and reused indexes. Respect partial path selection, already staged contents, tracked ignored files and actual post-conversion Git bytes. Protect generated merge data before merge-tree --write-tree, including stack and other callers, or use a safe alternative.
- Inspect commit messages, task metadata, journal events and serialized JSON, journal attachments, PR discussions and attachments, operation records, marks and locks. Inspect original input before journal.redact and retain redaction as additional protection. Propagate automatic snapshot, checkpoint and journal failures to callers instead of logging and continuing.

Publication and landing
- Preflight the complete outgoing ref set before publishing any member. Derive history from actual source and destination refs. Walk every parent and inspect intermediate commits, messages, trees, paths and blobs, including files deleted before the tip. For a new ref without a proven base inspect its full reachable history. Widen uncertain boundaries or fail closed on incomplete history.
- Cover Repo::push and direct pushes in pr/ops.rs, pr/mod.rs, journal_sync.rs and journal_prune.rs. Before local, remote and stacked landings inspect source history relative to main, generated tree, squash commit and related records. Recompute on a changed-base retry. A finding in one ref prevents publication of the entire set.

Audit, diagnostics and performance
- Add spruce safe check for normal commit and snapshot candidates and spruce safe check --history for HEAD and locally available branch, tag, remote-tracking and spruce service refs. Both work with safe disabled and leave worktree files, indexes, refs, objects and persistent cache unchanged.
- Provide text and --json results distinguishing clean, findings and inspection failure. Return nonzero for both failure cases. Include safe path or record label, line when available, rule, history revision when applicable and remediation. Never expose matched values, fragments or secrets embedded in names, URLs or errors.
- Cache successful content checks by content identity and effective policy version including detector version and settings. Recheck paths and exception applicability separately. Never rely on mtime alone. Rescan on cache corruption. Store no raw input or matched values.
- Add the safe_bench example using one reproducible synthetic fixture for commit, repeated agent snapshots and history checking, with safe off, cold and warm cache. Measure median, p95, bytes inspected and reused checks. Include a short --smoke mode that validates the measurement matrix and counters. Run the full benchmark separately and include command and results in the Report.
- Document configuration, exceptions, remediation after exposure, direct Git bypass, doctor warnings versus enforcement and journal masking in README.md. Explain limits covering external programs, arbitrary agent and hook actions, trusted config changes, incoming objects, undetectable secrets, steganography and encrypted data. Audit does not erase objects, rewrite history or revoke credentials. Update CHANGELOG.md under Unreleased.

Automatic acceptance
- Create the two safe integration test targets and focused Python tests named in files. Add a debug option to the existing Python test runner for the focused check, keeping its normal release behavior. Use temporary repositories, isolated configuration, local remotes, fake credentials and a mock agent.
- Test the activation matrix, malformed policy, --no-verify, direct core API with compatible Options literals, CLI, Python, agent failure propagation and safe-off regressions. Table-test every detector and format above, renamed files, exact size boundary, permitted images with and without embedded secrets, placeholders and exception invalidation.
- Exercise new, tracked, tracked ignored, staged and partially selected files, both snapshot implementations, reused indexes and trees, Git conversions and deterministic replacement after inspection. Test each protected record and attachment category, including input that redaction would hide and generated merge content.
- For rejected writes compare complete object inventories before and after, including unreachable loose and packed objects, and compare refs. Assert no new object contains the sentinel and no new ref points to a pre-existing forbidden object. Include a clean candidate before a forbidden one to detect premature writes.
- Exercise new and existing remote branches, PR and journal publication and pruning, multiple refs, local and remote landing, stacks, multiple parents and changed-base retries. A secret removed before a clean tip must still block publication and landing. Clean equivalents succeed.
- Test unreadable files, missing objects, uncertain shallow boundaries and scanner errors. Assert no sentinel in stdout, stderr, JSON, journal or cache, including malicious names, URLs and error inputs. Verify both audit commands' exit outcomes, history coverage and read-only behavior by comparing state before and after.
- Verify cache reuse, unchanged timestamps with changed bytes, path-sensitive checks, policy and detector invalidation and corruption recovery. Test documented config examples and required README boundaries, and validate benchmark smoke output.
- «you check» [open: file README.md] [check: person, only the repository owner can accept the residual risk of secret exposure] Decide whether the documented guarantees, scoped exceptions and direct Git bypass are acceptable for repositories containing secrets.

## Files

- `Cargo.toml`
- `Cargo.lock`
- `crates/spruce-vcs-core/Cargo.toml`
- `crates/spruce-vcs-core/src/lib.rs`
- `crates/spruce-vcs-core/src/api.rs`
- `crates/spruce-vcs-core/src/config.rs`
- `crates/spruce-vcs-core/src/safe.rs`
- `crates/spruce-vcs-core/src/paths.rs`
- `crates/spruce-vcs-core/src/redact.rs`
- `crates/spruce-vcs-core/src/repo.rs`
- `crates/spruce-vcs-core/src/git.rs`
- `crates/spruce-vcs-core/src/gitfiles.rs`
- `crates/spruce-vcs-core/src/ops/setup.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/ops/merge.rs`
- `crates/spruce-vcs-core/src/ops/branch.rs`
- `crates/spruce-vcs-core/src/snapshot.rs`
- `crates/spruce-vcs-core/src/journal.rs`
- `crates/spruce-vcs-core/src/journal_sync.rs`
- `crates/spruce-vcs-core/src/journal_prune.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/oplog.rs`
- `crates/spruce-vcs-core/src/marks.rs`
- `crates/spruce-vcs-core/src/locks.rs`
- `crates/spruce-vcs-core/src/pr/mod.rs`
- `crates/spruce-vcs-core/src/pr/ops.rs`
- `crates/spruce-vcs-core/src/landing.rs`
- `crates/spruce-vcs-core/src/stack.rs`
- `crates/spruce-vcs-core/src/overlap.rs`
- `crates/spruce-vcs-core/src/revisions.rs`
- `crates/spruce-vcs-core/src/lockmerge.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/agent.rs`
- `crates/spruce-vcs/src/run.rs`
- `crates/spruce-vcs-py/src/lib.rs`
- `crates/spruce-vcs-py/spruce.pyi`
- `crates/spruce-vcs-py/tests/test_safe.py`
- `crates/spruce-vcs-py/run-tests.sh`
- `crates/spruce-vcs-core/tests/safe.rs`
- `crates/spruce-vcs/tests/safe.rs`
- `crates/spruce-vcs/examples/safe_bench.rs`
- `README.md`
- `CHANGELOG.md`
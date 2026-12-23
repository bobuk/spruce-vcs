Complete spruce doctor diagnostics, reversible fixes and daily agent instruction reminders

Extend the existing Cmd::Doctor and its core checks. Keep a single diagnostic model for text, JSON, fixes and exit status so the reports agree.

- Detect installed Claude Code, Codex, Gemini CLI and Cursor from executables and configuration, including partial spruce installs. Reuse agent.rs and agents/ installer definitions for project and global paths, home overrides, Claude --local, shared instructions, hook events and commands. Report instruction and hook locations and health separately. Compare against the running agent::SKILL, including run, pr and sparse. Distinguish missing, known old stock, manually changed, malformed, duplicate and unavailable commands, including --absolute. A healthy global install suffices. Absent agents need no installation. Never launch agents.
- Report running spruce path/version and differences from PATH and hook binaries. Check Git against install.sh minimum 2.38. Share lock_driver_config and merge-driver install definitions to inspect effective lock-file and structural drivers, executable availability and effective .gitattributes rules.
- Report available space on worktree, Git and journal volumes. Warn below 1 GiB, block at zero or missing required access. Check read/write access to applicable worktree, Git, spruce, journal and temporary directories. Run machine and global checks outside repositories. Replace the silent open_repo error discard with explicit distinction between no repository and a broken repository. Preserve local record protection on open and safe mode.
- Retain fsmonitor, path-class tracked secret warnings with paths and rules only, local and unsent branch records. Replace doctor_cmd's process termination and obsolete --fix advice with an explicit manual command for a verified leaked PID. Never stop an existing process.
- Report effective journal.mode normal/local/remote, journal.push, storage and destination. Determine project and separate journal repository visibility through available provider information, with public, private and unknown outcomes. Warn about possible public delivery, highlighting full content separately. Local never sends. Count unrecorded completed steps and affected sessions using a read-only extraction of journal resync eligibility and session state, including subagents. Report recorded unsent journal_sync::pending separately. Unavailable sources mean incomplete checks. No import, second queue, new publishing path or background service.
- Probe configured project and separate journal remotes for read access without changing refs. Distinguish offline, timeout, authorization failure and missing repository where evidence permits. Check configured signing key separately using effective Git signing format and key store. Report ready, locked, missing, unconfigured or unknown. Optional missing signing configuration does not block. No prompts, authorization windows or real commit signing. Preserve uncertainty on ambiguous results.
- Give each applicable check a stable ID, scope, severity (OK, warning, blocker), concise reason and precise shell-safe remediation or next-step command for problems, including agent, scope and path where relevant. Explain external decisions. Distinguish inapplicable and incomplete checks from success. Keep deterministic ordering and severity totals. Emit one JSON object with equivalent results, commands, totals and repair outcomes. Preserve existing field types and meanings including fsmonitor_daemons, leaked, fixed, tracked_secrets, records and recommended_next_commands. Return the complete report even on failure. Exit 0 for success or warnings, 6 when all blockers are network/authentication failures, 1 for other or mixed blockers. Preserve invocation error codes.
- Run independent slow probes concurrently with bounded workers, up to 3 seconds per slow probe and 10 seconds per diagnostic round. Cancel outstanding work and terminate only operations started for the probe at deadline. Keep finished results and report timeouts.
- --fix repairs only recognized old stock instructions, missing stock hooks in existing installs and missing nonconflicting driver configuration. Preserve scope, binary invocation style, unrelated settings and hooks. Back up before each change and report restoration commands. Skip unknown or edited instructions, conflicts, damaged configuration and tracked files including .gitattributes. Never change permissions, keys, journal mode or visibility, send data, import steps, delete files or stop existing processes. Recheck affected findings, derive exit status from the resulting state and list verified repairs, skips with reasons and errors. A second run makes no unnecessary changes.
- On ordinary CLI commands use only local instruction comparison. Print one stderr line naming stale agents and an update command or spruce doctor at most once per 24 hours per installation, including concurrent invocations and shared global installs across projects. Stop after update. Marker failures cannot affect the command result. No network or full diagnostics. Stay silent for JSON, hooks, merge drivers, completion, doctor, help and version.
- Add the doctor integration target with temporary homes and repositories, fake binaries, providers, signing stores, filesystem conditions, transcripts, controlled delays and clocks. Cover every outcome above, including all four agents and scopes, historical stock without run/pr/sparse versus current and edited copies, remote and signing ambiguity, all journal modes, independent pending counts, time limits and cancellation, concurrent reminders, excluded commands and mixed exit codes. Assert text/JSON parity, exact remediation, backup restoration, idempotence, partial repair failure, untouched protected files, processes, journal and remotes. Inject sentinel secrets into files, keys, transcripts, URLs and tool errors and assert no values appear in stdout, stderr, JSON, commands or errors. Use no live accounts or agents.
- Add doctor to json_shapes using deterministic fixtures, update tests/snapshots/json-shapes.json, docs/json.md and README.md, including the removal of automatic fsmonitor termination. Keep direct doctor JSON assertions and existing record and secret regressions passing.
- «you check» [open: app] [check: agent] In a disposable repository and temporary HOME with dummy secrets, inspect spruce doctor --json and ordinary spruce doctor --fix output. Confirm that secret contents, keys and authentication data are absent.

## Files

- `crates/spruce-vcs/Cargo.toml`
- `Cargo.lock`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/doctor/mod.rs`
- `crates/spruce-vcs/src/doctor/agents.rs`
- `crates/spruce-vcs/src/doctor/machine.rs`
- `crates/spruce-vcs/src/doctor/remote.rs`
- `crates/spruce-vcs/src/doctor/journal.rs`
- `crates/spruce-vcs/src/doctor/fix.rs`
- `crates/spruce-vcs/src/agent.rs`
- `crates/spruce-vcs/src/agents/mod.rs`
- `crates/spruce-vcs/src/agents/codex.rs`
- `crates/spruce-vcs/src/agents/gemini.rs`
- `crates/spruce-vcs/src/agents/cursor.rs`
- `crates/spruce-vcs/src/transcripts.rs`
- `crates/spruce-vcs-core/src/fsmonitor.rs`
- `crates/spruce-vcs-core/src/journal_sync.rs`
- `crates/spruce-vcs-core/src/records.rs`
- `crates/spruce-vcs-core/src/ops/paths.rs`
- `crates/spruce-vcs/tests/doctor.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `crates/spruce-vcs/tests/snapshots/json-shapes.json`
- `README.md`
- `docs/json.md`
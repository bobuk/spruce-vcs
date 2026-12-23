Bring Codex, Antigravity, Pi and Cursor journals up to Claude Code coverage

Work in this order: Codex, Antigravity (agy), Pi, Cursor. Keep Claude Code as the reference and preserve Gemini without expanding it.

- Before implementation, compare each agent's documentation with the installed client. Identify version, instruction and hook locations, activation, event payloads, native history location and format, session and turn identities, model and token counters. Probe short conversations with an intermediate reply, tool call and file edit in disposable profiles and repositories. Use a local mock model server where possible. Follow CM's account restrictions for any necessary live probe. Report versions, observations, documented-only capabilities and unverified or unavailable features separately. Never modify personal settings or history.
- Extend the existing adapter registry, Codex and Cursor adapters, shared agent::handle_step and transcript importer. Add Antigravity and Pi adapters using their native integration mechanisms, including a Pi extension. Support spruce agent install <codex|antigravity|pi|cursor> locally and with --global. Install instructions and handlers, preserve unrelated configuration and hooks, back up changes, make repeated installation a no-op, support --absolute and explain activation. Global handlers must leave non-spruce repositories untouched.
- Record available prompts, intermediate and final replies, tool calls and results, edits and user-turn completion in source order. Preserve session, branch and change associations. Reconcile hooks with native history using source identities and occurrence order so retries and overlapping sources count once while independent identical messages survive. Preserve Cursor's Claude-hook suppression. Exercise spruce why on an edited line and spruce search on the prompt and available intermediate reply.
- Extend existing usage accounting and pricing. Test exact per-model, branch and session totals across incremental and cumulative counters, cache accounting and model changes. Use verified rates and existing pricing overrides. Human and JSON output must distinguish missing counters from measured zero, unknown cost from zero and partial mixed totals from complete totals. Preserve existing JSON fields.
- Extend journal resync and the existing session-locked importer to select native readers by agent and format. Cover --session, --all and --transcript. Restore available missing steps and recount usage without inventing replies, snapshots or costs. Advance the read position only after durable event recording under the session lock. Repeated import, incomplete trailing records, interruption and resume, and concurrent hook delivery must neither lose nor duplicate events or usage. Explain unavailable or unsupported sources without damaging existing journals. Preserve safe recording, deleted-session protection and active journal source restrictions.
- Add the agent_parity integration test target with sanitized fixtures for the four agents and explicit expected capabilities. Exercise the installation, event ordering and identity, why/search, usage and recovery criteria above for each applicable format. Test unsupported capabilities explicitly. Include regression coverage for Claude Code, Gemini, Cursor double delivery, safe recording, pruning and source selection. Keep automated checks offline and account-free using temporary homes and repositories.
- Update README with a four-agent capability table covering tested versions, installation and activation, events, history, resync, tokens and pricing. Distinguish unsupported from unverified features. Test the table against the fixture capability expectations and verify CLI help includes the new agents.

## Files

- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/agent.rs`
- `crates/spruce-vcs/src/agents/mod.rs`
- `crates/spruce-vcs/src/agents/codex.rs`
- `crates/spruce-vcs/src/agents/antigravity.rs`
- `crates/spruce-vcs/src/agents/pi.rs`
- `crates/spruce-vcs/src/agents/pi.ts`
- `crates/spruce-vcs/src/agents/cursor.rs`
- `crates/spruce-vcs/src/transcripts.rs`
- `crates/spruce-vcs/src/pricing.rs`
- `crates/spruce-vcs-core/src/usage.rs`
- `crates/spruce-vcs/tests/agent_parity.rs`
- `crates/spruce-vcs/tests/agent_adapters.rs`
- `crates/spruce-vcs/tests/usage.rs`
- `crates/spruce-vcs/tests/late_flush.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `README.md`
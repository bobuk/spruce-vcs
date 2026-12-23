Тест защиты журналов падает от поздней записи кэша после хука Stop

The test `journals_beside_the_project_are_guarded_too` (crates/spruce-vcs/tests/safe.rs) is red from time to time under load.

Where it was red: land Run 1227 of r443#01, on Linux, in `cargo nextest run --workspace`. That branch changes only AGENTS.md and scripts/test_changed.py, so it is not the cause. Panic at crates/spruce-vcs/tests/safe.rs:619: `remote: [".../.git/spruce/journal-remotes/remote-.../spruce/journal-cache/s1.full"]`.

Likely cause, from reading the code (not reproduced yet, confirm it first):
- The Stop hook starts a detached `spruce agent flush --delay 3` (`spawn_late_flush` in crates/spruce-vcs/src/agent.rs).
- Since the landing of agentsparity#01, `flush_cmd` always calls `keeps_history` -> `agent_of` -> `journal::events`. This read writes `journal-cache/<session>.full` in the store of the journals (`keep` in crates/spruce-vcs-core/src/journal_cache.rs).
- The test takes the snapshot `had = kept()` after Stop and compares it later with `same(&had)`. When the test is slow, the late flush writes the cache file between the two. Mode `local` keeps journals in ordinary files and has no such cache, so only `remote` fails.

Criteria:
1. The cause is confirmed or corrected in the Report, with how it was seen.
2. The test does not depend on when the late flush runs. No longer sleeps as the fix.
3. The test still fails when a refused step leaves anything in the journals: objects, refs, steps, snapshot indexes, the queue. If the cache is left out of the exact comparison, the test must still check that no cache file holds the refused token or text (`w.nowhere()` covers only the project's .git and its remote, not journals.git).
4. The second comparison in the same test (after `push`, mode `remote`) is safe in the same way.
5. A narrow test forces the order: the late flush (`agent flush --session s1 --delay 0`) runs after the snapshot is taken and before the comparison, and the comparison holds.
6. Behaviour of safe mode and of the late flush for users does not get weaker.
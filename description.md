resync может сказать «нечего добавлять», пока запись ещё не дошла до журнала

GitHub `ci` of 13220288 (2026-12-22), macos-latest: `e2e::full_cycle_conflicts_and_journal` failed at `crates/spruce-vcs/tests/e2e.rs:217`: right after `journal resync --session sess-1` had returned 0 or 1 added (the test allows both), `journal list` had no early prompt (`left: 0, right: 1`). The commits before and after are green.

The test's own comment names the likely actor: a late flush that an earlier Stop hook left running may import the prompt itself. A guess, not proved: the flush has claimed the transcript lines but has not written the event yet when `resync` says «nothing to add».

Criteria:
1. Find the cause with evidence, and say whether the prompt only comes later or can be lost for good (also when the flush is killed between the claim and the write).
2. `resync` returns only when what it reports is true: it waits for a running flush of that session for a bounded time or does the work itself; a killed flush loses nothing.
3. A test that forces the order (no sleeps for timing). Do not weaken the test at e2e.rs:217.
4. Say in the Report whether the same late flush explains the failure of `journal_modes::a_task_in_local_mode` on 7062d045 (a transcript came back after a prune): a flush must not write into a session that was pruned meanwhile.

It does not hold the release of 0.9.1. Linux work.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
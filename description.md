Журнал: не перечитывать каждую сессию тремя запусками git

Each command reads every journal session again with 3 git processes. Measured on 2026-12-22 on a copy of CM's repository (101 sessions, 8,539 events), Linux / Mac: `journal stats` 2.2-4.4 s / 5.7 s (1,014 git processes), `journal prune --dry-run` 2.3 / 5.1 s (1,013), `usage` 0.59 / 1.5 s (307), `why FILE:LINE` 0.60 / 1.6 s (310), `merge` 0.77 / 2.7 s (347). It grows with the number of sessions.

Cause: `read_events_uncached` (`crates/spruce-vcs-core/src/journal.rs:964`): two `cat-file` and one `rev-list` for each session; the cache of `cached_events` (line 924) lives in one process only. Callers: `usage.rs:337`, `sessions_for_branch` (`journal.rs:1033`), `project_sessions` (`journal_store.rs:206`, from `ops/merge.rs:279` and `:377`). `journal_prune.rs:74` `evaluate` reads the local and the tracking copy of each session.

Criteria:
1. Read the sessions that are needed in one batch; keep them on disk by the id of their tip, as `search.rs:158` does (share that code if it fits). First measure the batch alone: if it is enough for the goals, make no disk cache.
2. Goals on that repository, warm, on Linux: `usage` and `why FILE:LINE` with 20 git processes at most and under 0.1 s; `stats` and `prune` under 0.5 s. Tests count processes, not time.
3. A cache holds prompts: only the owner can read it, prune deletes what it pruned from it, a rewritten or diverged session never gives old events, a damaged cache is made again, `local` and `remote` journals stay outside the project's git objects, safe mode covers it.
4. The output of every command stays the same. Works with several processes at once.
5. Numbers before and after in the Report. Linux work. CHANGELOG.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
finish и хук Stop: меньше обращений к серверу

Too many round trips to the remote. Measured on 2026-12-22 with 0.5 s added to each connection: `finish` with one file 2 fetches and 2 pushes (2.2 s), `finish` with nothing new 2 and 1, `desc TEXT` 2 and 1, the Stop hook 2 and 2 with changes and 2 and 1 without (each turn of an agent), `start` 1 and 1, `status` one fetch.

Cause: `finish` (`crates/spruce-vcs-core/src/ops/branch.rs:420`) runs `push_in` (fetch at `ops/work.rs:133`, then a push) and then `mark_ready` through `meta::mutate` (`meta.rs:337`) with a fetch and a push of its own.

Criteria:
1. `finish` and the Stop hook: one fetch and one push for the branch, its record and its journal. The Stop hook with nothing new: one push at most, none when nothing changed at all, if that is safe. Tests count the round trips.
2. The guarantees stay: compare-and-swap of records, a refused push of one ref leaves nothing half done (use an atomic push where the server has it, today's way where not), safe mode looks before any push, a journal repository of its own (`journal.mode = "remote"`) is not mixed with the project's.
3. Commands that only read may skip a fetch when the last good one is a few seconds old; `pull`, `merge`, `finish` and everything that decides by the remote state never do. Say how old in the output's JSON.
4. First check which of these CM uses (it keeps `main = "local"`) and say in the Report what it gains.
5. Linux work. CHANGELOG.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
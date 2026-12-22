Настройка records = local: карточки задач не уходят на сервер

The owner wants to keep everything spruce stores about a public repository on their own computers: only code goes to the remote. For journals there is `journal.mode = "local"`. For task records (branch records, reviews, `pr.toml`, marks, locks) there is only `Options.local_records` of the library: neither the config nor the CLI can turn it on.

What went wrong (2026-12-22, repository `folio`, public): `refs/spruce/*` had been removed from the remote, and the next fetch of spruce deleted all 12 merged records from the clone too, with no word. `spruce verify` then says `no_meta` for each landing.

Criteria:
1. New setting `records = "remote" | "local"` (default `remote`, as today), in `.spruce/config.toml` and in the personal `<git common dir>/spruce/config.toml`; the personal one wins. `local` is exactly `Options.local_records`. It is read in the library, so a program that opens the repository with default options (CM) follows it; `local_records: true` of the caller still wins.
2. With `local`: no command, hook or merge pushes a record or lets a fetch change or delete one; code is pushed as before. `status` and `doctor` say in one line that records are local. What only works with shared records (locks for other people, reviews) says so.
3. The switch from `remote` to `local` keeps the records the clone has; nothing is deleted on the remote by itself. The switch back shows what would be published before it does it, and does it only on an explicit command.
4. With `remote`: a fetch that would delete many or all records at once, because the remote has none any more, does not do it silently: it keeps them and says what to do (`records = "local"`, or a command that takes the deletion over). A record deleted by one ordinary prune or close on another computer still goes as today.
5. A trailer or a commit message never gets more than today; `journal.mode` is independent; both together are the recipe «nothing of spruce leaves my computer»: one short part in the README with it, also for a public repository.
6. Several clones and Machines: records do not travel with `local`; say so in the README.

Tests with a bare remote: each command that pushes or fetches, the emptied remote, the switch both ways, linked worktrees. CHANGELOG with «What CM changes». Linux work.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
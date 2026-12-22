Очистка локального журнала может оставить часть файлов и не сказать об этом

`spruce journal prune` in `journal.mode = "local"` can say it succeeded while a part of a pruned journal is still on disk.

Seen: GitHub `ci` of 7062d045 (2026-12-22), macos-latest, test `journal_modes::a_task_in_local_mode`, `crates/spruce-vcs/tests/journal_modes.rs:519`: after the prune `TRANSCRIPT-MARK-4` was still under `.git/spruce/journal-local`. The next commit was green, and 448 runs in a row on Linux passed, so it is rare and may be of macOS only.

Likely cause, from reading, not proved: `LocalStore::remove` in `crates/spruce-vcs-core/src/journal_store.rs` moves the session to a `TmpDir`, whose `Drop` does `let _ = std::fs::remove_dir_all(..)`: an error (a folder not empty yet, a file held or added meanwhile) is dropped, and the rest stays in `tmp/` until something clears it after 24 hours. `sweep` drops the errors of `remove_file` too.

Criteria:
1. First show the fault with a test that makes the deletion fail or stop half way; say in the Report whether this explains the failure in `ci`, or what does.
2. A prune deletes the session's files explicitly, tries again for a short bounded time, and returns an error that names what is left when it could not: never success with private data left. The same for contents dropped by `sweep`, and for the `remote` store if it has the same fault.
3. A next prune clears what an earlier one left, without waiting 24 hours, and never touches the temporary folder of a process that still works.
4. The test stays as strict as it is: no retry or sleep added in the test.
5. CHANGELOG.

It should land before the release of 0.9.1. Linux work; the macOS part is checked by `ci`.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
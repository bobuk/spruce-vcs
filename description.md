Тесты безопасного режима падают под nextest: одна общая папка

The tests of safe mode fail under `cargo nextest run --workspace` (55 of 467 on Linux, main 4b86a50), while `cargo test --workspace` is green.

Cause: `crates/spruce-vcs-core/tests/safe.rs` builds its template repository in one fixed folder (`$CARGO_TARGET_TMPDIR/safe-world`). In `cargo test` all tests are threads of one process and build it once. nextest runs every test in its own process, at the same time, so they delete and write the same folder ("remote origin already exists", "Unable to read current working directory"). Two runs of `cargo test` at the same time in one target folder would clash in the same way.

Do:
- give each process its own template folder, or build it once under a file lock and move it into place whole; remove what a process made when it ends;
- look for other tests with a fixed shared folder and fix them in the same way;
- keep the tests fast: `cargo nextest run --workspace` took about 10 s on the 32-core Linux Machine before these tests;
- in AGENTS.md and `.github/workflows/ci.yml` run the tests with `cargo nextest run --workspace`. There are no doc tests today; keep a `cargo test --workspace --doc` line in CI, so that a later one is not lost;
- do not change what safe mode does.

Check: `cargo nextest run --workspace` green three times in a row, `cargo test --workspace` green, and two runs at the same time in one target folder green. This is Linux work; it does not need macOS.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
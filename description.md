Выпуск spruce 0.9.0

Prepare version 0.9.0. The deploy of CM (`scripts/release_next.sh`) publishes it after the landing.

- Set 0.9.0 in every version file that `scripts/release_next.sh` compares, and in the lock file, as commit 27f6af20 (0.8.2) did.
- CHANGELOG.md: turn «Unreleased» into 0.9.0 with today's date. Read it once against `git log v0.8.2..main`: the journal modes, the safe mode, the fixes and «What CM changes for this release» must be there and be true. Leave an empty «Unreleased» only if earlier releases did.
- Change no code and add no features.
- Checks: format, clippy, `cargo nextest run --workspace`, `cargo test --workspace --doc`, the Python tests, and `cargo package` (or a publish dry run) as far as it works before the new versions of the crates are on crates.io.

One Ticket.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
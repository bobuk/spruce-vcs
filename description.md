Выпуск spruce 0.9.2

Prepare version 0.9.2. The deploy of CM (`scripts/release_next.sh`, on the Linux Machine) publishes it after the landing.

- Set 0.9.2 in every version file that `scripts/release_next.sh` compares, and in the lock file, as the release of 0.9.1 (d391aa8e) did.
- CHANGELOG.md: turn «Unreleased» into 0.9.2 with today's date. Read it once against `git log v0.9.1..main`: `records = "local"`, the faster `why FILE`, the journal reads, fewer round trips of `finish` and the Stop hook, the fix of `resync`. «What CM changes for this release» must be true.
- Change no code and add no features.
- Checks: format, clippy, `cargo nextest run --workspace`, `cargo test --workspace --doc`, the Python tests, and `cargo package` as far as it works before the new versions are on crates.io.

One Ticket.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
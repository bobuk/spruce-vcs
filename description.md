Выпуск не повторяет тесты уже проверенного коммита

`scripts/release_next.sh` runs the whole suite again on the person's Mac before it publishes (stage «checks»: fmt, clippy, `cargo test --workspace`, `cargo package`). The same commit has already passed the checks of CM on the Linux Machine and the workflow `ci` of GitHub on Linux and macOS. The repeat takes many minutes and loads the Mac (load average 42 at the release of 0.9.0).

Criteria:
1. In the stage «checks» the script asks GitHub through `gh` for the workflow `ci` (`.github/workflows/ci.yml`, event `push`, branch `main`) of exactly the commit it releases. When its latest run is completed with success, fmt, clippy and the tests are not run again; one line says so with the address of the run.
2. When that run is still going, the script waits for it, with a time limit and the poll pause it has (`RELEASE_POLL_SECONDS`); a run that has not appeared yet is waited for a short time.
3. When it failed or was cancelled, the release is refused with one plain line and the address of the run: nothing is tagged or published.
4. When there is no run, GitHub does not answer about it, or the wait is over, the checks run here as today, but with `cargo nextest run --workspace` and `cargo test --workspace --doc`; without `cargo-nextest` installed, `cargo test --workspace`.
5. `cargo package` always runs here: `ci` does not do it.
6. A variable `RELEASE_FULL_CHECKS=1` runs every check here whatever GitHub says.
7. A repeated start of the script stays safe, Bash 3.2 stays enough, the comment at the top of the script and AGENTS.md say the new order.

Tests in `ci/release_next_test.sh` with stubs: success, still running then success, failed, cancelled, no run, a run of another commit, `RELEASE_FULL_CHECKS=1`, no nextest. No publishing in the tests. Linux work.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
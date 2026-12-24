# Working on spruce (for coding agents and people)

spruce is developed in CM: Project `spruce`, Repository `spruce-vcs`. A Request becomes Tickets; each Ticket runs in
a CM slot on its own branch, and CM's merge train lands it on `main` once the checks pass.

## In a CM Run (you are a Worker)

- CM owns the branch and the landing. Commit with plain `git` as you go. Do not run the spruce commands that move
  branches or refs in this repository: `spruce start`, `commit`, `push`, `pull`, `finish`, `ready`, `merge`, `close`,
  `switch`, `agent run`, `worktree`, `mark`, `lock`. Do not push anything: the train lands and delivers.
- To try spruce, run the binary you build (`cargo run -p spruce-vcs -- ...`, or `target/debug/spruce`) in temporary
  repositories, as the tests do. Read-only commands in this repository (`spruce log`, `why`, `verify`) are fine.
- Do not install the binary into `~/.local/bin` from a slot: a person does that after a landing (below).
- Your report (the last commit message and the Ticket's report) is in English, in three parts: **What** (the change
  and why), **Checked** (what was run and its result), **Left** (what is not done).
- Read SECURITY.md before you propose a protection or report a weak place: it says what is trusted and what is already decided.

## Checks

While you work run only the tests of what you changed, by name; never the whole suite. Before you say you are done:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
python3 scripts/test_changed.py
```

The script runs the tests closest to the change, at most a tenth of all (`--part 3`: a third, `--part 1`: every test).
The CI on GitHub runs every test. After a change of the script itself: `python3 scripts/test_changed_test.py`.

nextest (`cargo install --locked cargo-nextest`) runs every test in a process of its own, all at the same time: a test
keeps its files in a temporary folder of its own, never in a fixed one. It does not run doc tests; CI runs them with
`cargo test --workspace --doc`.

`--workspace` builds the Python bindings, which need a Python interpreter (`uv` is fine). The Python tests:
`sh crates/spruce-vcs-py/run-tests.sh` (needs `uv`; takes the CLI from `$CARGO_TARGET_DIR`, else `target/`).

## By hand, outside CM

When a person (or an agent they run themselves) works here without CM, spruce's own workflow applies:
`spruce start "<summary>"`, `spruce commit`, `spruce finish --desc-file <file>` (the description: What / Checked /
Left), `spruce merge <name>`. Pull CM's landings first: both move the same `main`.

## After a landing

Install the new binary: the git merge drivers of this repository run the installed one.

```sh
cargo build --release -p spruce-vcs
cp target/release/spruce ~/.local/bin/.spruce.new && mv -f ~/.local/bin/.spruce.new ~/.local/bin/spruce
```

A plain `cp` over the running binary gets it killed on macOS (exit 137).

## Things to keep in mind

- **CM uses `spruce-vcs-core` as a library** (a pinned version, `cm-git/src/spruce.rs`). It builds `Options`,
  `Identity` and `Adopt` as struct literals and calls `branch_adopt`, `branch_ready`, `branch_merged`, `branch_list`,
  `verify`, `trailers`, `meta::write`, `Repo::update_local`. Do not add fields to those structs or rename or remove
  public items without a note under `## Unreleased` in `CHANGELOG.md` saying what CM must change; JSON output only
  gains fields. The `spruce` binary CM installs on Machines (merge drivers, `journal record`) is the same version.
- spruce never runs a project's tests or builds (no merge gate): that is not its job.
- Code must not depend on the user's git config. Pass the options that matter explicitly, for example
  `git merge-file --diff3`. Tests run under `GIT_CONFIG_GLOBAL=/dev/null` in CI, and on Linux too, where git compares
  file times to the second.
- The structural merge is checked against real histories with
  `cargo run --release -p spruce-vcs-merge --example replay -- <repo>`. A resolution that differs from what the
  committer wrote must be read by hand before it counts as correct.
- Journals stay local (`journal.push = "none"`): the repository is public.
- Who may land is in `.spruce/people.toml`; `spruce verify` checks every landing on `main` against it.
- Not planned for now (decided 2026-12-16): the validating server mode, large-file chunks, Windows.
- Releases: see `RELEASING.md`. `scripts/release_next.sh` does not repeat fmt, clippy and the tests when the workflow
  `ci` passed on exactly the released commit: it waits for a run that is going, refuses when it failed or was
  cancelled, and runs them itself when there is no run or no answer (`RELEASE_FULL_CHECKS=1`: always). `cargo package`
  always runs there. Its tests: `bash ci/release_next_test.sh`.

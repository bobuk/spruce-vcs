# Working on spruce (for coding agents and people)

spruce is developed with spruce: every change is a task branch, squash-merged into `main`.

- Start each task with `spruce start "<summary>"`; checkpoint with `spruce commit`.
- The branch description is the report and becomes the commit message on `main`. Write it in English, in three
  parts: **What** (the change and why), **Checked** (what was run and its result), **Left** (what is not done).
- Before `spruce finish --desc-file <file>`, all of these must pass:
  ```sh
  cargo fmt --all
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```
  `--workspace` builds the Python bindings, which need a Python interpreter (`uv` is fine).
- Then `spruce merge <name>`. The branch name may be shortened: take it from the `pushed` line of `spruce finish`.
- After a merge, install the new binary. The git merge drivers of this repository run the installed binary too:
  ```sh
  cargo build --release -p spruce-vcs
  cp target/release/spruce ~/.local/bin/.spruce.new && mv -f ~/.local/bin/.spruce.new ~/.local/bin/spruce
  ```
  A plain `cp` over the running binary gets it killed on macOS (exit 137).

## Things to keep in mind

- spruce never runs a project's tests or builds (no merge gate): that is not its job.
- Code must not depend on the user's git config. Pass the options that matter explicitly, for example
  `git merge-file --diff3`. Tests run under `GIT_CONFIG_GLOBAL=/dev/null` in CI, and on Linux too, where git compares
  file times to the second.
- The structural merge is checked against real histories with
  `cargo run --release -p spruce-vcs-merge --example replay -- <repo>`. A resolution that differs from what the
  committer wrote must be read by hand before it counts as correct.
- Journals stay local (`journal.push = "none"`): the repository is public.
- Releases: see `RELEASING.md`.

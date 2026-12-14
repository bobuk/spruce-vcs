Project setup: journals stay local, merge driver for JSON/TOML, AGENTS.md

What:
- `.spruce/config.toml`: `journal.push = "none"`. The repository is public, and journals hold prompts, replies and
  transcripts; they stay on the machine that recorded them.
- `.gitattributes`: `*.json` and `*.toml` go to the structural merge driver (what `spruce init` adds since 0.1.0).
- AGENTS.md: how spruce is developed (a task branch per change, the What/Checked/Left description, the checks before
  finish, installing the binary), and what to keep in mind (no test running in spruce, no dependence on the user's
  git config, replay for the structural merge, local journals, RELEASING.md). AGENTS.md rather than CLAUDE.md, so any
  coding agent reads it.
- CI runs the tests with `GIT_CONFIG_GLOBAL=/dev/null`, so a dependence on a user's git config shows up there.

Checked:
- cargo fmt --check, clippy -D warnings clean; cargo test --workspace: 135 passed, 0 failed, 1 ignored.

Left: nothing.
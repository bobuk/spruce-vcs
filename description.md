Release 0.3.0

What: version 0.3.0 in Cargo.toml (workspace package and the three workspace dependencies; the Python package takes
its version from Cargo) and Cargo.lock; the `## Unreleased` section of CHANGELOG.md becomes `## 0.3.0`: deploy marks
(core, follow/watch, viewer, Python, verify), branch names with `/`, `branch wait`, `ls`/`cat --remote`, sparse
worktrees, `verify` in CI and accepted exceptions, and the compare-and-swap push fix. docs/ci.md now points the
action at `@v0.3.0`, the first tag that has `action.yml`.

The public API CM builds as struct literals (`Options`, `Identity`, `Adopt`) is unchanged since 0.2.0.

Checked: cargo fmt --check, clippy -D warnings, cargo test --workspace (no failures), cargo package --workspace
--exclude spruce-vcs-py (all four crates verify from their packaged sources).

Left: tag v0.3.0 and push it (the release workflow builds binaries and wheels, publishes the wheels to PyPI); crates.io
publish is a separate manual step.
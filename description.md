Release 0.2.0

What: version 0.2.0 in Cargo.toml (workspace package and the three workspace dependencies; the Python package takes
its version from Cargo) and Cargo.lock; a CHANGELOG section for 0.2.0: Python bindings on PyPI, the task workflow
from Python, kept journal sessions, restore of a step for some paths.

Checked: cargo fmt --check, clippy -D warnings, cargo test --workspace (137 passed), cargo package --workspace
--exclude spruce-vcs-py (all four crates verify from their packaged sources).

Left: tag v0.2.0 and push it (the release workflow builds binaries and wheels, publishes the wheels to PyPI); crates.io
publish is a separate manual step.
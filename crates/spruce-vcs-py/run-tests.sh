#!/bin/sh
# Build the wheel with maturin and run the Python tests in a throwaway environment (needs uv; builds the CLI too).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cargo build -q --manifest-path "$root/Cargo.toml" -p spruce-vcs
uvx maturin build -q --release -m "$here/Cargo.toml" -o "$out"
SPRUCE_BIN="${CARGO_TARGET_DIR:-$root/target}/debug/spruce" uv run --isolated --no-project --with pytest --with "$(ls "$out"/*.whl)" \
  pytest -q "$here/tests" "$@"

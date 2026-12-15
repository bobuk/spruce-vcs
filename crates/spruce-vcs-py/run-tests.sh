#!/bin/sh
# Build the wheel with maturin and run the Python tests in a throwaway environment (needs uv; builds the CLI too).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cargo build -q --manifest-path "$root/Cargo.toml" -p spruce-vcs
# where cargo put it: CARGO_TARGET_DIR or a configured target-dir win over $root/target
target=$(cargo metadata -q --format-version 1 --no-deps --manifest-path "$root/Cargo.toml" |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
uvx maturin build -q --release -m "$here/Cargo.toml" -o "$out"
SPRUCE_BIN="${target:-$root/target}/debug/spruce" uv run --isolated --no-project --with pytest --with "$(ls "$out"/*.whl)" \
  pytest -q "$here/tests" "$@"

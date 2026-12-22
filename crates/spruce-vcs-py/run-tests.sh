#!/bin/sh
# Build the wheel with maturin and run the Python tests in a throwaway environment (needs uv; builds the CLI too).
#   run-tests.sh [--debug] [pytest arguments or test files]
# --debug (first), or SPRUCE_PY_DEBUG=1: an unoptimized wheel, built faster, for a focused check. Test files given
# replace the whole suite.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
profile=--release
case "${SPRUCE_PY_DEBUG:-}" in "" | 0) ;; *) profile= ;; esac
if [ "${1:-}" = --debug ]; then
  profile=
  shift
fi
tests=$here/tests
for a in "$@"; do
  case $a in
    -*) ;;
    *.py | *.py::*) tests= ;;
  esac
done
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cargo build -q --manifest-path "$root/Cargo.toml" -p spruce-vcs
uvx maturin build -q $profile -m "$here/Cargo.toml" -o "$out"
SPRUCE_BIN="${CARGO_TARGET_DIR:-$root/target}/debug/spruce" uv run --isolated --no-project --with pytest --with "$(ls "$out"/*.whl)" \
  pytest -q ${tests:+"$tests"} "$@"

#!/bin/sh
# The journal mode tests of the Python bindings, on the debug build of the bindings and the CLI (needs uv; no wheel is
# built). Everything is in a temporary directory: its own HOME and git config, repositories made by the tests.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
target=${CARGO_TARGET_DIR:-$root/target}
cargo build -q --manifest-path "$root/Cargo.toml" --target-dir "$target" -p spruce-vcs
# a module that takes Python's symbols from the interpreter that loads it, as maturin links it
set --
lib=libspruce_vcs_py.so
if [ "$(uname)" = Darwin ]; then
  set -- -C link-arg=-undefined -C link-arg=dynamic_lookup
  lib=libspruce_vcs_py.dylib
fi
PYO3_NO_PYTHON=1 cargo rustc -q --manifest-path "$here/Cargo.toml" --target-dir "$target" --lib \
  --features pyo3/extension-module -- "$@"
mkdir "$out/lib" "$out/home"
cp "$target/debug/$lib" "$out/lib/spruce.abi3.so"
uv venv -q "$out/venv"
uv pip install -q --python "$out/venv/bin/python" pytest
HOME="$out/home" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 PYTHONDONTWRITEBYTECODE=1 \
  PYTHONPATH="$out/lib" SPRUCE_BIN="$target/debug/spruce" \
  "$out/venv/bin/python" -m pytest -q -p no:cacheprovider --basetemp "$out/tmp" "$here/tests/test_journal_modes.py"

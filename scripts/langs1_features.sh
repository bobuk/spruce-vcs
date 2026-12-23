#!/usr/bin/env bash
# Builds spruce-vcs-merge and spruce-vcs with different grammars left out, and checks each build: it compiles without
# warnings, it depends on exactly the grammars it asked for, and it recognizes exactly those languages at run time.
#
#   bash scripts/langs1_features.sh [--list] [--offline] [--package spruce-vcs-merge|spruce-vcs] [SET...]
#
# SET: a name from --list; none: all of them. Prints one row of a Markdown table per build and exits 1 when one
# failed; the output of a failed step goes to stderr. It takes minutes (54 builds): it is run by hand, not by the
# landing checks. Two of them can run at the same time with a CARGO_TARGET_DIR of their own each.
set -u -o pipefail
cd "$(dirname "$0")/.." || exit 2

NINE=javascript,typescript,python,rust,go,lua,ruby,json,toml
SEVEN=java,kotlin,swift,c,cpp,csharp,php
# the languages of docs/langs2-report.md
MORE=scala,dart,elixir,zig,bash,markdown,hcl,haskell,r
SETS="defaults none java kotlin swift c cpp csharp php previous-nine new-seven mixed-1 mixed-2 mixed-3"
SETS="$SETS scala dart elixir zig bash markdown hcl haskell r previous-sixteen new-nine mixed-4 mixed-5"

features_of() {
  case $1 in
    defaults) echo "$NINE,$SEVEN,$MORE" ;;
    none) echo "" ;;
    previous-nine) echo "$NINE" ;;
    new-seven) echo "$SEVEN" ;;
    mixed-1) echo python,json,java,cpp ;;
    mixed-2) echo rust,toml,c,csharp ;;
    mixed-3) echo typescript,go,kotlin,swift,php ;;
    previous-sixteen) echo "$NINE,$SEVEN" ;;
    new-nine) echo "$MORE" ;;
    mixed-4) echo python,json,c,scala,bash,markdown ;;
    mixed-5) echo rust,java,elixir,zig,hcl,r ;;
    java | kotlin | swift | c | cpp | csharp | php) echo "$1" ;;
    scala | dart | elixir | zig | bash | markdown | hcl | haskell | r) echo "$1" ;;
    *) return 1 ;;
  esac
}

# the crate of a grammar: written out here, not read from Cargo.toml, so that a wrong line there is seen
crate_of() {
  case $1 in
    kotlin) echo tree-sitter-kotlin-ng ;;
    csharp) echo tree-sitter-c-sharp ;;
    toml) echo tree-sitter-toml-ng ;;
    markdown) echo tree-sitter-md ;;
    *) echo "tree-sitter-$1" ;;
  esac
}

packages="spruce-vcs-merge spruce-vcs"
offline=""
names=""
while [ $# -gt 0 ]; do
  case $1 in
    --list) for s in $SETS; do echo "$s: $(features_of "$s")"; done; exit 0 ;;
    --offline) offline=--offline ;;
    --package)
      shift
      packages=${1:-}
      case $packages in
        spruce-vcs-merge | spruce-vcs) ;;
        *) echo "no package '$packages'" >&2; exit 2 ;;
      esac
      ;;
    *) features_of "$1" >/dev/null || { echo "no set '$1' (see --list)" >&2; exit 2; }; names="$names $1" ;;
  esac
  shift
done
names=${names:-$SETS}

log=$(mktemp)
trap 'rm -f "$log"' EXIT
failed=0

# a step: its output is shown only when it fails
step() {
  "$@" >"$log" 2>&1 && return 0
  { echo "FAILED: $*"; cat "$log"; } >&2
  return 1
}

build() { # package, cargo's feature arguments
  local package=$1
  shift
  # shellcheck disable=SC2086
  step cargo build --locked $offline -p "$package" "$@" || return 1
  ! grep -q '^warning' "$log" || { echo "FAILED: warnings in $package $*" >&2; cat "$log" >&2; return 1; }
}

resolved() { # package, cargo's feature arguments: the grammars, sorted, with commas
  local package=$1
  shift
  # shellcheck disable=SC2086
  cargo tree --locked $offline -e normal --prefix none -f '{p}' -p "$package" "$@" |
    sed -n 's/^\(tree-sitter-[a-z-]*\) .*/\1/p' | grep -v '^tree-sitter-language$' | sort -u | paste -sd, -
}

echo "| Package | Set | Features | Build | Grammars resolved | Recognition |"
echo "|---|---|---|---|--:|---|"
for package in $packages; do
  for set in $names; do
    features=$(features_of "$set")
    # the defaults are built as a user gets them, not by naming them
    if [ "$set" = defaults ]; then args=""; else args="--no-default-features --features=$features"; fi
    want=$(for f in $(echo "$features" | tr , ' '); do crate_of "$f"; done | sort -u | paste -sd, -)
    count=$(echo "$want" | tr , '\n' | grep -c .)
    built=ok tree=$count runs=ok

    # shellcheck disable=SC2086
    build "$package" $args || built=FAILED
    # shellcheck disable=SC2086
    have=$(resolved "$package" $args)
    [ "$have" = "$want" ] || { echo "FAILED: $package $set depends on '$have', not on '$want'" >&2; tree=FAILED; }
    if [ "$package" = spruce-vcs ]; then
      tests="--test langs1_driver --test langs2_driver"
    else
      tests="--test langs1_contract --test langs1 --test langs1_preprocessor --test langs1_properties --test langs1_replay"
      tests="$tests --test langs2_contract --test langs2 --test langs2_properties --test langs2_replay"
    fi
    export LANGS1_FEATURES=$features
    # the tests of the reports in docs/ are not about the build: they hold what this script prints
    # shellcheck disable=SC2086
    step cargo test --locked $offline -p "$package" $args $tests -- --skip the_report || runs=FAILED
    unset LANGS1_FEATURES

    case "$built $tree $runs" in *FAILED*) failed=1 ;; esac
    echo "| $package | $set | ${features:-(none)} | $built | $tree | $runs |"
  done
done
exit $failed

#!/usr/bin/env bash
set -euo pipefail

total() {
  echo "$1"
}

one() {
  echo 1
}

# the last one
keep() {
  cat <<EOF
keep
EOF
}

keep

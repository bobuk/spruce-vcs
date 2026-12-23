#!/usr/bin/env bash
set -eu

total() {
  echo "$1"
}

# the last one
keep() {
  cat <<EOF
keep
EOF
}

keep

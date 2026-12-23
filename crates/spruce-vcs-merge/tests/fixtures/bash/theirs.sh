#!/usr/bin/env bash
set -eu

total() {
  echo "$1"
}

two() {
  cat <<EOF
two() {
EOF
  echo 2
}

# the last one
keep() {
  cat <<EOF
keep it
EOF
}

keep

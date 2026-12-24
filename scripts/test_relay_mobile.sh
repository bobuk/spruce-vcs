#!/bin/sh
# The viewer on a phone, in a real browser: the shell of blindrelay in Chromium, 320 and 390 CSS pixels wide, against viewers of
# temporary repositories and a relay on this computer. No outside service and no account takes part.
#
#   sh scripts/test_relay_mobile.sh [FOLDER]    (FOLDER: also save screenshots there)
#
# Needs cargo, git and Node.js 24. The relay and its shell are not in the blindrelay crate, so they are built from the commit
# the crate in Cargo.lock was published from, as the crate itself names it; npm packages and the browser come in the versions
# that commit pins. All of it is kept in target/relay-mobile/<commit> for the next run. On a bare Linux the browser may miss
# system libraries: `npx playwright-core install-deps chromium-headless-shell`.
set -eu
cd "$(dirname "$0")/.."
root=$(pwd)
shots=${1:-}
[ -z "$shots" ] || { mkdir -p "$shots" && shots=$(cd "$shots" && pwd); }

facts=$(cargo metadata --format-version 1 --locked | node -e '
  const { readFileSync } = require("node:fs");
  const { dirname, join } = require("node:path");
  const m = JSON.parse(readFileSync(0, "utf8"));
  const p = m.packages.find((p) => p.name === "blindrelay");
  const crate = dirname(p.manifest_path);
  const { sha1 } = JSON.parse(readFileSync(join(crate, ".cargo_vcs_info.json"), "utf8")).git;
  if (!/^[0-9a-f]{40}$/.test(sha1)) throw new Error("the blindrelay crate does not name its commit");
  console.log([m.target_directory, sha1, crate, p.repository].join("\n"));')
target=$(echo "$facts" | sed -n 1p)
commit=$(echo "$facts" | sed -n 2p)
crate=$(echo "$facts" | sed -n 3p)
repository=$(echo "$facts" | sed -n 4p)
kit=$target/relay-mobile/$commit

if [ ! -e "$kit/ready" ]; then
  echo "> preparing blindrelay $commit"
  rm -rf "$kit"
  git init -q "$kit/source"
  git -C "$kit/source" fetch -q --depth 1 "$repository" "$commit"
  git -C "$kit/source" -c core.autocrlf=false checkout -q --detach FETCH_HEAD
  # the relay has to speak with the very library that is in the viewer
  diff -r "$crate/src" "$kit/source/crates/blindrelay/src"
  printf '{ "prefix": "spruce1", "texts": { "title": "spruce" } }\n' >"$kit/bridge.json"
  (cd "$kit/source" && npm ci --no-audit --no-fund && npm run --silent build:bridge -- --config "$kit/bridge.json" --out "$kit/shell")
  cargo build --locked --manifest-path "$kit/source/Cargo.toml" --target-dir "$kit/target" -p blindrelay-server
  touch "$kit/ready"
fi
node "$kit/source/node_modules/playwright-core/cli.js" install chromium-headless-shell
cargo build --locked -p spruce-vcs

log=$kit/last-run.log
status=0
RELAY_KIT=$kit SPRUCE=$target/debug/spruce SHOTS=$shots node "$root/scripts/test_relay_mobile.mjs" >"$log" 2>&1 || status=$?
cat "$log"
# a run that checked nothing is not a run that passed
if [ "$status" -ne 0 ] || ! grep -Eq '^browser checks passed: [1-9][0-9]* at 320 px, [1-9][0-9]* at 390 px$' "$log"; then
  echo "test_relay_mobile: FAILED" >&2
  exit 1
fi

#!/bin/sh
# Run `spruce verify` in CI (the GitHub Action in action.yml uses it; it works in any CI with git and spruce).
#
#   ci/verify.sh [DIR]   # DIR: the checkout to check (default .)
#
# 1. Fetches what verify reads and CI checkouts leave out: the whole history of every branch (a shallow clone is
#    deepened), branch metadata (refs/spruce/branches/*), marks (refs/spruce/marks/*, refs/marks/*).
# 2. Runs `spruce verify --json` (the verdict) and prints the human report.
# 3. When set: appends a summary to $GITHUB_STEP_SUMMARY, writes `violations=` and `json=` to $GITHUB_OUTPUT.
#
# Environment: SPRUCE (the binary, default `spruce`), SPRUCE_VERIFY_JSON (where the JSON goes, default
# $RUNNER_TEMP/spruce-verify.json or a temporary file).
# Signatures (`signing_key` in .spruce/people.toml) are verified with ssh-keygen and gpg; import the OpenPGP public keys into
# gpg's keyring before (docs/ci.md).
# Exit: 0 no violations, 1 violations, anything else: spruce's own exit code (2 usage or a malformed policy, 6 network,
# 8 a history or policy that is not here whole, ...).
set -u

SPRUCE="${SPRUCE:-spruce}"
cd "${1:-.}" || exit 2

JSON="${SPRUCE_VERIFY_JSON:-}"
if [ -z "$JSON" ]; then
    if [ -n "${RUNNER_TEMP:-}" ]; then JSON="$RUNNER_TEMP/spruce-verify.json"; else JSON="$(mktemp)"; fi
fi

# --- fetch -------------------------------------------------------------------------------------------------------
if git rev-parse --git-dir >/dev/null 2>&1; then
    remote="$(git config --get spruce.remote || echo origin)"
    if git remote get-url "$remote" >/dev/null 2>&1; then
        deepen=""
        [ "$(git rev-parse --is-shallow-repository)" = true ] && deepen="--unshallow"
        # shellcheck disable=SC2086 # $deepen is one flag or nothing
        if ! git fetch --prune --quiet $deepen "$remote" \
            "+refs/heads/*:refs/remotes/$remote/*" \
            "+refs/spruce/branches/*:refs/spruce/branches/*" \
            "+refs/spruce/marks/*:refs/spruce/marks/*" \
            "+refs/marks/*:refs/marks/*"; then
            # verify tolerates being offline; here a partial view would hide violations, so stop
            echo "verify.sh: cannot fetch the spruce refs from $remote" >&2
            exit 6
        fi
    else
        echo "verify.sh: no remote '$remote': checking the refs that are here" >&2
    fi
fi

# --- verify ------------------------------------------------------------------------------------------------------
"$SPRUCE" --color never verify --json >"$JSON" 2>/dev/null
code=$?
report="$("$SPRUCE" --color never verify 2>&1)"
printf '%s\n' "$report"

violations="$(grep -o '"violations": *[0-9][0-9]*' "$JSON" | head -n 1 | grep -o '[0-9][0-9]*$')"
case "$code" in
    0 | 1) : "${violations:=0}" ;;
    *) violations="" ;;
esac

if [ -n "${GITHUB_OUTPUT:-}" ]; then
    printf 'violations=%s\njson=%s\n' "$violations" "$JSON" >>"$GITHUB_OUTPUT"
fi

# --- job summary -------------------------------------------------------------------------------------------------
summary() {
    case "$code" in
        0) echo "### spruce verify: no violations" ;;
        1) echo "### spruce verify: $violations violation(s)" ;;
        *) echo "### spruce verify: failed (exit $code)" ;;
    esac
    echo
    if command -v jq >/dev/null 2>&1 && jq -e . "$JSON" >/dev/null 2>&1; then
        jq -r '
          def cell: tostring | gsub("\\|"; "\\|") | gsub("\n"; " ");
          if (.landings | type) == "array" then
            "\(.landings | length) landing(s) on main checked, \(.marks | length) mark(s)"
            + (if .before_spruce > 0 then "; \(.before_spruce) older commit(s) from before spruce not checked" else "" end)
            + (if (.accepted // 0) > 0 then "; \(.accepted) violation(s) accepted in `.spruce/verify.toml`" else "" end)
            + ".",
            (if .people then empty else "\nNo `.spruce/people.toml` in force on main: who landed is not checked." end),
            ((.warnings // [])[] | "\nWarning: \(if .kind == "policy_not_trusted" then "" else "`.spruce/verify.toml`: " end)\(.message | cell) (`\(.kind)`)"),
            ([ (.landings[] | . as $l | .violations[] | select(.accepted != true)
                | [$l.commit[:10], ($l.title | cell), .kind, (.message | cell)]),
               (.marks[] | . as $m | .violations[] | ["mark \($m.name) at \($m.target[:10])", "", .kind, (.message | cell)]) ]
             | if length > 0 then
                 "\n| Commit | Title | Violation | Message |\n|---|---|---|---|",
                 (.[] | "| `\(.[0])` | \(.[1]) | `\(.[2])` | \(.[3]) |")
               else empty end)
          elif .error then "`\(.error.kind)`: \(.error.message | cell)"
          else empty end' "$JSON"
        echo
    fi
    echo "<details><summary>Report</summary>"
    echo
    echo '```text'
    printf '%s\n' "$report"
    echo '```'
    echo
    echo "</details>"
}
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    summary >>"$GITHUB_STEP_SUMMARY"
fi

exit "$code"

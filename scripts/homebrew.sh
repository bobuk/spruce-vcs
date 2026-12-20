#!/bin/bash
# The Homebrew formula of spruce: rendered from packaging/homebrew/spruce.rb.in, the version in Cargo.toml and the
# `.sha256` assets of the GitHub release `v<version>`; written to Formula/spruce.rb in the tap bobuk-io/homebrew-tap.
# The release stage "homebrew" of scripts/release_next.sh; safe to run again on its own (when that stage failed).
#
#   scripts/homebrew.sh             print the formula
#   scripts/homebrew.sh --check     exit 0 when the tap has exactly this formula, else 1 (one line why)
#   scripts/homebrew.sh --publish   write the formula to the tap; nothing to do when the tap already has it
#
# Refuses (exit 1, one line) when the release is a draft or a prerelease, or lacks an archive or its `.sha256`: the
# formula never points Homebrew at an archive that is not out.
#
# GitHub is reached only through `gh` with the person's login (`gh auth login`): reads, and one write with --publish
# (`gh api -X PUT repos/<tap>/contents/Formula/spruce.rb`, with the sha of the file it replaces). The script never reads
# credential files, never prints the environment and never turns on tracing.
#
# Environment (all optional): RELEASE_GH_REPO (owner/name of the release, default from Cargo.toml's `repository`),
# HOMEBREW_TAP_REPO (owner/name of the tap, default bobuk-io/homebrew-tap).
# Exit: 0 printed, current or written; 1 refused, failed, or (--check) the tap's formula is not this one.
# Bash 3.2 (macOS /bin/bash): no mapfile, no associative arrays.

set +x
set -euo pipefail

export GH_PROMPT_DISABLED=1

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

NAME=spruce              # the formula
ARCHIVE_PREFIX=spruce    # the archives: <prefix>-v<version>-<target>.tar.gz
TARGETS="aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu"
TEMPLATE="packaging/homebrew/$NAME.rb.in"
TAP=${HOMEBREW_TAP_REPO:-bobuk-io/homebrew-tap}
FORMULA="Formula/$NAME.rb"
ENDPOINT="repos/$TAP/contents/$FORMULA"

die() {
    echo "homebrew: $*" >&2
    exit 1
}

MODE=print
case "$#:${1:-}" in
    0:) ;;
    1:--check) MODE=check ;;
    1:--publish) MODE=publish ;;
    *) die "usage: scripts/homebrew.sh [--check | --publish]" ;;
esac

[ -f "$TEMPLATE" ] || die "no formula template $TEMPLATE"
# the value of `version = "..."` in the [workspace.package] section of Cargo.toml
VERSION=$(awk '
    /^\[/ { on = ($0 == "[workspace.package]"); next }
    on && /^version[ \t]*=/ { sub(/^version[ \t]*=[ \t]*"/, ""); sub(/".*/, ""); print; exit }
' Cargo.toml)
[ -n "$VERSION" ] || die "Cargo.toml: no version in [workspace.package]"
TAG="v$VERSION"
GH_REPO_NAME=${RELEASE_GH_REPO:-$(sed -n 's#^repository *= *"https://github.com/\([^"]*\)".*#\1#p' Cargo.toml | head -n 1)}
[ -n "$GH_REPO_NAME" ] || die "Cargo.toml: no github.com repository in [workspace.package]"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/homebrew.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
ERR="$WORK/err"
gh_err() { head -n 1 "$ERR"; }

# --- the release: published, with the 4 archives and their .sha256 ------------------------------------------------

release=$(gh release view "$TAG" --repo "$GH_REPO_NAME" --json isDraft,isPrerelease,assets \
    --jq '"draft=\(.isDraft) prerelease=\(.isPrerelease)", .assets[].name' 2>"$ERR") ||
    die "cannot read the GitHub release $TAG of $GH_REPO_NAME: $(gh_err)"
state=$(printf '%s\n' "$release" | head -n 1)
case "$state" in
    "draft=false prerelease=false") ;;
    draft=true*) die "the GitHub release $TAG of $GH_REPO_NAME is a draft: publish it first" ;;
    *) die "the GitHub release $TAG of $GH_REPO_NAME is not a published release ($state)" ;;
esac
missing=""
for t in $TARGETS; do
    archive="$ARCHIVE_PREFIX-$TAG-$t.tar.gz"
    for asset in "$archive" "$archive.sha256"; do
        printf '%s\n' "$release" | grep -Fqx -- "$asset" || missing="$missing $asset"
    done
done
[ -z "$missing" ] || die "the GitHub release $TAG of $GH_REPO_NAME lacks:$missing"

# --- the formula ---------------------------------------------------------------------------------------------------

set -- -e "s/@VERSION@/$VERSION/g"
for t in $TARGETS; do
    archive="$ARCHIVE_PREFIX-$TAG-$t.tar.gz"
    line=$(gh release download "$TAG" --repo "$GH_REPO_NAME" --pattern "$archive.sha256" --output - 2>"$ERR") ||
        die "cannot download $archive.sha256 from the GitHub release $TAG: $(gh_err)"
    sum=${line%%[[:space:]]*}
    [[ "$sum" =~ ^[0-9a-f]{64}$ ]] || die "$archive.sha256 in the GitHub release $TAG has no sha256: '$line'"
    set -- "$@" -e "s/@SHA256_$(printf '%s' "$t" | tr 'a-z-' 'A-Z_')@/$sum/g"
done
sed "$@" "$TEMPLATE" >"$WORK/formula.rb"
! grep -q '@[A-Z0-9_]*@' "$WORK/formula.rb" || die "$TEMPLATE has an unknown placeholder"

if [ "$MODE" = print ]; then
    cat "$WORK/formula.rb"
    exit 0
fi

# --- the tap -------------------------------------------------------------------------------------------------------

# the blob sha of the formula in the tap and its content in $WORK/tap.rb; no sha when the tap has no such file
if TAP_SHA=$(gh api "$ENDPOINT" --jq .sha 2>"$ERR"); then
    gh api "$ENDPOINT" -H "Accept: application/vnd.github.raw+json" >"$WORK/tap.rb" 2>"$ERR" ||
        die "cannot read $FORMULA in $TAP: $(gh_err)"
else
    # only an explicit 404 means there is no formula yet; any other error stops here
    grep -Fq "HTTP 404" "$ERR" || die "cannot read $FORMULA in $TAP: $(gh_err)"
    TAP_SHA=""
    : >"$WORK/tap.rb"
fi

if [ -n "$TAP_SHA" ] && cmp -s "$WORK/formula.rb" "$WORK/tap.rb"; then
    echo "homebrew: $TAP $FORMULA is current ($TAG)"
    exit 0
fi
if [ "$MODE" = check ]; then
    if [ -z "$TAP_SHA" ]; then
        echo "homebrew: $TAP has no $FORMULA"
    else
        echo "homebrew: $TAP $FORMULA is stale: it is not the formula of $TAG"
    fi
    exit 1
fi

CONTENT=$(base64 <"$WORK/formula.rb" | tr -d '\n')
set -- -f "message=chore($NAME): update formula to $VERSION" -f "content=$CONTENT"
[ -z "$TAP_SHA" ] || set -- "$@" -f "sha=$TAP_SHA"
gh api -X PUT "$ENDPOINT" "$@" --jq .commit.sha >/dev/null 2>"$ERR" ||
    die "writing $FORMULA in $TAP failed: $(gh_err) (run scripts/homebrew.sh --publish again)"
echo "HOMEBREW_UPDATED $TAP $FORMULA $VERSION"

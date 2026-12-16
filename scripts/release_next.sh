#!/bin/bash
# Release the version in Cargo.toml: what the CM deploy «Выложить spruce-vcs» runs, from a clean checkout of a commit
# on main. Non-interactive, safe to run again: every stage that is already done is skipped.
#
#   scripts/release_next.sh
#
# 1. Refuses when the version files disagree (Cargo.toml, CHANGELOG.md, crates/spruce-vcs-py/pyproject.toml).
# 2. Prints `NOTHING_TO_RELEASE v<version>` and exits 0 when the version is already out everywhere: the tag in
#    the GitHub repository, the GitHub release with the 4 archives, the 4 crates on crates.io, `spruce-vcs` on PyPI.
# 3. Refuses when the checkout is dirty or HEAD is not on main of the GitHub repository.
# 4. Stages: (a) checks, (b) tag `v<version>` on HEAD and push it, (c) wait for the `release` workflow,
#    (d) `cargo publish` the crates that are not on crates.io yet, (e) final check of all of it.
#
# Access: only what the person already has: `gh auth login` (GitHub), `cargo login` (crates.io). PyPI is published by
# the `release` workflow (trusted publishing). The script never reads credential files, never prints the environment
# and never turns on tracing.
#
# Environment (all optional): RELEASE_POLL_SECONDS (pause between polls, default 10), RELEASE_RUN_APPEAR_TIMEOUT
# (seconds to wait for the `release` run to show up, default 300), RELEASE_INDEX_TIMEOUT (seconds to wait for a
# published crate in the crates.io index, default 600), RELEASE_PYPI_TIMEOUT (seconds to wait for PyPI to show the
# version after the `release` run this script watched, default 180), RELEASE_GH_REPO (owner/name, default from Cargo.toml's
# `repository`), RELEASE_GIT_REMOTE (the remote or URL to read `main` and the tags from and push the tag to; default
# `origin` when the checkout has it, else https://github.com/<owner/name>.git with `gh` as the credential helper, as a
# deploy checkout may have no `origin`).
#
# Exit: 0 released (or nothing to release), 1 refused or failed (one line saying why).
# Bash 3.2 (macOS /bin/bash): no mapfile, no associative arrays.

set +x
set -u
set -o pipefail

export GIT_TERMINAL_PROMPT=0 GH_PROMPT_DISABLED=1

ROOT=$(cd "$(dirname "$0")/.." && pwd) || exit 1
cd "$ROOT" || exit 1

POLL=${RELEASE_POLL_SECONDS:-10}
RUN_APPEAR_TIMEOUT=${RELEASE_RUN_APPEAR_TIMEOUT:-300}
INDEX_TIMEOUT=${RELEASE_INDEX_TIMEOUT:-600}
PYPI_TIMEOUT=${RELEASE_PYPI_TIMEOUT:-180}

# what .github/workflows/release.yml builds (job `build`), and the crates in dependency order
TARGETS="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin"
CRATES="spruce-vcs-merge spruce-vcs-core spruce-vcs-web spruce-vcs"

die() {
    echo "release_next: $*" >&2
    exit 1
}

stage() {
    printf '==> [%02d:%02d] %s\n' $((SECONDS / 60)) $((SECONDS % 60)) "$1"
}

# number of polls for a timeout (at least one)
tries_for() {
    local n
    if [ "$POLL" -gt 0 ] 2>/dev/null; then n=$(($1 / POLL)); else n=$1; fi
    [ "$n" -ge 1 ] || n=1
    echo "$n"
}

# --- the version and its files -------------------------------------------------------------------------------------

# the value of `version = "..."` in the [workspace.package] section of Cargo.toml
VERSION=$(awk '
    /^\[/ { on = ($0 == "[workspace.package]"); next }
    on && /^version[ \t]*=/ { sub(/^version[ \t]*=[ \t]*"/, ""); sub(/".*/, ""); print; exit }
' Cargo.toml)
[ -n "$VERSION" ] || die "Cargo.toml: no version in [workspace.package]"
TAG="v$VERSION"

# the `version = "..."` of a crate's entry in [workspace.dependencies]
dep_version() {
    awk -v name="$1" '
        /^\[/ { on = ($0 == "[workspace.dependencies]"); next }
        on && (index($0, name " ") == 1 || index($0, name "=") == 1) {
            if (match($0, /version[ \t]*=[ \t]*"[^"]*"/)) {
                v = substr($0, RSTART, RLENGTH); sub(/^version[ \t]*=[ \t]*"/, "", v); sub(/"$/, "", v); print v
            }
            exit
        }
    ' Cargo.toml
}

for dep in spruce-vcs-core spruce-vcs-web spruce-vcs-merge; do
    v=$(dep_version "$dep")
    [ "$v" = "$VERSION" ] ||
        die "Cargo.toml: [workspace.dependencies] $dep has version '${v:-none}', [workspace.package] has '$VERSION'"
done
grep -Fqx "## $VERSION" CHANGELOG.md || die "CHANGELOG.md: no '## $VERSION' line"
PYPROJECT=crates/spruce-vcs-py/pyproject.toml
grep -Fq 'dynamic = ["version"]' "$PYPROJECT" || die "$PYPROJECT: no 'dynamic = [\"version\"]' line"
if grep -Eq '^[[:space:]]*version[[:space:]]*=' "$PYPROJECT"; then
    die "$PYPROJECT: has a 'version =' line; the version must come from Cargo.toml (dynamic)"
fi

GH_REPO_NAME=${RELEASE_GH_REPO:-$(sed -n 's#^repository *= *"https://github.com/\([^"]*\)".*#\1#p' Cargo.toml | head -n 1)}
[ -n "$GH_REPO_NAME" ] || die "Cargo.toml: no github.com repository in [workspace.package]"
ACTIONS_URL="https://github.com/$GH_REPO_NAME/actions/workflows/release.yml"

# the GitHub repository in git: `origin` when the checkout has it, else its URL (a deploy checkout may have no remotes)
GIT_CRED=""
if [ -n "${RELEASE_GIT_REMOTE:-}" ]; then
    REMOTE=$RELEASE_GIT_REMOTE
elif git remote get-url origin >/dev/null 2>&1; then
    REMOTE=origin
else
    REMOTE="https://github.com/$GH_REPO_NAME.git"
    # push with the person's `gh auth login`, not with whatever helper the checkout has
    GIT_CRED=1
fi

# git with access to $REMOTE
rgit() {
    if [ -n "$GIT_CRED" ]; then
        git -c credential.helper= -c 'credential.helper=!gh auth git-credential' "$@"
    else
        git "$@"
    fi
}

# --- what is out already -------------------------------------------------------------------------------------------

# the commit the tag points to in the remote (peeled), or nothing
remote_tag_commit() {
    rgit ls-remote --tags "$REMOTE" 2>/dev/null | awk -v t="refs/tags/$TAG" '
        $2 == t { plain = $1 } $2 == t "^{}" { peeled = $1 }
        END { if (peeled != "") print peeled; else if (plain != "") print plain }
    '
}

# the archive names that the GitHub release lacks (empty: the release has all 4)
missing_archives() {
    local names t missing=""
    names=$(gh release view "$TAG" --repo "$GH_REPO_NAME" --json assets --jq '.assets[].name' 2>/dev/null) || names=""
    for t in $TARGETS; do
        echo "$names" | grep -Fqx "spruce-$TAG-$t.tar.gz" || missing="$missing spruce-$TAG-$t.tar.gz"
    done
    echo "${missing# }"
}

# is crate $1 at $VERSION in the crates.io sparse index
crate_published() {
    local c=$1 path
    path="$(printf %s "$c" | cut -c1-2)/$(printf %s "$c" | cut -c3-4)/$c"
    curl -fsS --retry 2 "https://index.crates.io/$path" 2>/dev/null | grep -Fq "\"vers\":\"$VERSION\""
}

missing_crates() {
    local c missing=""
    for c in $CRATES; do
        crate_published "$c" || missing="$missing $c"
    done
    echo "${missing# }"
}

pypi_published() {
    curl -fsS --retry 2 -o /dev/null "https://pypi.org/pypi/spruce-vcs/$VERSION/json" 2>/dev/null
}

# "<id> <url>" of the newest `release` workflow run for commit $1, or nothing
release_run() {
    [ -n "$1" ] || return 0
    gh run list --repo "$GH_REPO_NAME" --workflow release.yml --limit 30 --json databaseId,headSha,url \
        --jq ".[] | select(.headSha == \"$1\") | \"\(.databaseId) \(.url)\"" 2>/dev/null | head -n 1
}

# the link of the `release` run for commit $1, else the workflow's page
release_run_link() {
    local run
    run=$(release_run "$1")
    if [ -n "$run" ]; then echo "${run#* }"; else echo "$ACTIONS_URL"; fi
}

TAG_COMMIT=$(remote_tag_commit)
ARCHIVES_MISSING=$(missing_archives)
CRATES_MISSING=$(missing_crates)
if pypi_published; then PYPI=yes; else PYPI=no; fi

echo "release_next: $TAG: tag in $REMOTE: ${TAG_COMMIT:-no}; archives missing: ${ARCHIVES_MISSING:-none};" \
    "crates missing: ${CRATES_MISSING:-none}; PyPI: $PYPI"

if [ -n "$TAG_COMMIT" ] && [ -z "$ARCHIVES_MISSING" ] && [ -z "$CRATES_MISSING" ]; then
    if [ "$PYPI" = yes ]; then
        echo "NOTHING_TO_RELEASE $TAG"
        exit 0
    fi
    die "$TAG is out except on PyPI: rerun job \`pypi\` in run $(release_run_link "$TAG_COMMIT")"
fi

# --- the checkout --------------------------------------------------------------------------------------------------

rgit fetch -q "$REMOTE" refs/heads/main || die "git fetch $REMOTE main failed"
MAIN_COMMIT=$(git rev-parse -q --verify 'FETCH_HEAD^{commit}') || die "git fetch $REMOTE main: no FETCH_HEAD"
dirty=$(git status --porcelain) || die "git status failed"
[ -z "$dirty" ] || die "the checkout in $ROOT has uncommitted changes (git status --porcelain is not empty)"
HEAD_COMMIT=$(git rev-parse HEAD) || die "git rev-parse HEAD failed"
git merge-base --is-ancestor "$HEAD_COMMIT" "$MAIN_COMMIT" ||
    die "HEAD $HEAD_COMMIT is not on main of $REMOTE ($MAIN_COMMIT): release only a commit of main"
# refuse now rather than after the checks (stage b checks it again)
if [ -n "$TAG_COMMIT" ] && [ "$TAG_COMMIT" != "$HEAD_COMMIT" ]; then
    die "tag $TAG in $REMOTE is on $TAG_COMMIT, HEAD is $HEAD_COMMIT: not pushing anything"
fi

# --- (a) checks ----------------------------------------------------------------------------------------------------

stage "checks"
run_check() {
    echo "\$ $*"
    "$@" || die "check failed: $*"
}
run_check cargo fmt --all --check
run_check cargo clippy --workspace --all-targets -- -D warnings
run_check cargo test --workspace
run_check cargo package --workspace --exclude spruce-vcs-py

# --- (b) tag -------------------------------------------------------------------------------------------------------

stage "tag $TAG"
if [ -z "$TAG_COMMIT" ]; then
    local_tag=$(git rev-parse -q --verify "refs/tags/$TAG^{}" 2>/dev/null) || local_tag=""
    if [ -z "$local_tag" ]; then
        git tag "$TAG" "$HEAD_COMMIT" || die "git tag $TAG failed"
    elif [ "$local_tag" != "$HEAD_COMMIT" ]; then
        die "local tag $TAG is on $local_tag, HEAD is $HEAD_COMMIT: not pushing"
    fi
    rgit push "$REMOTE" "refs/tags/$TAG" || die "git push $REMOTE $TAG failed"
    echo "pushed $TAG on $HEAD_COMMIT"
elif [ "$TAG_COMMIT" = "$HEAD_COMMIT" ]; then
    echo "$TAG is already on HEAD $HEAD_COMMIT in $REMOTE"
else
    die "tag $TAG in $REMOTE is on $TAG_COMMIT, HEAD is $HEAD_COMMIT: not pushing anything"
fi

# --- (c) workflow release ------------------------------------------------------------------------------------------

stage "workflow release"
WATCHED=0
if [ -z "$ARCHIVES_MISSING" ]; then
    echo "the GitHub release $TAG has the 4 archives: skipping"
else
    run=""
    n=$(tries_for "$RUN_APPEAR_TIMEOUT")
    i=0
    while :; do
        run=$(release_run "$HEAD_COMMIT")
        [ -n "$run" ] && break
        i=$((i + 1))
        [ "$i" -lt "$n" ] || die "no release.yml run for $HEAD_COMMIT after ${RUN_APPEAR_TIMEOUT}s: $ACTIONS_URL"
        echo "waiting for the release.yml run of $HEAD_COMMIT"
        sleep "$POLL"
    done
    run_id=${run%% *}
    run_url=${run#* }
    echo "watching $run_url"
    gh run watch "$run_id" --repo "$GH_REPO_NAME" --exit-status ||
        die "workflow release failed: $run_url (rerun the failed jobs there, then run this again)"
    WATCHED=1
fi

# --- (d) crates.io -------------------------------------------------------------------------------------------------

stage "crates.io"
for c in $CRATES; do
    if crate_published "$c"; then
        echo "$c $VERSION is on crates.io: skipping"
        continue
    fi
    echo "\$ cargo publish -p $c"
    cargo publish -p "$c" || die "cargo publish -p $c failed"
    n=$(tries_for "$INDEX_TIMEOUT")
    i=0
    until crate_published "$c"; do
        i=$((i + 1))
        [ "$i" -lt "$n" ] || die "$c $VERSION is not in the crates.io index after ${INDEX_TIMEOUT}s"
        echo "waiting for $c $VERSION in the crates.io index"
        sleep "$POLL"
    done
done

# --- (e) final check -----------------------------------------------------------------------------------------------

stage "final check"
if [ "$WATCHED" = 1 ]; then
    # the run published to PyPI; its JSON API can lag a little behind
    n=$(tries_for "$PYPI_TIMEOUT")
    i=0
    until pypi_published; do
        i=$((i + 1))
        [ "$i" -lt "$n" ] || break
        echo "waiting for spruce-vcs $VERSION on PyPI"
        sleep "$POLL"
    done
fi
missing=""
a=$(missing_archives)
[ -z "$a" ] || missing="$missing; GitHub release $TAG: $a"
c=$(missing_crates)
[ -z "$c" ] || missing="$missing; crates.io: $c"
if ! pypi_published; then
    missing="$missing; PyPI: spruce-vcs $VERSION (rerun job \`pypi\` in run $(release_run_link "$(remote_tag_commit)"))"
fi
[ -z "$missing" ] || die "$TAG is not out: missing ${missing#; }"
echo "RELEASED $TAG"

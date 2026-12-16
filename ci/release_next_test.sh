#!/bin/bash
# Tests of scripts/release_next.sh, with no network: each case builds a temporary copy of the files the script reads
# (Cargo.toml, CHANGELOG.md, crates/spruce-vcs-py/pyproject.toml) and puts stub `git`, `gh`, `cargo`, `curl` and
# `sleep` first in PATH. The stubs log their calls and answer from the case's scenario files.
#
#   bash ci/release_next_test.sh      # exit 0: every case passed
#
# The script runs under /bin/bash (bash 3.2 on macOS); this file is bash 3.2 too.
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
SCRIPT="$HERE/../scripts/release_next.sh"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/release_next_test.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

V=1.2.3
HEAD_SHA=1111111111111111111111111111111111111111
OTHER_SHA=2222222222222222222222222222222222222222
RUN_URL=https://github.com/bobuk/spruce-vcs/actions/runs/4242
TARGETS="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin"
ALL_CRATES="spruce-vcs-merge spruce-vcs-core spruce-vcs-web spruce-vcs"

# fake secrets: their values must never reach the output
FAKE_GH_TOKEN=ghp_FAKEghTOKENvalue0001
FAKE_REGISTRY_TOKEN=cioFAKEregistryTOKEN0002
FAKE_CREDENTIALS_TOKEN=cioFAKEcredentialsFILE0003

FAILED=0
PASSED=0

# --- the stubs -----------------------------------------------------------------------------------------------------
BIN="$WORK/bin"
mkdir -p "$BIN"

# like the CM deploy checkout: no remote at all, so anything that talks to a remote fails
cat >"$BIN/git" <<'EOF'
#!/bin/bash
S=$STUB_STATE
echo "git $*" >>"$S/log"
case "$1" in
    status) [ -f "$S/dirty" ] && echo " M Cargo.toml"; exit 0 ;;
    rev-parse)
        case "$*" in
            "rev-parse HEAD") echo "$STUB_HEAD" ;;
            *) exit 1 ;;
        esac ;;
    fetch | ls-remote | push | pull)
        echo "fatal: 'origin' does not appear to be a git repository" >&2
        exit 128 ;;
    *) echo "stub git: unexpected: $*" >&2; exit 99 ;;
esac
EOF

cat >"$BIN/gh" <<'EOF'
#!/bin/bash
S=$STUB_STATE
echo "gh $*" >>"$S/log"
case "$1 $2" in
    "api repos/bobuk/spruce-vcs/git/ref/tags/v$STUB_VERSION")
        [ -f "$S/tag_api_error" ] && { echo "gh: Server Error (HTTP 502)" >&2; exit 1; }
        if [ -f "$S/remote_tag_annotated" ]; then echo "tag 9999999999999999999999999999999999999999"; exit 0; fi
        [ -f "$S/remote_tag" ] || { echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
        echo "commit $(cat "$S/remote_tag")" ;;
    "api repos/bobuk/spruce-vcs/git/tags/9999999999999999999999999999999999999999")
        echo "commit $(cat "$S/remote_tag_annotated")" ;;
    "api repos/bobuk/spruce-vcs/compare/"*)
        if [ -f "$S/not_on_main" ]; then echo diverged; else echo ahead; fi ;;
    "api repos/bobuk/spruce-vcs/git/refs")
        # -f ref=refs/tags/v<version> -f sha=<sha>
        [ "$4" = "ref=refs/tags/v$STUB_VERSION" ] || exit 98
        echo "${6#sha=}" >"$S/remote_tag"
        echo "refs/tags/v$STUB_VERSION" ;;
    "release view")
        [ -f "$S/assets" ] || { echo "release not found" >&2; exit 1; }
        cat "$S/assets" ;;
    "run list")
        # with run_late, the run shows up on the second look, as a just-pushed tag's run may
        if [ -f "$S/run_late" ]; then rm -f "$S/run_late"; exit 0; fi
        [ -f "$S/run" ] && cat "$S/run"
        exit 0 ;;
    "run watch")
        code=$(cat "$S/watch_exit" 2>/dev/null || echo 0)
        if [ "$code" = 0 ]; then
            # the workflow made the release and published to PyPI
            cp "$S/all_assets" "$S/assets"
            touch "$S/pypi"
        fi
        exit "$code" ;;
    *) echo "stub gh: unexpected: $*" >&2; exit 99 ;;
esac
EOF

cat >"$BIN/cargo" <<'EOF'
#!/bin/bash
S=$STUB_STATE
echo "cargo $*" >>"$S/log"
case "$1" in
    fmt | clippy | test | package) exit 0 ;;
    publish)
        [ "$2" = -p ] || exit 98
        echo "$3" >>"$S/pending"   # in the index after one more look
        echo "    Uploading $3 v$STUB_VERSION" ;;
    *) echo "stub cargo: unexpected: $*" >&2; exit 99 ;;
esac
EOF

cat >"$BIN/curl" <<'EOF'
#!/bin/bash
S=$STUB_STATE
url=""
for a in "$@"; do url=$a; done
echo "curl $url" >>"$S/log"
case "$url" in
    https://index.crates.io/*)
        crate=${url##*/}
        if grep -qx "$crate" "$S/index" 2>/dev/null; then
            if [ -f "$S/big_index" ]; then
                # an older release in a long index: the version's line first, then >64 KB (more than a pipe holds)
                printf '{"name":"%s","vers":"%s","deps":[]}\n' "$crate" "$STUB_VERSION"
                i=0
                while [ "$i" -lt 3000 ]; do
                    printf '{"name":"%s","vers":"9.%s.0","deps":[],"cksum":"%064d"}\n' "$crate" "$i" 0 || exit 23
                    i=$((i + 1))
                done
                exit 0
            fi
            printf '{"name":"%s","vers":"0.0.1","deps":[]}\n' "$crate"
            printf '{"name":"%s","vers":"%s","deps":[]}\n' "$crate" "$STUB_VERSION"
            exit 0
        fi
        if grep -qx "$crate" "$S/pending" 2>/dev/null; then echo "$crate" >>"$S/index"; fi
        exit 22 ;;
    https://pypi.org/pypi/spruce-vcs/*/json)
        [ -f "$S/pypi" ] && exit 0
        exit 22 ;;
    *) echo "stub curl: unexpected: $url" >&2; exit 99 ;;
esac
EOF

cat >"$BIN/sleep" <<'EOF'
#!/bin/bash
echo "sleep $*" >>"$STUB_STATE/log"
EOF

chmod +x "$BIN"/*

# --- a case --------------------------------------------------------------------------------------------------------

# new_case NAME: a fresh copy of the files and a fresh scenario; sets CASE (the copy) and STATE (the scenario)
new_case() {
    CASE_NAME=$1
    CASE="$WORK/$1/repo"
    STATE="$WORK/$1/state"
    mkdir -p "$CASE/scripts" "$CASE/crates/spruce-vcs-py" "$STATE" "$WORK/$1/home/.cargo"
    cp "$SCRIPT" "$CASE/scripts/release_next.sh"
    cat >"$CASE/Cargo.toml" <<EOF
[workspace]
members = ["crates/spruce-vcs-core", "crates/spruce-vcs-web", "crates/spruce-vcs-merge", "crates/spruce-vcs", "crates/spruce-vcs-py"]
resolver = "3"

[workspace.package]
version = "$V"
edition = "2024"
license = "MIT"
repository = "https://github.com/bobuk/spruce-vcs"

[workspace.dependencies]
spruce-vcs-core = { path = "crates/spruce-vcs-core", version = "$V" }
spruce-vcs-web = { path = "crates/spruce-vcs-web", version = "$V" }
spruce-vcs-merge = { path = "crates/spruce-vcs-merge", version = "$V", default-features = false }
serde = { version = "1", features = ["derive"] }
EOF
    printf '# Changelog\n\n## %s\n\nSomething new.\n\n## 0.0.1\n\nThe first.\n' "$V" >"$CASE/CHANGELOG.md"
    cat >"$CASE/crates/spruce-vcs-py/pyproject.toml" <<'EOF'
[build-system]
requires = ["maturin>=1.8,<2"]
build-backend = "maturin"

[project]
name = "spruce-vcs"
requires-python = ">=3.9"
dynamic = ["version"]
EOF
    printf '[registry]\ntoken = "%s"\n' "$FAKE_CREDENTIALS_TOKEN" >"$WORK/$1/home/.cargo/credentials.toml"
    : >"$STATE/log"
    : >"$STATE/index"
    : >"$STATE/pending"
    for t in $TARGETS; do
        echo "spruce-v$V-$t.tar.gz"
        echo "spruce-v$V-$t.tar.gz.sha256"
    done >"$STATE/all_assets"
    echo "4242 $RUN_URL" >"$STATE/run"
}

# scenario helpers
released_everywhere() {
    echo "$HEAD_SHA" >"$STATE/remote_tag"
    cp "$STATE/all_assets" "$STATE/assets"
    for c in $ALL_CRATES; do echo "$c"; done >"$STATE/index"
    touch "$STATE/pypi"
}

# run the script in the case (extra VAR=value arguments go into its environment); sets OUT (stdout and stderr) and CODE
run_script() {
    OUT=$(cd "$CASE" && env -i \
        PATH="${CASE_BIN:-$BIN}:/usr/bin:/bin" \
        HOME="$WORK/$CASE_NAME/home" \
        TMPDIR="${TMPDIR:-/tmp}" \
        STUB_STATE="$STATE" STUB_VERSION="$V" STUB_HEAD="$HEAD_SHA" \
        GH_TOKEN="$FAKE_GH_TOKEN" CARGO_REGISTRY_TOKEN="$FAKE_REGISTRY_TOKEN" \
        RELEASE_POLL_SECONDS=1 RELEASE_RUN_APPEAR_TIMEOUT=5 RELEASE_INDEX_TIMEOUT=5 RELEASE_PYPI_TIMEOUT=3 \
        "$@" /bin/bash "$CASE/scripts/release_next.sh" 2>&1)
    CODE=$?
}

CASE_OK=1
fail() {
    echo "  FAIL ($CASE_NAME): $*"
    CASE_OK=0
}
expect_code() { [ "$CODE" = "$1" ] || fail "exit $CODE, want $1"; }
expect_nonzero() { [ "$CODE" != 0 ] || fail "exit 0, want non-0"; }
expect_out() { echo "$OUT" | grep -Fq -- "$1" || fail "output lacks: $1"; }
expect_log() { grep -Fq -- "$1" "$STATE/log" || fail "no call: $1"; }
expect_no_log() { ! grep -Fq -- "$1" "$STATE/log" || fail "unexpected call: $1"; }
no_secrets() {
    local s
    for s in "$FAKE_GH_TOKEN" "$FAKE_REGISTRY_TOKEN" "$FAKE_CREDENTIALS_TOKEN"; do
        echo "$OUT" | grep -Fq -- "$s" && fail "a secret value is in the output"
    done
    return 0
}
end_case() {
    no_secrets
    # the deploy checkout has no remote: git must never be asked to reach one
    grep -Eq '^git (fetch|ls-remote|push|pull|remote)' "$STATE/log" && fail "the script used a git remote"
    if [ "$CASE_OK" = 1 ]; then
        PASSED=$((PASSED + 1))
        echo "ok   $CASE_NAME"
    else
        FAILED=$((FAILED + 1))
        echo "--- output of $CASE_NAME (exit $CODE):"
        echo "$OUT" | sed 's/^/  | /'
        echo "--- calls:"
        sed 's/^/  | /' "$STATE/log"
    fi
    CASE_OK=1
}

# --- the cases -----------------------------------------------------------------------------------------------------

new_case already_released
released_everywhere
run_script
expect_code 0
expect_out "NOTHING_TO_RELEASE v$V"
expect_no_log "cargo publish"
expect_no_log "git/refs"
end_case

# the version is on an early line of a long index file: a reader that stops at the match must not count as a failure
new_case already_released_big_index
released_everywhere
touch "$STATE/big_index"
run_script
expect_code 0
expect_out "NOTHING_TO_RELEASE v$V"
expect_no_log "cargo publish"
end_case

new_case dependency_version_mismatch
sed -i.bak 's/^spruce-vcs-web = { path = "crates\/spruce-vcs-web", version = "[^"]*"/spruce-vcs-web = { path = "crates\/spruce-vcs-web", version = "1.2.2"/' \
    "$CASE/Cargo.toml"
run_script
expect_nonzero
expect_out "spruce-vcs-web"
expect_out "1.2.2"
expect_out "Cargo.toml"
expect_no_log "cargo publish"
expect_no_log "git/refs"
end_case

new_case no_changelog_section
printf '# Changelog\n\n## Unreleased\n\nSomething new.\n' >"$CASE/CHANGELOG.md"
run_script
expect_nonzero
expect_out "CHANGELOG.md: no '## $V' line"
expect_no_log "git/refs"
end_case

new_case pyproject_static_version
printf '[project]\nname = "spruce-vcs"\nversion = "%s"\ndynamic = ["version"]\n' "$V" >"$CASE/crates/spruce-vcs-py/pyproject.toml"
run_script
expect_nonzero
expect_out "pyproject.toml: has a 'version =' line"
expect_no_log "git/refs"
end_case

new_case pyproject_not_dynamic
printf '[project]\nname = "spruce-vcs"\n' >"$CASE/crates/spruce-vcs-py/pyproject.toml"
run_script
expect_nonzero
expect_out "pyproject.toml: no 'dynamic = [\"version\"]' line"
end_case

new_case dirty_checkout
touch "$STATE/dirty"
run_script
expect_nonzero
expect_out "uncommitted changes"
expect_no_log "git/refs"
expect_no_log "cargo publish"
end_case

new_case not_on_main
touch "$STATE/not_on_main"
run_script
expect_nonzero
expect_out "is not on main in GitHub"
expect_no_log "git/refs"
end_case

new_case publish_the_rest
printf 'spruce-vcs-merge\nspruce-vcs-core\n' >"$STATE/index"
touch "$STATE/run_late"
run_script
expect_code 0
expect_out "RELEASED v$V"
expect_log "gh api repos/bobuk/spruce-vcs/compare/$HEAD_SHA...main --jq .status"
expect_log "gh api repos/bobuk/spruce-vcs/git/refs -f ref=refs/tags/v$V -f sha=$HEAD_SHA"
[ "$(cat "$STATE/remote_tag")" = "$HEAD_SHA" ] || fail "the tag is not on HEAD in GitHub"
expect_log "gh run watch 4242"
expect_log "sleep"
for check in "cargo fmt --all --check" "cargo clippy --workspace --all-targets -- -D warnings" \
    "cargo test --workspace" "cargo package --workspace --exclude spruce-vcs-py"; do
    expect_log "$check"
done
published=$(grep '^cargo publish' "$STATE/log" | tr '\n' '|')
[ "$published" = "cargo publish -p spruce-vcs-web|cargo publish -p spruce-vcs|" ] ||
    fail "published: '$published', want spruce-vcs-web then spruce-vcs"
# the tag is pushed after the checks, the crates after the workflow
order=$(grep -n -e '^cargo test' -e '^gh api repos/bobuk/spruce-vcs/git/refs' -e '^gh run watch' -e '^cargo publish -p spruce-vcs-web' "$STATE/log" |
    cut -d: -f1 | tr '\n' ' ')
sorted=$(echo "$order" | tr ' ' '\n' | grep . | sort -n | tr '\n' ' ')
[ "$order" = "$sorted" ] || fail "calls out of order: $order"
end_case

# a real git checkout with no remote at all, as CM's deploy checkout is: only `gh` reaches GitHub
new_case no_remote_real_git
NOGIT_BIN="$WORK/no_remote_real_git/bin"
mkdir -p "$NOGIT_BIN"
cp "$BIN/gh" "$BIN/cargo" "$BIN/curl" "$BIN/sleep" "$NOGIT_BIN/"
G() { git -C "$CASE" -c user.name=t -c user.email=t@t -c init.defaultBranch=main "$@"; }
if G init -q && G add -A && G commit -qm release; then
    REAL_HEAD=$(git -C "$CASE" rev-parse HEAD)
    [ -z "$(git -C "$CASE" remote)" ] || fail "setup: the checkout has a remote"
    CASE_BIN=$NOGIT_BIN run_script GIT_CONFIG_NOSYSTEM=1
    expect_code 0
    expect_out "RELEASED v$V"
    expect_log "gh api repos/bobuk/spruce-vcs/compare/$REAL_HEAD...main --jq .status"
    [ "$(cat "$STATE/remote_tag" 2>/dev/null)" = "$REAL_HEAD" ] || fail "the tag is not on the checkout's HEAD in GitHub"
    [ -z "$(git -C "$CASE" remote)" ] || fail "the script added a remote"
    [ -z "$(git -C "$CASE" tag)" ] || fail "the script made a local tag"
else
    fail "setup: git commit failed"
fi
end_case

new_case cm_deploy_commit
run_script CM_DEPLOY_COMMIT="$OTHER_SHA"
expect_code 0
expect_log "gh api repos/bobuk/spruce-vcs/compare/$OTHER_SHA...main --jq .status"
[ "$(cat "$STATE/remote_tag")" = "$OTHER_SHA" ] || fail "the tag is not on CM_DEPLOY_COMMIT"
end_case

new_case annotated_tag_on_head
echo "$HEAD_SHA" >"$STATE/remote_tag_annotated"
run_script
expect_code 0
expect_out "already on HEAD $HEAD_SHA"
expect_no_log "git/refs"
end_case

new_case tag_lookup_error
touch "$STATE/tag_api_error"
run_script
expect_nonzero
expect_out "cannot read tag v$V in GitHub"
expect_out "HTTP 502"
expect_no_log "cargo test"
expect_no_log "git/refs"
end_case

new_case stage_headers
run_script
expect_code 0
for s in "checks" "tag v$V" "workflow release" "crates.io" "final check"; do
    echo "$OUT" | grep -Eq "^==> \[[0-9][0-9]:[0-9][0-9]\] $s\$" || fail "no '==> [mm:ss] $s' header"
done
end_case

new_case tag_on_another_commit
echo "$OTHER_SHA" >"$STATE/remote_tag"
run_script
expect_nonzero
expect_out "$OTHER_SHA"
expect_out "$HEAD_SHA"
expect_no_log "git/refs"
expect_no_log "cargo publish"
expect_no_log "cargo test"
end_case

new_case tag_already_on_head
echo "$HEAD_SHA" >"$STATE/remote_tag"
run_script
expect_code 0
expect_out "RELEASED v$V"
expect_no_log "git/refs"
end_case

new_case release_run_failed
echo 1 >"$STATE/watch_exit"
run_script
expect_nonzero
echo "$OUT" | grep -F "release_next: " | grep -F "failed" | grep -Fq "$RUN_URL" || fail "no failure line with the run link"
expect_no_log "cargo publish"
end_case

new_case only_pypi_missing
released_everywhere
rm -f "$STATE/pypi"
run_script
expect_nonzero
expect_out "rerun job \`pypi\` in run $RUN_URL"
[ "$(echo "$OUT" | grep -c 'rerun job')" = 1 ] || fail "want one 'rerun job' line"
expect_no_log "cargo publish"
expect_no_log "git/refs"
expect_no_log "/compare/"
end_case

new_case no_release_run
rm -f "$STATE/run"
run_script
expect_nonzero
expect_out "no release.yml run"
expect_no_log "cargo publish"
end_case

# the repository's own files agree with each other (what the release task must leave behind)
ROOT="$HERE/.."
SAVED_V=$V
V=$(awk '/^\[/ { on = ($0 == "[workspace.package]") } on && /^version/ { gsub(/[^0-9A-Za-z.+-]|version/, ""); print; exit }' \
    "$ROOT/Cargo.toml")
new_case repository_files
cp "$ROOT/Cargo.toml" "$ROOT/CHANGELOG.md" "$CASE/"
cp "$ROOT/crates/spruce-vcs-py/pyproject.toml" "$CASE/crates/spruce-vcs-py/"
released_everywhere
run_script
expect_code 0
expect_out "NOTHING_TO_RELEASE v$V"
end_case
V=$SAVED_V

new_case no_secrets_in_script
grep -Eq '^[^#]*set -x|^[^#]*set -o xtrace' "$SCRIPT" && fail "the script turns tracing on"
grep -Eq '^[^#]*(credentials|printenv|declare -p|export -p)' "$SCRIPT" &&
    fail "the script reads credentials or prints the environment"
CODE=0
OUT=""
end_case

echo "release_next_test: $PASSED passed, $FAILED failed"
[ "$FAILED" = 0 ]

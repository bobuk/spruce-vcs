#!/bin/bash
# Tests of scripts/release_next.sh and scripts/homebrew.sh, with no network: each case builds a temporary copy of the
# files the scripts read (Cargo.toml, CHANGELOG.md, README.md, docs/ci.md, crates/spruce-vcs-py/pyproject.toml,
# packaging/homebrew/spruce.rb.in) and puts stub `git`, `gh`, `cargo`, `curl` and `sleep` first in PATH. The stubs
# log their calls and answer from the case's scenario files; the stub `gh` also plays the Homebrew tap.
#
#   bash ci/release_next_test.sh      # exit 0: every case passed
#
# The script runs under /bin/bash (bash 3.2 on macOS); this file is bash 3.2 too.
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
SCRIPT="$HERE/../scripts/release_next.sh"
HOMEBREW_SCRIPT="$HERE/../scripts/homebrew.sh"
TEMPLATE="$HERE/../packaging/homebrew/spruce.rb.in"
TAP_ENDPOINT=repos/bobuk-io/homebrew-tap/contents/Formula/spruce.rb
WORK=$(mktemp -d "${TMPDIR:-/tmp}/release_next_test.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

V=1.2.3
HEAD_SHA=1111111111111111111111111111111111111111
OTHER_SHA=2222222222222222222222222222222222222222
RUN_URL=https://github.com/bobuk/spruce-vcs/actions/runs/4242
CI_URL=https://github.com/bobuk/spruce-vcs/actions/runs/5151
CI_OLD_URL=https://github.com/bobuk/spruce-vcs/actions/runs/5050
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
        case "$*" in
            *isDraft*)
                if [ -f "$S/draft" ]; then echo "draft=true prerelease=false"; else echo "draft=false prerelease=false"; fi ;;
        esac
        cat "$S/assets" ;;
    "release download")
        # release download v<version> --repo <repo> --pattern <asset> --output -
        [ "$6 $8 $9" = "--pattern --output -" ] || exit 98
        grep -Fqx "$7" "$S/assets" 2>/dev/null || { echo "no assets match the file pattern" >&2; exit 1; }
        archive=${7%.sha256}
        printf '%s  %s\n' "$(printf '%s' "$archive" | shasum -a 256 | cut -c1-64)" "$archive" ;;
    "api repos/bobuk-io/homebrew-tap/contents/Formula/spruce.rb")
        [ -f "$S/tap_formula" ] || { echo '{"message":"Not Found","status":"404"}'; echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
        case "$3" in
            --jq) cat "$S/tap_sha" ;;
            -H) cat "$S/tap_formula" ;;
            *) exit 98 ;;
        esac ;;
    "api -X")
        # api -X PUT <tap endpoint> -f message=... -f content=<base64> [-f sha=...] --jq .commit.sha
        [ "$3 $4" = "PUT repos/bobuk-io/homebrew-tap/contents/Formula/spruce.rb" ] || exit 98
        shift 4
        : >"$S/put"
        while [ $# -gt 0 ]; do
            case "$1" in
                -f) echo "$2" >>"$S/put"; shift 2 ;;
                *) shift ;;
            esac
        done
        [ -f "$S/put_noop" ] && exit 0
        sed -n 's/^content=//p' "$S/put" | base64 --decode >"$S/tap_formula"
        echo 3333333333333333333333333333333333333333 >"$S/tap_sha"
        echo 4444444444444444444444444444444444444444 ;;
    "api repos/bobuk/spruce-vcs/actions/workflows/ci.yml/runs?head_sha="*"&event=push&branch=main")
        # each look takes the next line of `ci` (the last one stays): `error`, `none`, or the rows, split by `|`
        [ -s "$S/ci" ] || exit 0
        look=$(head -n 1 "$S/ci")
        if [ "$(grep -c '' "$S/ci")" -gt 1 ]; then sed 1d "$S/ci" >"$S/ci.next" && mv "$S/ci.next" "$S/ci"; fi
        case "$look" in
            error) echo "gh: Server Error (HTTP 503)" >&2; exit 1 ;;
            none) exit 0 ;;
            *) printf '%s\n' "$look" | tr '|' '\n' ;;
        esac ;;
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
    fmt | clippy | test | package)
        [ "$1" = "$(cat "$S/check_fails" 2>/dev/null)" ] && exit 1
        exit 0 ;;
    nextest)
        [ -f "$S/no_nextest" ] && { echo "error: no such command: \`nextest\`" >&2; exit 101; }
        exit 0 ;;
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
    mkdir -p "$CASE/scripts" "$CASE/crates/spruce-vcs-py" "$CASE/packaging/homebrew" "$CASE/docs" "$STATE" "$WORK/$1/home/.cargo"
    cp "$SCRIPT" "$CASE/scripts/release_next.sh"
    cp "$HOMEBREW_SCRIPT" "$CASE/scripts/homebrew.sh"
    cp "$TEMPLATE" "$CASE/packaging/homebrew/spruce.rb.in"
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
    printf '# spruce\n\n    sh install-spruce.sh latest "$HOME/.local/bin"\n' >"$CASE/README.md"
    printf '# spruce in CI\n\n      - uses: bobuk/spruce-vcs@v%s\n' "$V" >"$CASE/docs/ci.md"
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

# the formula of $V the tap must get: the case's template with the version and the stub's sha256 of each archive
expected_formula() {
    local t sum
    set -- -e "s/@VERSION@/$V/g"
    for t in $TARGETS; do
        sum=$(printf '%s' "spruce-v$V-$t.tar.gz" | shasum -a 256 | cut -c1-64)
        set -- "$@" -e "s/@SHA256_$(printf '%s' "$t" | tr 'a-z-' 'A-Z_')@/$sum/g"
    done
    sed "$@" "$CASE/packaging/homebrew/spruce.rb.in"
}

# the tap has a formula of another version
stale_formula() {
    expected_formula | sed "s/v$V/v0.0.1/g" >"$STATE/tap_formula"
    echo 5555555555555555555555555555555555555555 >"$STATE/tap_sha"
}

# scenario helpers
released_everywhere() {
    echo "$HEAD_SHA" >"$STATE/remote_tag"
    cp "$STATE/all_assets" "$STATE/assets"
    for c in $ALL_CRATES; do echo "$c"; done >"$STATE/index"
    touch "$STATE/pypi"
    expected_formula >"$STATE/tap_formula"
    echo 6666666666666666666666666666666666666666 >"$STATE/tap_sha"
}

# the tap got exactly the formula of $V, in one PUT with the commit message (and the sha of the file it replaced, $1)
expect_formula_written() {
    [ "$(grep -c "^gh api -X PUT $TAP_ENDPOINT" "$STATE/log")" = 1 ] || fail "want one PUT of the formula"
    grep -Fqx "message=chore(spruce): update formula to $V" "$STATE/put" 2>/dev/null || fail "PUT without the message"
    if [ -n "${1:-}" ]; then
        grep -Fqx "sha=$1" "$STATE/put" || fail "PUT without sha=$1"
    else
        ! grep -q '^sha=' "$STATE/put" || fail "PUT of a new file with a sha"
    fi
    expected_formula >"$STATE/expected.rb"
    cmp -s "$STATE/expected.rb" "$STATE/tap_formula" || fail "the tap's formula is not the rendered one"
    grep -q '@' "$STATE/tap_formula" && fail "a placeholder is left in the formula"
    grep -Fq "sha256 \"$(printf '%s' "spruce-v$V-aarch64-apple-darwin.tar.gz" | shasum -a 256 | cut -c1-64)\"" \
        "$STATE/tap_formula" || fail "the formula lacks the sha256 of the aarch64-apple-darwin archive"
    return 0
}

# run the script in the case (extra VAR=value arguments go into its environment); sets OUT (stdout and stderr) and CODE
run_script() {
    OUT=$(cd "$CASE" && env -i \
        PATH="${CASE_BIN:-$BIN}:/usr/bin:/bin" \
        HOME="$WORK/$CASE_NAME/home" \
        TMPDIR="${TMPDIR:-/tmp}" \
        STUB_STATE="$STATE" STUB_VERSION="$V" STUB_HEAD="$HEAD_SHA" \
        GH_TOKEN="$FAKE_GH_TOKEN" CARGO_REGISTRY_TOKEN="$FAKE_REGISTRY_TOKEN" \
        RELEASE_POLL_SECONDS=1 RELEASE_RUN_APPEAR_TIMEOUT=5 RELEASE_CI_APPEAR_TIMEOUT=3 RELEASE_CI_TIMEOUT=4 \
        RELEASE_INDEX_TIMEOUT=5 RELEASE_PYPI_TIMEOUT=3 \
        "$@" /bin/bash "$CASE/scripts/${RUN:-release_next.sh}" $RUN_ARGS 2>&1)
    CODE=$?
}

RUN_ARGS=""
CASE_OK=1
fail() {
    echo "  FAIL ($CASE_NAME): $*"
    CASE_OK=0
}
expect_code() { [ "$CODE" = "$1" ] || fail "exit $CODE, want $1"; }
expect_nonzero() { [ "$CODE" != 0 ] || fail "exit 0, want non-0"; }
expect_out() { echo "$OUT" | grep -Fq -- "$1" || fail "output lacks: $1"; }
expect_log() { grep -Fq -- "$1" "$STATE/log" || fail "no call: $1"; }
expect_calls() { # COUNT PREFIX: that many calls start with it
    local n
    n=$(grep -c "^$2" "$STATE/log")
    [ "$n" = "$1" ] || fail "$n calls of '$2', want $1"
}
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
expect_out "Formula/spruce.rb is current (v$V)"
expect_no_log "cargo publish"
expect_no_log "git/refs"
expect_no_log "api -X PUT"
end_case

# out everywhere but the tap has the formula of another version: only stage homebrew runs
new_case formula_stale
released_everywhere
stale_formula
run_script
expect_code 0
expect_out "RELEASED v$V (only the Homebrew formula was stale)"
expect_out "HOMEBREW_UPDATED bobuk-io/homebrew-tap Formula/spruce.rb $V"
echo "$OUT" | grep -Eq '^==> \[[0-9][0-9]:[0-9][0-9]\] homebrew$' || fail "no '==> [mm:ss] homebrew' header"
echo "$OUT" | grep -Fq NOTHING_TO_RELEASE && fail "NOTHING_TO_RELEASE with a stale formula"
expect_formula_written 5555555555555555555555555555555555555555
expect_no_log "cargo test"
expect_no_log "cargo publish"
expect_no_log "git/refs"
expect_no_log "/compare/"
end_case

# the tap has no formula yet: the PUT creates it (no sha)
new_case formula_missing_in_tap
released_everywhere
rm -f "$STATE/tap_formula" "$STATE/tap_sha"
run_script
expect_code 0
expect_formula_written ""
end_case

# a .sha256 is missing from the release: refuse, write nothing
new_case formula_missing_sha256
released_everywhere
stale_formula
grep -Fvx "spruce-v$V-x86_64-apple-darwin.tar.gz.sha256" "$STATE/all_assets" >"$STATE/assets"
run_script
expect_nonzero
expect_out "lacks: spruce-v$V-x86_64-apple-darwin.tar.gz.sha256"
expect_no_log "api -X PUT"
expect_no_log "release download"
end_case

new_case formula_draft_release
released_everywhere
stale_formula
touch "$STATE/draft"
run_script
expect_nonzero
expect_out "is a draft"
expect_no_log "api -X PUT"
end_case

# scripts/homebrew.sh on its own: prints the formula; --publish writes once, a second run finds it current
new_case homebrew_standalone
released_everywhere
stale_formula
RUN=homebrew.sh run_script
expect_code 0
expected_formula >"$STATE/expected.rb"
[ "$OUT" = "$(cat "$STATE/expected.rb")" ] || fail "the printed formula is not the rendered one"
expect_no_log "api -X PUT"
RUN=homebrew.sh RUN_ARGS=--check run_script
expect_code 1
expect_out "Formula/spruce.rb is stale"
RUN=homebrew.sh RUN_ARGS=--publish run_script
expect_code 0
expect_out "HOMEBREW_UPDATED bobuk-io/homebrew-tap Formula/spruce.rb $V"
RUN=homebrew.sh RUN_ARGS=--publish run_script
expect_code 0
expect_out "Formula/spruce.rb is current (v$V)"
expect_formula_written 5555555555555555555555555555555555555555
RUN=homebrew.sh RUN_ARGS=--check run_script
expect_code 0
RUN=homebrew.sh RUN_ARGS=--bogus run_script
expect_nonzero
expect_out "usage: scripts/homebrew.sh"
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

# the documents name this release or none; other programs and the past have numbers of their own
new_case documents_current
cat >"$CASE/README.md" <<EOF
Needs Git 2.38 or newer and Rust 1.88. \`spruce --version\` prints \`spruce $V (0123456789 2026-01-01)\`.
    sh install-spruce.sh latest "\$HOME/.local/bin"
    sh ci/install.sh $V /usr/local/bin
    cargo install spruce-vcs
    cargo install spruce-vcs --locked --version $V
    curl -O https://github.com/bobuk/spruce-vcs/releases/download/v$V/spruce-v$V-x86_64-unknown-linux-gnu.tar.gz
    spruce-vcs-core = "${V%.*}"
Tested with Codex 0.171.0 and Antigravity 1.6.2. Up to spruce 0.9.1 this was different, also before \`0.2.0\`.
EOF
cat >"$CASE/docs/ci.md" <<EOF
      - uses: actions/checkout@v4.1
      - uses: bobuk/spruce-vcs@v$V # a release tag
        with:
          version: latest # or the number of a release
      - uses: other/tool@v3.1.4
        with:
          version: 9.9.9
| \`version\` | \`latest\` | spruce release: \`latest\`, \`$V\` or \`v$V\`. |
    SPRUCE_VERSION: v$V
EOF
released_everywhere
run_script
expect_code 0
expect_out "NOTHING_TO_RELEASE v$V"
end_case

# every way to name another release, in either document, stops the release before anything is asked or done
stale_document() { # NAME FILE LINE
    new_case "$1"
    printf '%s\n' "$3" >>"$CASE/$2"
    run_script
    expect_code 1
    expect_out "$2:$(grep -c '' "$CASE/$2"): "
    expect_out "names another release of spruce than $V"
    [ ! -s "$STATE/log" ] || fail "something was called before the refusal: $(head -n 1 "$STATE/log")"
    end_case
}
stale_document readme_stale_output README.md 'It prints `spruce 1.2.2 (0123456789 2026-01-01)`.'
stale_document readme_stale_install README.md '    sh install-spruce.sh v1.2.2 "$HOME/.local/bin"'
stale_document readme_stale_cargo README.md '    cargo install spruce-vcs --locked --version 1.2.2'
stale_document readme_stale_library README.md 'spruce-vcs-core = "0.1"'
stale_document readme_stale_library_table README.md 'spruce-vcs-core = { default-features = false, version = "1.1" }'
stale_document readme_stale_archive README.md 'Unpack spruce-v1.2.2-aarch64-apple-darwin.tar.gz.'
stale_document readme_newer README.md '    sh install-spruce.sh 1.2.30 .'
stale_document readme_prerelease README.md '    sh install-spruce.sh 1.2.3-rc.1 .'
stale_document ci_stale_action docs/ci.md '      - uses: bobuk/spruce-vcs@v0.3.0 # a release tag (or a commit sha)'
stale_document ci_stale_input docs/ci.md "$(printf '      - uses: bobuk/spruce-vcs@main\n        with:\n          version: 1.2.2')"
stale_document ci_stale_comment docs/ci.md '          version: latest # or a spruce version: 0.2.0'
stale_document ci_stale_table docs/ci.md '| `version` | `latest` | spruce release: `latest`, `0.2.0` or `v0.2.0`. |'
stale_document ci_stale_variable docs/ci.md '    SPRUCE_VERSION: v0.2.0'
stale_document ci_stale_download docs/ci.md 'https://github.com/bobuk/spruce-vcs/releases/download/v1.2.2/SHA256SUMS'
stale_document ci_stale_after_past docs/ci.md 'Before spruce 1.0 it was different; use spruce 1.2.2.'

new_case document_missing
rm "$CASE/docs/ci.md"
run_script
expect_code 1
expect_out "docs/ci.md: no such file"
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
    "cargo nextest run --workspace" "cargo test --workspace --doc" "cargo package --workspace --exclude spruce-vcs-py"; do
    expect_log "$check"
done
expect_formula_written ""
published=$(grep '^cargo publish' "$STATE/log" | tr '\n' '|')
[ "$published" = "cargo publish -p spruce-vcs-web|cargo publish -p spruce-vcs|" ] ||
    fail "published: '$published', want spruce-vcs-web then spruce-vcs"
# the tag is pushed after the checks, the formula after the workflow, the crates after the formula
order=$(grep -n -e '^cargo test' -e '^gh api repos/bobuk/spruce-vcs/git/refs' -e '^gh run watch' -e '^gh api -X PUT' \
    -e '^cargo publish -p spruce-vcs-web' "$STATE/log" |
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
for s in "checks" "tag v$V" "workflow release" "homebrew" "crates.io" "final check"; do
    echo "$OUT" | grep -Eq "^==> \[[0-9][0-9]:[0-9][0-9]\] $s\$" || fail "no '==> [mm:ss] $s' header"
done
end_case

# --- stage "checks" and the workflow `ci`

# fmt, clippy and the tests ran here, once
expect_checked_here() {
    expect_calls 1 "cargo fmt --all --check"
    expect_calls 1 "cargo clippy --workspace --all-targets -- -D warnings"
    expect_calls 1 "cargo nextest run --workspace"
    expect_calls 1 "cargo test --workspace --doc"
    expect_calls 1 "cargo package --workspace --exclude spruce-vcs-py"
}
# they did not, `cargo package` did
expect_not_repeated() {
    expect_calls 0 "cargo fmt"
    expect_calls 0 "cargo clippy"
    expect_calls 0 "cargo nextest"
    expect_calls 0 "cargo test"
    expect_calls 1 "cargo package --workspace --exclude spruce-vcs-py"
    [ "$(echo "$OUT" | grep -c "^ci passed on .*$CI_URL\$")" = 1 ] || fail "want one line with the ci run's address"
}
# refused before any check: nothing is tagged or published
expect_refused_by_ci() {
    expect_code 1
    [ "$(echo "$OUT" | grep -c "^release_next: ci did not pass on .*$CI_URL\$")" = 1 ] ||
        fail "want one line of refusal with the ci run's address"
    expect_calls 0 "cargo"
    expect_no_log "git/refs"
    expect_no_log "api -X PUT"
}

new_case ci_success
echo "$HEAD_SHA completed success $CI_URL" >"$STATE/ci"
run_script
expect_code 0
expect_out "RELEASED v$V"
expect_not_repeated
expect_log "ci.yml/runs?head_sha=$HEAD_SHA&event=push&branch=main"
end_case

# a second start after the first one released: nothing is checked or published again
new_case ci_success_twice
echo "$HEAD_SHA completed success $CI_URL" >"$STATE/ci"
run_script
expect_code 0
: >"$STATE/log"
run_script
expect_code 0
expect_out "NOTHING_TO_RELEASE v$V"
expect_calls 0 "cargo"
end_case

# the run shows up late, waits in the queue, runs (one answer is lost), then passes
new_case ci_running_then_success
{
    echo none
    echo "$HEAD_SHA queued none $CI_URL"
    echo error
    echo "$HEAD_SHA in_progress none $CI_URL"
    echo "$HEAD_SHA completed success $CI_URL"
} >"$STATE/ci"
run_script
expect_code 0
expect_out "waiting for ci (in_progress): $CI_URL"
expect_log "sleep 1"
expect_calls 5 "gh api repos/bobuk/spruce-vcs/actions/workflows/ci.yml/runs"
expect_not_repeated
end_case

new_case ci_running_then_failed
printf '%s\n' "$HEAD_SHA in_progress none $CI_URL" "$HEAD_SHA completed failure $CI_URL" >"$STATE/ci"
run_script
expect_refused_by_ci
end_case

new_case ci_wait_over
echo "$HEAD_SHA in_progress none $CI_URL" >"$STATE/ci"
run_script
expect_code 0
expect_out "ci is still in_progress after 4s ($CI_URL): checking here"
expect_calls 4 "gh api repos/bobuk/spruce-vcs/actions/workflows/ci.yml/runs"
expect_checked_here
end_case

# the latest run decides, not an older one that passed
new_case ci_failed
echo "$HEAD_SHA completed failure $CI_URL|$HEAD_SHA completed success $CI_OLD_URL" >"$STATE/ci"
run_script
expect_refused_by_ci
end_case

new_case ci_cancelled
echo "$HEAD_SHA completed cancelled $CI_URL" >"$STATE/ci"
run_script
expect_refused_by_ci
end_case

new_case ci_skipped
echo "$HEAD_SHA completed skipped $CI_URL" >"$STATE/ci"
run_script
expect_code 0
expect_checked_here
end_case

new_case ci_no_run
run_script
expect_code 0
expect_out "no ci run for $HEAD_SHA after 3s: checking here"
expect_checked_here
end_case

new_case ci_no_answer
echo error >"$STATE/ci"
run_script
expect_code 0
expect_out "GitHub does not answer about the ci run of $HEAD_SHA (gh: Server Error (HTTP 503)): checking here"
expect_checked_here
end_case

new_case ci_run_of_another_commit
echo "$OTHER_SHA completed success $CI_URL" >"$STATE/ci"
run_script
expect_code 0
expect_out "no ci run for $HEAD_SHA"
expect_checked_here
end_case

# whatever GitHub says: it is not asked
new_case full_checks
echo "$HEAD_SHA completed failure $CI_URL" >"$STATE/ci"
run_script RELEASE_FULL_CHECKS=1
expect_code 0
expect_no_log "ci.yml"
expect_checked_here
end_case

new_case no_nextest
touch "$STATE/no_nextest"
run_script
expect_code 0
expect_no_log "cargo nextest run"
grep -Fqx "cargo test --workspace" "$STATE/log" || fail "no call: cargo test --workspace"
expect_no_log "--doc"
end_case

# `cargo package` still guards the release when ci passed
new_case package_fails
echo "$HEAD_SHA completed success $CI_URL" >"$STATE/ci"
echo package >"$STATE/check_fails"
run_script
expect_code 1
expect_out "check failed: cargo package"
expect_no_log "git/refs"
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

# the PUT went through but the tap still has the old formula: the final check names it
new_case final_check_formula
stale_formula
touch "$STATE/put_noop"
run_script
expect_nonzero
expect_out "Homebrew: bobuk-io/homebrew-tap Formula/spruce.rb is stale"
echo "$OUT" | grep -Fq "RELEASED" && fail "RELEASED with a stale formula"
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
cp "$ROOT/Cargo.toml" "$ROOT/CHANGELOG.md" "$ROOT/README.md" "$CASE/"
cp "$ROOT/docs/ci.md" "$CASE/docs/"
cp "$ROOT/crates/spruce-vcs-py/pyproject.toml" "$CASE/crates/spruce-vcs-py/"
released_everywhere
run_script
expect_code 0
expect_out "NOTHING_TO_RELEASE v$V"
end_case
V=$SAVED_V

new_case no_secrets_in_script
for f in "$SCRIPT" "$HOMEBREW_SCRIPT"; do
    grep -Eq '^[^#]*set -x|^[^#]*set -o xtrace' "$f" && fail "$f turns tracing on"
    grep -Eq '^[^#]*(credentials|printenv|declare -p|export -p)' "$f" &&
        fail "$f reads credentials or prints the environment"
done
CODE=0
OUT=""
end_case

echo "release_next_test: $PASSED passed, $FAILED failed"
[ "$FAILED" = 0 ]

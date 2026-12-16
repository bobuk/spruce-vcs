#!/bin/bash
# Regression test (r178): scripts/release_next.sh in a deploy checkout that has no `origin` remote, with real git.
# A local bare repository stands in for GitHub: git's `url.<bare>.insteadOf https://github.com/bobuk/spruce-vcs.git`
# (in a temporary global config) sends the script's GitHub URL there. `gh`, `cargo`, `curl` and `sleep` are stubs.
#
#   bash ci/release_next_no_origin_test.sh      # exit 0: passed
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
SCRIPT="$HERE/../scripts/release_next.sh"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/release_next_no_origin.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
V=1.2.3
TARGETS="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin"
S="$WORK/state"
BIN="$WORK/bin"
mkdir -p "$S" "$BIN" "$WORK/home"
: >"$S/index"

fail() {
    echo "FAIL: $*"
    echo "--- output (exit $CODE):"
    echo "$OUT" | sed 's/^/  | /'
    exit 1
}

# --- stubs (everything but git) -----------------------------------------------------------------------------------
cat >"$BIN/gh" <<'EOF'
#!/bin/bash
S=$STUB_STATE
case "$1 $2" in
    "release view") [ -f "$S/released" ] || exit 1
        for t in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin; do
            echo "spruce-v$STUB_VERSION-$t.tar.gz"
        done ;;
    "run list") echo "4242 https://github.com/bobuk/spruce-vcs/actions/runs/4242" ;;
    "run watch") touch "$S/released" "$S/pypi" ;;
    "auth git-credential") exit 0 ;;
    *) echo "stub gh: unexpected: $*" >&2; exit 99 ;;
esac
EOF
cat >"$BIN/cargo" <<'EOF'
#!/bin/bash
case "$1" in
    fmt | clippy | test | package) exit 0 ;;
    publish) echo "$3" >>"$STUB_STATE/index" ;;
    *) exit 99 ;;
esac
EOF
cat >"$BIN/curl" <<'EOF'
#!/bin/bash
for a in "$@"; do url=$a; done
case "$url" in
    https://index.crates.io/*) grep -qx "${url##*/}" "$STUB_STATE/index" || exit 22
        printf '{"vers":"%s"}\n' "$STUB_VERSION" ;;
    https://pypi.org/*) [ -f "$STUB_STATE/pypi" ] || exit 22 ;;
    *) exit 99 ;;
esac
EOF
printf '#!/bin/bash\n' >"$BIN/sleep"
chmod +x "$BIN"/*

# --- "GitHub" and the deploy checkout --------------------------------------------------------------------------------
G() { git -c user.name=t -c user.email=t@t -c init.defaultBranch=main "$@"; }
SRC="$WORK/src"
mkdir -p "$SRC/scripts" "$SRC/crates/spruce-vcs-py"
cp "$SCRIPT" "$SRC/scripts/release_next.sh"
cat >"$SRC/Cargo.toml" <<EOF
[workspace.package]
version = "$V"
repository = "https://github.com/bobuk/spruce-vcs"

[workspace.dependencies]
spruce-vcs-core = { path = "crates/spruce-vcs-core", version = "$V" }
spruce-vcs-web = { path = "crates/spruce-vcs-web", version = "$V" }
spruce-vcs-merge = { path = "crates/spruce-vcs-merge", version = "$V" }
EOF
printf '# Changelog\n\n## %s\n' "$V" >"$SRC/CHANGELOG.md"
printf '[project]\nname = "spruce-vcs"\ndynamic = ["version"]\n' >"$SRC/crates/spruce-vcs-py/pyproject.toml"
G -C "$SRC" init -q && G -C "$SRC" add -A && G -C "$SRC" commit -qm release || exit 1
G clone -q --bare "$SRC" "$WORK/github.git" || exit 1

# the deploy checkout: the commit of main, and no remotes at all
DEPLOY="$WORK/deploy"
G init -q "$DEPLOY" && G -C "$DEPLOY" fetch -q "$WORK/github.git" main && G -C "$DEPLOY" checkout -q FETCH_HEAD || exit 1
[ -z "$(git -C "$DEPLOY" remote)" ] || { echo "setup: the deploy checkout has a remote"; exit 1; }
HEAD_SHA=$(git -C "$DEPLOY" rev-parse HEAD)

printf '[url "%s"]\n\tinsteadOf = https://github.com/bobuk/spruce-vcs.git\n' "$WORK/github.git" >"$WORK/gitconfig"

# --- run ---------------------------------------------------------------------------------------------------------
OUT=$(cd "$DEPLOY" && env -i PATH="$BIN:/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin" HOME="$WORK/home" \
    GIT_CONFIG_GLOBAL="$WORK/gitconfig" GIT_CONFIG_NOSYSTEM=1 TMPDIR="${TMPDIR:-/tmp}" \
    STUB_STATE="$S" STUB_VERSION="$V" RELEASE_POLL_SECONDS=1 RELEASE_RUN_APPEAR_TIMEOUT=2 \
    RELEASE_INDEX_TIMEOUT=2 RELEASE_PYPI_TIMEOUT=2 /bin/bash "$DEPLOY/scripts/release_next.sh" 2>&1)
CODE=$?

echo "$OUT" | grep -Fq "git fetch" && fail "the script could not fetch main"
[ "$CODE" = 0 ] || fail "exit $CODE, want 0"
echo "$OUT" | grep -Fq "RELEASED v$V" || fail "no RELEASED line"
TAGGED=$(git -C "$WORK/github.git" rev-parse -q --verify "refs/tags/v$V^{commit}") || fail "v$V is not in the GitHub repository"
[ "$TAGGED" = "$HEAD_SHA" ] || fail "v$V is on $TAGGED, want $HEAD_SHA"
[ -z "$(git -C "$DEPLOY" remote)" ] || fail "the script added a remote to the deploy checkout"
echo "release_next_no_origin_test: passed"

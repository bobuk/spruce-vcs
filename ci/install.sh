#!/bin/sh
# Install a released spruce binary (the GitHub Action in action.yml uses it; it works in any Linux or macOS CI job).
#
#   ci/install.sh [VERSION] [DIR]   # VERSION: latest (default), 0.2.0 or v0.2.0; DIR: where `spruce` goes (default .)
#
# Downloads spruce-<tag>-<target>.tar.gz from the release, checks its .sha256 and puts `spruce` into DIR.
# SPRUCE_RELEASES overrides https://github.com/bobuk/spruce-vcs/releases (a mirror, or file:// in tests).
# Needs curl and tar.
set -eu

VERSION="${1:-latest}"
DIR="${2:-.}"
BASE="${SPRUCE_RELEASES:-https://github.com/bobuk/spruce-vcs/releases}"

die() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

command -v curl >/dev/null 2>&1 || die "curl is not installed"

case "$(uname -s)/$(uname -m)" in
    Linux/x86_64 | Linux/amd64) TARGET=x86_64-unknown-linux-gnu ;;
    Linux/aarch64 | Linux/arm64) TARGET=aarch64-unknown-linux-gnu ;;
    Darwin/x86_64) TARGET=x86_64-apple-darwin ;;
    Darwin/arm64 | Darwin/aarch64) TARGET=aarch64-apple-darwin ;;
    *) die "no prebuilt spruce for $(uname -s) $(uname -m): build it with \`cargo install spruce-vcs\`" ;;
esac

case "$VERSION" in
    latest | "")
        # /releases/latest redirects to /releases/tag/<tag>: no API call, no token, no rate limit
        url="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$BASE/latest")" || die "cannot reach $BASE/latest"
        case "$url" in
            */tag/*) TAG="${url##*/tag/}" ;;
            *) die "cannot find the latest release ($BASE/latest went to $url)" ;;
        esac
        ;;
    v*) TAG="$VERSION" ;;
    *) TAG="v$VERSION" ;;
esac

NAME="spruce-$TAG-$TARGET"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
curl -fsSL -o "$TMP/$NAME.tar.gz" "$BASE/download/$TAG/$NAME.tar.gz" ||
    die "cannot download $BASE/download/$TAG/$NAME.tar.gz (is $TAG a spruce release?)"
curl -fsSL -o "$TMP/$NAME.tar.gz.sha256" "$BASE/download/$TAG/$NAME.tar.gz.sha256" ||
    die "cannot download the checksum $NAME.tar.gz.sha256"

if command -v sha256sum >/dev/null 2>&1; then
    got="$(sha256sum "$TMP/$NAME.tar.gz")"
else
    got="$(shasum -a 256 "$TMP/$NAME.tar.gz")"
fi
got="${got%% *}"
want="$(cut -d' ' -f1 "$TMP/$NAME.tar.gz.sha256")"
[ -n "$want" ] && [ "$got" = "$want" ] || die "checksum mismatch for $NAME.tar.gz: expected $want, got $got"

tar -xzf "$TMP/$NAME.tar.gz" -C "$TMP"
[ -f "$TMP/$NAME/spruce" ] || die "$NAME.tar.gz has no $NAME/spruce"
mkdir -p "$DIR"
cp "$TMP/$NAME/spruce" "$DIR/.spruce.tmp.$$"
chmod 755 "$DIR/.spruce.tmp.$$"
mv -f "$DIR/.spruce.tmp.$$" "$DIR/spruce"
printf 'installed %s/spruce (%s)\n' "$DIR" "$("$DIR/spruce" --version)" >&2

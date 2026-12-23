#!/bin/bash
# The installation of README.md, done on this machine as a reader would: the commands of its block `install`, in an empty
# home, with the real ci/install.sh and a real `spruce` built from this checkout, laid out like a release.
#
#   bash ci/quickstart_install_test.sh [SPRUCE]   # SPRUCE: the binary; default: `cargo build -p spruce-vcs`
#
# The only thing replaced is where the files come from: a server on 127.0.0.1 stands for raw.githubusercontent.com (in the
# command) and for the releases on GitHub (SPRUCE_RELEASES). The platform is that of this machine, as ci/install.sh finds
# out by itself: this says nothing about any other one. Nothing outside the temporary folder is written.
#
# SPRUCE_QUICKSTART_EVIDENCE=<folder>: what was done, on what and how long it took goes to <folder>/install.txt.
# Needs python3, curl, tar, git. Bash 3.2 (macOS /bin/bash).
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d "${TMPDIR:-/tmp}/quickstart_install.XXXXXX")
WORK=$(cd "$WORK" && pwd -P)
SERVER=
clean_up() {
    [ -z "$SERVER" ] || kill "$SERVER" 2>/dev/null || true
    rm -rf "$WORK"
}
trap clean_up EXIT

LOG="$WORK/log"
say() { printf '%s\n' "$*" | tee -a "$LOG"; }
die() {
    say "quickstart_install_test: FAILED: $*"
    keep_evidence
    exit 1
}
keep_evidence() {
    [ -n "${SPRUCE_QUICKSTART_EVIDENCE:-}" ] || return 0
    mkdir -p "$SPRUCE_QUICKSTART_EVIDENCE"
    cp "$LOG" "$SPRUCE_QUICKSTART_EVIDENCE/install.txt"
}

# --- the binary, and the release it is laid out as -----------------------------------------------------------------

if [ -n "${1:-}" ]; then
    BUILT=$1
else
    (cd "$ROOT" && cargo build --quiet --locked -p spruce-vcs)
    BUILT="${CARGO_TARGET_DIR:-$ROOT/target}/debug/spruce"
fi
[ -x "$BUILT" ] || die "no binary at $BUILT"
# (its own copy: a build that runs at the same time may put another one there)
cp "$BUILT" "$WORK/built"
BUILT="$WORK/built"
VERSION=$("$BUILT" --version) || die "$BUILT does not run"
NUMBER=$(printf '%s\n' "$VERSION" | cut -d' ' -f2)
TAG="v$NUMBER"

say "machine:  $(uname -s) $(uname -r) $(uname -m)"
say "binary:   $VERSION (built from this checkout)"

sum() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

# every target of the release is there; the archive of another platform holds no spruce, so taking the wrong one fails
HOST=$(rustc -vV | sed -n 's/^host: //p')
RELEASE="$WORK/www/releases/download/$TAG"
mkdir -p "$RELEASE" "$WORK/www/raw/bobuk/spruce-vcs/main/ci"
cp "$ROOT/ci/install.sh" "$WORK/www/raw/bobuk/spruce-vcs/main/ci/install.sh"
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin; do
    name="spruce-$TAG-$target"
    mkdir -p "$WORK/dist/$name"
    cp "$ROOT/LICENSE" "$ROOT/README.md" "$ROOT/CHANGELOG.md" "$WORK/dist/$name/"
    [ "$target" != "$HOST" ] || cp "$BUILT" "$WORK/dist/$name/spruce"
    tar -C "$WORK/dist" -czf "$RELEASE/$name.tar.gz" "$name"
    (cd "$RELEASE" && sum "$name.tar.gz" >"$name.tar.gz.sha256")
done
[ -f "$WORK/dist/spruce-$TAG-$HOST/spruce" ] || die "spruce has no release for $HOST"

# files as they are, and /releases/latest leads to the tag, as on GitHub
cat >"$WORK/server.py" <<'PY'
import functools, http.server, os, sys

class Handler(http.server.SimpleHTTPRequestHandler):
    def do_HEAD(self):
        self.answer(super().do_HEAD)

    def do_GET(self):
        self.answer(super().do_GET)

    def answer(self, file):
        if self.path == "/releases/latest":
            self.send_response(302)
            self.send_header("Location", "/releases/tag/" + sys.argv[2])
            self.send_header("Content-Length", "0")
            self.end_headers()
        elif self.path == "/releases/tag/" + sys.argv[2]:
            self.send_response(200)
            self.send_header("Content-Length", "0")
            self.end_headers()
        else:
            file()

handler = functools.partial(Handler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
with open(sys.argv[3] + ".new", "w") as f:
    f.write(str(server.server_address[1]))
os.rename(sys.argv[3] + ".new", sys.argv[3])
server.serve_forever()
PY
python3 "$WORK/server.py" "$WORK/www" "$TAG" "$WORK/port" >"$WORK/server.log" 2>&1 &
SERVER=$!
i=0
while [ ! -f "$WORK/port" ]; do
    i=$((i + 1))
    [ "$i" -le 100 ] || die "the server did not start: $(cat "$WORK/server.log")"
    sleep 0.1
done
URL="http://127.0.0.1:$(cat "$WORK/port")"

# --- the commands of the README ------------------------------------------------------------------------------------

# the block after `<!-- quickstart: install -->`
awk '
    $0 == "<!-- quickstart: install -->" { marked = 1; next }
    marked && $0 == "```sh" { inside = 1; marked = 0; next }
    inside && $0 == "```" { exit }
    inside { print }
    { marked = 0 }
' "$ROOT/README.md" >"$WORK/block"
[ -s "$WORK/block" ] || die "README.md has no block 'install'"
[ "$(grep -c 'https://' "$WORK/block")" = 1 ] || die "one address was expected in the block: $(cat "$WORK/block")"
sed "s#https://raw.githubusercontent.com/#$URL/raw/#" "$WORK/block" >"$WORK/block.here"
! cmp -s "$WORK/block" "$WORK/block.here" || die "the script of the block does not come from raw.githubusercontent.com"
say "commands: (README.md, block 'install')"
sed 's/^/    /' "$WORK/block" | tee -a "$LOG"

# Run a script as the reader's shell: an empty home, no git configuration, only the tools of the system.
reader() { # HOME SCRIPT
    mkdir -p "$1/work"
    (cd "$1/work" && env -i HOME="$1" PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="$WORK" LANG=C GIT_CONFIG_NOSYSTEM=1 \
        GIT_CONFIG_GLOBAL=/dev/null SPRUCE_RELEASES="$URL/releases" /bin/sh -e "$2")
}

# after the block, in the same shell: which spruce answers, and whether it works
cat "$WORK/block.here" - >"$WORK/install.sh" <<'EOS'
command -v spruce >"$HOME/which"
export GIT_CONFIG_GLOBAL="$HOME/identity"
git config --global user.name Reader
git config --global user.email reader@example.com
spruce init --create-remote remote.git app >/dev/null
cd app
spruce --json status >"$HOME/status.json"
spruce doctor >"$HOME/doctor.txt"
EOS

HOME1="$WORK/home"
BEGAN=$(python3 -c 'import time; print(time.time())')
reader "$HOME1" "$WORK/install.sh" >"$WORK/out" 2>&1 || die "the installation failed: $(cat "$WORK/out")"
TOOK=$(python3 -c "import time; print('%.2f' % (time.time() - $BEGAN))")
say "output:"
sed 's/^/    /' "$WORK/out" | tee -a "$LOG"

INSTALLED="$HOME1/.local/bin/spruce"
[ "$(cat "$HOME1/which")" = "$INSTALLED" ] || die "the shell finds $(cat "$HOME1/which"), not $INSTALLED"
cmp -s "$INSTALLED" "$BUILT" || die "another binary was installed than the one of this checkout"
grep -Fqx "$VERSION" "$WORK/out" || die "\`spruce --version\` of the block did not say '$VERSION'"
grep -q '"ok": *true' "$HOME1/status.json" || die "the installed spruce does not work: $(cat "$HOME1/status.json")"
grep -q '^spruce doctor: 0 blocker(s)' "$HOME1/doctor.txt" || die "doctor: $(cat "$HOME1/doctor.txt")"
grep -q "GET /releases/download/$TAG/spruce-$TAG-$HOST.tar.gz " "$WORK/server.log" || die "the archive for $HOST was not asked for"
say "installed: $INSTALLED, found in PATH, the binary of this checkout; init, status and doctor work"

# --- an archive that is not what its checksum says is not installed --------------------------------------------------

printf 'x' >>"$RELEASE/spruce-$TAG-$HOST.tar.gz"
if reader "$WORK/home2" "$WORK/block.here" >"$WORK/out2" 2>&1; then die "a damaged archive was installed"; fi
grep -q 'checksum mismatch' "$WORK/out2" || die "no word of the checksum: $(cat "$WORK/out2")"
[ ! -e "$WORK/home2/.local/bin/spruce" ] || die "a damaged archive left a spruce"
say "a damaged archive is refused"

say "seconds:  $TOOK (install, init, status and doctor, from a server on this machine)"
say "quickstart_install_test: passed on $HOST"
keep_evidence

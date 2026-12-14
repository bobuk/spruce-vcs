#!/bin/sh
# Build spruce from this checkout and install it into ${PREFIX:-$HOME/.local}/bin.
#
#   ./install.sh                     # -> ~/.local/bin/spruce (+ shell completions under ~/.local/share)
#   PREFIX=/opt/spruce ./install.sh  # -> /opt/spruce/bin/spruce
#   ./install.sh --no-completions    # binary only
#
# Needs: cargo (Rust >= 1.88), git >= 2.38 (spruce relies on `git merge-tree --write-tree`).
set -eu

PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin"
COMPLETIONS=1
for arg in "$@"; do
    case "$arg" in
        --no-completions) COMPLETIONS=0 ;;
        -h | --help)
            sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "install.sh: unknown argument: $arg" >&2
            exit 2
            ;;
    esac
done

say() { printf '%s\n' "$*"; }
die() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

case "$(uname -s)" in
    Darwin | Linux) ;;
    *) say "warning: spruce is developed on macOS and Linux; $(uname -s) is untested" >&2 ;;
esac

# git >= 2.38
command -v git >/dev/null 2>&1 || die "git is not installed (need git >= 2.38)"
GIT_VERSION="$(git --version | sed -n 's/^git version \([0-9][0-9]*\)\.\([0-9][0-9]*\).*/\1.\2/p')"
[ -n "$GIT_VERSION" ] || die "cannot parse \`git --version\`: $(git --version)"
GIT_MAJOR="${GIT_VERSION%%.*}"
GIT_MINOR="${GIT_VERSION#*.}"
if [ "$GIT_MAJOR" -lt 2 ] || { [ "$GIT_MAJOR" -eq 2 ] && [ "$GIT_MINOR" -lt 38 ]; }; then
    die "git $GIT_VERSION is too old: spruce needs git >= 2.38 (for \`git merge-tree --write-tree\`)"
fi

command -v cargo >/dev/null 2>&1 || die "cargo is not installed: get Rust from https://rustup.rs"

SRC="$(cd "$(dirname "$0")" && pwd)"
[ -f "$SRC/Cargo.toml" ] || die "run install.sh from a spruce checkout ($SRC has no Cargo.toml)"

say "building spruce (release) in $SRC"
cargo build --release --locked --manifest-path "$SRC/Cargo.toml"
TARGET_DIR="${CARGO_TARGET_DIR:-$SRC/target}"
BUILT="$TARGET_DIR/release/spruce"
[ -x "$BUILT" ] || die "build finished but $BUILT is missing"

mkdir -p "$BIN"
# install via a temporary name + rename, so a running spruce (e.g. `spruce serve`) is not overwritten in place
cp "$BUILT" "$BIN/.spruce.tmp.$$"
chmod 755 "$BIN/.spruce.tmp.$$"
mv -f "$BIN/.spruce.tmp.$$" "$BIN/spruce"
say "installed $BIN/spruce ($("$BIN/spruce" --version))"

if [ "$COMPLETIONS" = 1 ]; then
    SHARE="$PREFIX/share"
    mkdir -p "$SHARE/bash-completion/completions" "$SHARE/zsh/site-functions" "$SHARE/fish/vendor_completions.d"
    "$BIN/spruce" completions bash >"$SHARE/bash-completion/completions/spruce"
    "$BIN/spruce" completions zsh >"$SHARE/zsh/site-functions/_spruce"
    "$BIN/spruce" completions fish >"$SHARE/fish/vendor_completions.d/spruce.fish"
    say "completions: $SHARE/{bash-completion/completions/spruce,zsh/site-functions/_spruce,fish/vendor_completions.d/spruce.fish}"
fi

say ""
case ":$PATH:" in
    *":$BIN:"*) ;;
    *)
        say "note: $BIN is not on your PATH; add it, e.g.:"
        say "    export PATH=\"$BIN:\$PATH\""
        say ""
        ;;
esac
if [ "$COMPLETIONS" = 1 ]; then
    say "zsh: make sure $PREFIX/share/zsh/site-functions is in fpath before compinit:"
    say "    fpath=(\"$PREFIX/share/zsh/site-functions\" \$fpath)"
    say ""
fi
say "next steps:"
say "    cd your-project && spruce init --remote <git-url>   # or --create-remote ../project.git"
say "    spruce agent install claude                         # hooks + skill for Claude Code (--global: all repos)"
say "    spruce agent run \"Add a health check endpoint\"      # a task branch in its own worktree, agent launched"
say "    spruce serve --open                                 # review branches and agent steps in the browser"
say "    spruce merge <branch>                               # a human squash-merges into main"

#!/bin/sh
# The slides, then the clips and the rough cuts. `export.sh --record` plays the terminal scenes again first.
set -eu
cd "$(dirname "$0")"
if [ "${1:-}" = --record ]; then
    python3 clips.py --record
fi
python3 render.py
python3 clips.py --cut ru

Ложный отказ проверки старой версии в индексе

A Finding of the review after main of release04#01.

Severity: low
Place: scripts/release_next.sh:125

With `set -o pipefail` (line 29), `curl -fsS --retry 2 "https://index.crates.io/$path" 2>/dev/null | grep -Fq "\"vers\":\"$VERSION\""` fails with curl exit code 56 (write error on closed pipe) when `grep -Fq` matches an earlier line and exits before `curl` finishes streaming a >16 KB index file (reproduced live against `https://index.crates.io/to/ml/toml` for version 0.8.0). It does not break 0.4.0 or any latest release (last line of the index), but will falsely mark already-published crates as missing if run on an older commit once the crate index grows past ~16 KB. Use `grep -F ... >/dev/null` or capture `curl` output into a variable instead of `grep -Fq` under `pipefail`.
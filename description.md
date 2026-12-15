`spruce verify` in CI, and protecting main on a hosting

## What

Level 0 (SPEC §7) made easy to set up well, instead of a server mode.

- **GitHub Action** (`action.yml` at the root, composite; inputs `version` (default `latest`) and
  `working-directory`; outputs `violations` and `json`). Two steps, each a POSIX shell script that also works in other CIs:
  - `ci/install.sh [VERSION] [DIR]`: picks the release asset for the runner (`spruce-<tag>-<target>.tar.gz`, the
    names `release.yml` produces; Linux/macOS, x86_64/arm64), checks it against its `.sha256`, installs `spruce`.
    `latest` is resolved through the `/releases/latest` redirect (no API call, no token, no rate limit).
    `SPRUCE_RELEASES` overrides the base URL (used by the test with `file://`).
  - `ci/verify.sh [DIR]`: deepens a shallow clone (`--unshallow`) and fetches `refs/heads/*`,
    `refs/spruce/branches/*`, `refs/spruce/marks/*`, `refs/marks/*` from the remote (exit 6 if that fails: verify's
    own fetch tolerates being offline, and a partial view would hide violations); runs `spruce verify --json` (the
    verdict) and prints the human report; appends a job summary to `$GITHUB_STEP_SUMMARY` (headline, counts, a
    table of violations when `jq` is there, the report in `<details>`) and `violations=`/`json=` to `$GITHUB_OUTPUT`.
    Exit 0 / 1 / spruce's own code.
  - Not enabled in this repository's `ci.yml`, as asked.
- **`docs/ci.md`**: the workflow (push to main + schedule, since pushing marks and metadata starts no workflow),
  inputs/outputs, and a self-contained GitLab CI job doing the same (glibc image, `GIT_DEPTH: 0`, checksum, explicit
  fetch, JSON artifact).
- **README "Protecting main"**: only people update `main` (GitHub ruleset: Restrict updates / deletions / Block force
  pushes with a bypass list, no required PRs; agents on a write deploy key or a non-bypassing account/app, never a
  bypassing person's token; GitLab protected branch with Maintainers, agents on a deploy key not allowed there or a
  Developer token/account), `spruce verify` in CI, `.spruce/people.toml` (and that verify trusts the trailer text,
  so the ruleset is what stops a forger). What it means that neither hosting can protect `refs/spruce/*` /
  `refs/marks/*`: what verify catches, that a forged forward mark move looks real, that clones hold copies.
  Contents entry, link from the `verify` row, roadmap: server mode not planned for now.
- SPEC §7: one sentence that level 1 is not planned for now. CHANGELOG entry under Unreleased.

## Checked

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `GIT_CONFIG_GLOBAL=/dev/null cargo test --workspace --no-fail-fast`: all pass.
- New `crates/spruce-vcs/tests/ci_scripts.rs` (skips when `ci/` is absent, e.g. in a packaged crate):
  `verify.sh` on a `--depth 1` clone without spruce refs: deepened, refs fetched, exit 0, summary/outputs written;
  after a plain `git push` to main: exit 1, `no_trailers` in report, summary table (with `|` in the title escaped)
  and `violations=1`; outside a repository: exit 2, `failed (exit 2)`, empty `violations=`. `install.sh` against a
  release laid out on disk: `9.9.9` and `v9.9.9` install a working binary; a missing release and a checksum mismatch
  fail and install nothing. The same tests also pass with `/bin/dash` as `sh`.
- By hand: `ci/install.sh latest` and `0.1.0` against the real GitHub releases (got 0.2.0 and 0.1.0); `ci/verify.sh`
  on a fresh shallow clone of github.com/bobuk/spruce-vcs (10 landings, no violations, clone deepened, 15
  `refs/spruce/*` fetched, summary written); the GitLab job's script lines run under `bash -eo pipefail` on macOS
  with the darwin asset and `shasum` in place of `sha256sum` (exit 0).

## Left

- The action itself has not run on GitHub Actions (only its scripts, locally): `action.yml` needs one real run, e.g.
  in a scratch repository, before it is advertised. `docs/ci.md` says `bobuk/spruce-vcs@main` until a release tag
  contains `action.yml`.
- The GitLab job has not run on GitLab; the README's GitHub/GitLab settings are written from their documentation, not
  clicked through.
- Windows runners are not supported (no Windows release).
- The fetch narrows `refs/spruce/*` to `branches` and `marks` (all verify reads; journals can be large).
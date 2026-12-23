# `spruce verify` in CI

`spruce verify` checks `main` against spruce's rules: every commit is a spruce landing whose branch metadata says it
was merged as that commit, landed by someone `.spruce/people.toml` lists as a person (or an external agent acting for
one, or an agent that [main allowed to land](../README.md#landings-by-agents) right before that landing), and every mark moved only forward. It exits 1 on violations. A hosting does not know these rules, so run it in
CI; see [Protecting main](../README.md#protecting-main) for the part the hosting can enforce.

CI checkouts leave out what verify reads: they are shallow and do not fetch `refs/spruce/*` or `refs/marks/*`. Both
recipes below fetch them first.

Landings by agents are judged by the `.spruce/config.toml` and `.spruce/people.toml` of the commit before them, which is one
more reason for the full history. CI has no local `people.toml`: without the file on `main`, verify there cannot tell
whether the agent of a landing was registered. verify runs none of the project's checks and knows no result of them: the
agent runs those before it lands, and a CI job of the project on `main` is what repeats them.

A public repository, and one spruce cannot tell to be private, has only anonymous copies of the branch metadata, without
reviews ([Public repositories](../README.md#public-repositories)). CI checks its landings by them all the same, but it
reports each one that changed files protected by [`.spruce/owners`](../README.md#path-owners-spruceowners) as
`owner_evidence_missing`. The clone that landed them has the reviews: verify those there.

Pushing marks and branch metadata starts no workflow or pipeline (they are not branches), so run verify on a schedule
as well as on pushes to `main`.

## GitHub Actions

```yaml
# .github/workflows/spruce-verify.yml
name: spruce verify
on:
  push:
    branches: [main]
  schedule:
    - cron: "17 * * * *"
  workflow_dispatch:
permissions:
  contents: read
jobs:
  verify:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0 # optional: the action deepens a shallow clone itself
      - uses: bobuk/spruce-vcs@v0.3.0 # a release tag (or a commit sha)
        with:
          version: latest # or a spruce version: 0.2.0
```

The action (`action.yml` at the root of this repository) installs the spruce release for the runner (Linux or macOS,
x86_64 or arm64; the archive is checked against its `.sha256`), fetches the full history and the spruce refs, runs
`spruce verify --json`, prints the report, writes a job summary (a table of violations and the report) and fails on
violations.

| Input | Default | Meaning |
|---|---|---|
| `version` | `latest` | spruce release: `latest`, `0.2.0` or `v0.2.0`. |
| `working-directory` | `.` | The checkout to check. |

| Output | Meaning |
|---|---|
| `violations` | Number of violations; empty when verify itself failed (no repository, network). |
| `json` | Path of the `spruce verify --json` output (documented in [json.md](json.md#spruce-verify)). |

The work is done by two POSIX shell scripts that run in any CI with git and curl: `ci/install.sh [VERSION] [DIR]`
installs a release, `ci/verify.sh [DIR]` fetches, verifies and writes `$GITHUB_STEP_SUMMARY` and `$GITHUB_OUTPUT`
when they are set. `verify.sh` exits 0 without violations, 1 with violations, and with spruce's own code otherwise
(6 when the fetch fails: a partial view would hide violations).

## GitLab CI

```yaml
# .gitlab-ci.yml
spruce-verify:
  image: buildpack-deps:bookworm-scm # git >= 2.38 and curl; release binaries are built for glibc, not Alpine
  variables:
    GIT_DEPTH: 0 # the whole history: verify walks all of main
    SPRUCE_VERSION: v0.2.0
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
    - if: $CI_PIPELINE_SOURCE == "schedule" # add a schedule in Build → Pipeline schedules
  script:
    - name="spruce-$SPRUCE_VERSION-$(uname -m)-unknown-linux-gnu"
    - cd /tmp
    - curl -fsSLO "https://github.com/bobuk/spruce-vcs/releases/download/$SPRUCE_VERSION/$name.tar.gz"
    - curl -fsSLO "https://github.com/bobuk/spruce-vcs/releases/download/$SPRUCE_VERSION/$name.tar.gz.sha256"
    - sha256sum -c "$name.tar.gz.sha256" && tar -xzf "$name.tar.gz"
    - export PATH="/tmp/$name:$PATH"
    - cd "$CI_PROJECT_DIR"
    - git fetch --prune origin '+refs/heads/*:refs/remotes/origin/*' '+refs/spruce/branches/*:refs/spruce/branches/*'
      '+refs/spruce/marks/*:refs/spruce/marks/*' '+refs/marks/*:refs/marks/*'
    - code=0; spruce verify --json > spruce-verify.json || code=$?
    - spruce --color always verify || true
    - exit $code
  artifacts:
    when: always
    paths: [spruce-verify.json]
```

The job token can read the repository, so the fetch needs no extra credentials. GitLab has no job summary; the report
is in the job log and the JSON is kept as an artifact.

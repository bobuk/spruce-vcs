# spruce in CI

- [`spruce verify`](#spruce-verify): is `main` made of landings only?
- [Results of checks](#results-of-checks): what tests and linters said of a commit, kept with the task, and required
  for a landing.

## `spruce verify`

`spruce verify` checks `main` against spruce's rules: every commit is a spruce landing whose branch metadata says it
was merged as that commit, landed by someone `.spruce/people.toml` lists as a person (or an external agent acting for
one, or an agent that [main allowed to land](../README.md#landings-by-agents) right before that landing), and every mark moved only forward. It exits 1 on violations. A hosting does not know these rules, so run it in
CI; see [Protecting main](../README.md#protecting-main) for the part the hosting can enforce.

CI checkouts leave out what verify reads: they are shallow and do not fetch `refs/spruce/*` or `refs/marks/*`. Both
recipes below fetch them first.

Every landing is judged by the policy (`.spruce/people.toml`, `.spruce/verify.toml`, `merge.agent`) that `main` had right
before it, so verify needs the full history: in a shallow clone it stops with `incomplete_history` (exit 8) instead of
judging by half of it. CI has no local `people.toml`: without the file on `main`, verify there cannot tell who may land.
Landings by agents are judged by the same policy. verify runs none of the project's checks and does not ask for their
[results](#results-of-checks), which count before a landing: the agent runs the checks before it lands, and a CI job of
the project on `main` is what repeats them.

A public repository, and one spruce cannot tell to be private, has only anonymous copies of the branch metadata, without
reviews ([Public repositories](../README.md#public-repositories)). CI checks its landings by them all the same, but it
reports each one that changed files protected by [`.spruce/owners`](../README.md#path-owners-spruceowners) as
`owner_evidence_missing`. The clone that landed them has the reviews: verify those there.

Pushing marks and branch metadata starts no workflow or pipeline (they are not branches), so run verify on a schedule
as well as on pushes to `main`.

### Signed landings in CI

When `.spruce/people.toml` names [signing keys](../README.md#signed-landings), verify checks the signatures with
`ssh-keygen` and `gpg`, offline. CI needs public keys only, no private one, no agent and no git configuration:

- **SSH**: nothing. The public key is in the signature, and the fingerprint in `people.toml` says which one it must be.
- **OpenPGP**: the public key of each lander who has one, in gpg's keyring. Export them once
  (`gpg --armor --export <fingerprint> > ann.asc`) and keep them where the job can read them, for example in the
  repository. They are no secret, and nobody gains anything by changing them: verify goes by the full fingerprint in
  `people.toml`, so another key under Ann's name is `signature_wrong_key`, and a missing one `signature_unavailable`.
- **GitHub**: its public key, `curl -fsSL https://github.com/web-flow.gpg -o github.asc`, saved with the others, and its
  fingerprint under `[github]` in `people.toml`. Compare the fingerprint with the one GitHub documents.

By hand, from nothing, with `$REPOSITORY` (the address to clone) and `$PUBLIC_KEYS` (a folder with the `.asc` files):

<!-- realsign: clean -->
```sh
git clone -q "$REPOSITORY" checkout
cd checkout
git fetch -q --prune origin '+refs/heads/*:refs/remotes/origin/*' '+refs/spruce/branches/*:refs/spruce/branches/*' \
  '+refs/spruce/marks/*:refs/spruce/marks/*' '+refs/marks/*:refs/marks/*'
export GNUPGHOME="$(mktemp -d)"
gpg --batch --quiet --import "$PUBLIC_KEYS"/*.asc
spruce verify
```

It ends with 0 when all is well, with 1 when there is a violation, with 2 when the policy on `main` is malformed
(`bad_people`, `bad_verify_toml`), and with 8 when the history or a policy file is not here whole (`incomplete_history`,
`policy_unreadable`). `policy_not_trusted` is a warning: a file on `main` is not the policy in force, for the landing that
changed it did not pass. `policy_malformed` is a violation: a landing brought a file that could not be used, repaired
since. All of them: [json.md](json.md#spruce-verify). With the action, or `ci/verify.sh`, import the keys in a step before:

```yaml
      - name: Public keys of those who sign with OpenPGP, and of GitHub
        run: gpg --batch --import ci/keys/*.asc
```

### GitHub Actions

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
(6 when the fetch fails: a partial view would hide violations; 2 and 8: [above](#signed-landings-in-ci)).

### GitLab CI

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

## Results of checks

A task's record keeps which check looked at which commit and what it found. spruce runs no checks for a landing: a
command run with `spruce run --check`, a CI job, or another program says how it went, and the
[merge policy](../README.md#merge-policy) can require that it went well.

```sh
spruce run --check test -- cargo test        # run it on a clean checkout of HEAD and record how it ended
spruce check record lint --outcome success   # record what ran elsewhere
spruce status                                # what counts now, what is missing or stale, and the history
```

**A result** has a task, a full commit id, a name, `success` or `failure`, a time, an actor, and maybe a link. Results are
only added, never changed: the last one recorded for the same task, commit and name counts, the ones before stay as
history. A new commit has no results. One of another task or commit never counts, whatever its name.

- **`spruce run --check NAME [--task TASK] -- CMD`** records a success when CMD exits with 0. Another exit code, a signal,
  or a command that cannot start is a failure. The commit is the one that was checked out for the run (`--rev`, else
  `HEAD`), also when its branch has moved since. The task is `--task`, else the one that `--rev` names, else the current
  one. The exit code is CMD's; when CMD succeeded and its result could not be stored, it is that error's. `--take` with
  `--check` is refused before anything runs (`check_with_take`): the mix of several revisions is no commit, so there
  would be nothing to record a result of.
- **`spruce check record NAME --outcome success|failure`** records what a caller says. `--task` (default: the current
  one) and `--commit` (default: `HEAD`) are for CI, where HEAD is detached; `--completed-at` takes an RFC 3339 time
  (default: now), `--link` an `http` or `https` address, `--output TEXT` or `--output-file FILE` (`-`: stdin) what the
  check printed.
- **A name** is one line of at most 100 characters. Case matters.

### Required checks

```toml
# .spruce/config.toml
[merge]
required_checks = ["test", "lint"]
```

Every landing (`spruce merge`, `--stack`, `--dry-run`, the viewer's button, `Repo::branch_merge`, Python's `merge()`) then
needs, for each name, that the last result of this task at exactly the commit that lands is a success. Otherwise it is
refused with exit code 9, like the rest of the merge policy: `missing_checks` when there is no result there (the
message names the commit an older one is of), `failed_checks` when it is a failure. The names are in
`blockers[].checks`, and what to run in `blockers[].next`. No list, or an empty one, asks for nothing.

The names of the project's config in the work tree, of the one on `main` and of the personal one are added up: neither a
personal config nor the branch itself can take one away. `--override "<why>"` lets a landing past, and stays in the
task's record with the reason; it does not let past [path owners](../README.md#path-owners-spruceowners). The checks that
GitHub shows on a pull request (`spruce pr sync`) are only shown, as they were at the last sync: they never count here,
also when they have the same name. Record the result to make it count.

A [registered agent](../README.md#landings-by-agents) needs the same results to land its work, and has no `--override`. It
runs the checks itself, `spruce run --check test -- <command>` at the commit it then names with `spruce merge --agent <email>
--head <commit>`; the installed instructions say so, and to record nothing for a check it did not run. One that only CI
can run and record stops the agent until the result is there.

### From a program

`spruce-vcs-core` has what the commands use. CI tools, CM and Python record the same way as the CLI:

```rust
use spruce_vcs_core::{NewCheck, Outcome};

let new = NewCheck {
    task: Some("fix-login".into()),
    commit: Some(sha),
    link: Some(run_url),
    ..NewCheck::new("test", Outcome::Failure)
};
let recorded = repo.record_check(&new)?; // recorded.check, recorded.shared
let all = repo.checks("fix-login")?;     // every result, oldest first, without a fetch
let blockers = repo.merge_blockers("fix-login", None)?; // required checks included
```

In Python: `repo.record_check("test", "failure", task="fix-login", commit=sha, link=run_url)` and
`repo.checks("fix-login")`. Errors: `unknown_branch`, `unknown_commit`, `bad_check_name`, `bad_link`, `bad_time`, and those
of a push.

### GitHub Actions: a private repository

```yaml
# .github/workflows/checks.yml
name: checks
on:
  push:
    branches-ignore: [main]
permissions:
  contents: read
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Test
        run: ./test.sh
  record:
    needs: test
    if: always() && (needs.test.result == 'success' || needs.test.result == 'failure')
    runs-on: ubuntu-latest
    permissions:
      contents: write # to push the task's record, refs/spruce/branches/*
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - name: Install spruce
        run: |
          curl -fsSL -o "$RUNNER_TEMP/install.sh" https://raw.githubusercontent.com/bobuk/spruce-vcs/main/ci/install.sh
          sh "$RUNNER_TEMP/install.sh" latest "$RUNNER_TEMP/bin"
          echo "$RUNNER_TEMP/bin" >> "$GITHUB_PATH"
      - name: Record the result
        env:
          GH_TOKEN: ${{ github.token }} # spruce asks gh whether the repository is private
          RESULT: ${{ needs.test.result }}
        run: |
          git config user.name "github-actions[bot]"
          git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
          url="$GITHUB_SERVER_URL/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/attempts/$GITHUB_RUN_ATTEMPT"
          spruce check record test --outcome "$RESULT" --task "$GITHUB_REF_NAME" --commit "$GITHUB_SHA" --link "$url" ||
            echo "::warning::the result of this run was not recorded"
          test "$RESULT" = success
```

- **The outcome stays CI's own.** The job `test` ends as its command does. `record` runs after a success and after a
  failure (a cancelled run says nothing of the commit), records it, and then ends the same way. A result that cannot be
  recorded, for example of a branch that is no task, is a warning and turns nothing red or green; a landing that
  requires it finds it missing.
- **The commit is the tested one.** On `push`, `$GITHUB_SHA` is what `actions/checkout` checks out. On `pull_request` it
  is a merge commit GitHub made, which nobody will land: give both jobs' checkout
  `ref: ${{ github.event.pull_request.head.sha }}`, record that id (pass it in through `env:`), and take the task from
  `$GITHUB_HEAD_REF`.
- **Permissions.** The project's own code runs in `test`, with a token that can only read. Only `record`, which runs
  nothing of the project, may write. GitHub has no permission for some refs only: `contents: write` can push branches
  too, so protect `main` ([Protecting main](../README.md#protecting-main)). Do not put values such as a branch name into
  `run:` with `${{ }}`: a branch name can be a command. The variables above are safe.
- Pin the actions, and `latest`, to versions you have looked at. The version of spruce must know `spruce check`.

### GitHub Actions: a public repository

In a public repository, and in one spruce cannot tell to be private, **results stay in the clone that records them**: the
public copies of task records have no checks, as they have no reviews
([Public repositories](../README.md#public-repositories)). A runner is thrown away, so there is no use in recording there:
leave the job `record` out, and with it `contents: write`. Whoever lands records, in the clone they land from, what
GitHub says of the commit:

```sh
# record-ci.sh TASK: the last run of checks.yml on the task's published commit
set -eu
task=$1
commit=$(git rev-parse "refs/remotes/origin/$task")
run=$(gh run list --workflow checks.yml --commit "$commit" --limit 1 --json conclusion,url --jq '.[] | .conclusion + " " + .url')
case $run in
  "success "* | "failure "*)
    spruce check record test --outcome "${run%% *}" --task "$task" --commit "$commit" --link "${run#* }" ;;
  *) echo "no finished run of $commit" >&2; exit 1 ;;
esac
```

Runs of pull requests from forks get a token that can only read, and should: never use `pull_request_target` to check
out and run a fork's code, it would run with the rights of the repository.

### What is stored, and who sees it

| | This clone | Private repository on github.com | Public or unknown remote |
|---|---|---|---|
| Name, outcome, commit, task, time, actor | yes | yes | no |
| Link, without credentials | yes | yes | no |
| Output, when it was given | yes, `.git/spruce/check-output/`, for you alone | no | no |

- **Output is never taken by itself.** `spruce run --check` stores none; the journal has the command line and the exit
  code of a run, as without `--check`. What `--output` gives is cut to its last 16 KiB and stays in this clone: it goes with no
  push, no `spruce records publish` and no journal, and the published result does not say that there is some. `status`,
  `branch show` and the viewer show it here (the viewer not to guests).
  The files may be deleted. An agent's command line is part of its journal: give long output with `--output-file`, or it
  goes where the journal goes.
- **Redaction.** Output, link and actor pass the rules of the journal and `journal.redact_patterns` before anything is
  stored, whatever `journal.redact` says. A link loses its user and password, and the values of parameters that are named
  like a key (`token`, `sig`, `code`, ...). A name with something in it that would be redacted is refused
  (`bad_check_name`): two masked names would be the same. [Safe mode](../README.md#safe-mode) refuses a secret instead of
  masking it. Rules recognise forms, not meaning: do not put into a name or an address what readers of the repository may
  not know.
- **`records = "local"`** keeps results in this clone like the rest of the record; a later `spruce records publish` sends
  them, by the table above. The settings of the journal change nothing here, and those of the records nothing there.
- **The actor is a claim.** It is git's `user.name` where the result was recorded, like the author of the commit that
  brings it. Whoever may push to the repository can
  record any result under any name, a success too. This keeps a team from landing something unchecked by mistake; it is
  no proof and no access control. For that, have the hosting protect `main`.

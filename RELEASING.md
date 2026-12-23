# Releasing

## Through CM (the usual way)

Задача релиза поднимает версию и пишет раздел CHANGELOG; человек жмёт «Выложить spruce-vcs».

The release task is an ordinary Ticket: it sets the new version in `Cargo.toml` (`[workspace.package]` and the three
`[workspace.dependencies]` entries), updates `Cargo.lock`, sets the tag in the example of `docs/ci.md`
(`bobuk/spruce-vcs@v<version>`), and renames `## Unreleased` in `CHANGELOG.md` to
`## <version>`. It lands on `main` like any other change. Then the person presses «Выложить spruce-vcs» on the
Board; the deploy runs `scripts/release_next.sh` from a clean checkout of a `main` commit on the person's Mac.

What `scripts/release_next.sh` does:

1. Reads the version from `[workspace.package]` and refuses (one line, exit 1) when the three
   `[workspace.dependencies]` entries have another version, when `CHANGELOG.md` has no `## <version>` line, or when
   `crates/spruce-vcs-py/pyproject.toml` has a `version =` line or lacks `dynamic = ["version"]`. It refuses too when
   `README.md` or `docs/ci.md` tells the reader to use another release of spruce (`spruce-vcs@v...`, `install.sh ...`,
   `releases/download/v...` and the like); versions of other programs and the past ("before 0.9") do not count.
2. When the version is out everywhere (tag `v<version>` in the GitHub repository, the GitHub release with the 4 archives
   `spruce-v<version>-<target>.tar.gz`, the 4 crates on crates.io, `spruce-vcs` on PyPI, the formula of this version
   in the Homebrew tap), prints `NOTHING_TO_RELEASE v<version>` and exits 0: pressing the button again is harmless.
   When all is out but the formula is stale, it runs only the **homebrew** stage (below) and prints
   `RELEASED v<version> (only the Homebrew formula was stale)`. When only PyPI is missing, it exits 1 with the
   `release` run to rerun the `pypi` job in.
3. Refuses when the checkout has uncommitted changes or the commit is not on `main` in GitHub.
4. Runs the stages, each headed `==> [mm:ss] <stage>`:
   - **checks**: asks GitHub for the latest run of the workflow `ci` for the push of exactly this commit to `main`.
     Passed: formatting, clippy and the tests are not repeated, one line gives the run's address. Still going: waits
     for it (up to 30 minutes; one minute for a run that has not shown up yet). Failed or cancelled: refuses, tagging
     and publishing nothing. No run, no answer from GitHub, or the wait over: runs them here, `cargo fmt --all --check`,
     `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace` and
     `cargo test --workspace --doc` (`cargo test --workspace` when `cargo-nextest` is not installed).
     `RELEASE_FULL_CHECKS=1` runs them here without asking GitHub.
     `cargo package --workspace --exclude spruce-vcs-py` always runs here;
   - **tag**: creates `v<version>` on the commit in GitHub; goes on when GitHub already has it there; refuses,
     tagging nothing, when GitHub has it on another commit;
   - **workflow release**: waits for the `release.yml` run of HEAD (`gh run watch`); skipped when the release already
     has the 4 archives; on a failure prints the run's link;
   - **homebrew**: `scripts/homebrew.sh --publish` writes `Formula/spruce.rb` in the tap `bobuk-io/homebrew-tap`
     (below); nothing to do when the tap already has it;
   - **crates.io**: `cargo publish -p` for `spruce-vcs-merge`, `spruce-vcs-core`, `spruce-vcs-web`, `spruce-vcs`, in
     that order, skipping a crate already in the index and waiting for each in the index before the next;
   - **final check**: the release archives, the 4 crates, PyPI and the formula in the tap (`scripts/homebrew.sh
     --check`); one line naming what is missing, exit 1 if anything is.

After a failure: fix the cause (for a failed `ci` or `release` run, rerun its failed jobs on GitHub) and press the button
again. Every stage that is done is skipped, so a rerun picks up where the last one stopped. The poll intervals and
timeouts are environment variables (`RELEASE_POLL_SECONDS`, `RELEASE_CI_APPEAR_TIMEOUT`, `RELEASE_CI_TIMEOUT`,
`RELEASE_RUN_APPEAR_TIMEOUT`, `RELEASE_INDEX_TIMEOUT`, `RELEASE_PYPI_TIMEOUT`); `ci/release_next_test.sh` tests the script with stub tools and no network.

Access: the script uses only what the person's Mac already has: `gh auth login` (the GitHub tag, release and runs,
and the formula in `bobuk-io/homebrew-tap`) and `cargo login` (crates.io, `~/.cargo/credentials.toml`). PyPI needs
nothing on the Mac: the `release` workflow publishes there (trusted publishing, below). The script never reads
credential files, never prints the environment and never turns on tracing: its log is shown on the Board.

The script needs no git remote (CM's deploy checkout has none): it reaches GitHub only through `gh`, on the repository
in `Cargo.toml`'s `repository` (`RELEASE_GH_REPO` overrides). It reads the tag with
`gh api repos/<repo>/git/ref/tags/v<version>` (peeling an annotated tag), checks that the commit is on `main` with
`gh api repos/<repo>/compare/<commit>...main` (`ahead` or `identical`), and creates the tag with
`gh api repos/<repo>/git/refs` (a lightweight tag; it starts the `release` workflow like a pushed one). The commit is
`CM_DEPLOY_COMMIT` when CM sets it, else HEAD. No git credentials, no `git remote add`, no change to git config.

The deploy command (`scripts/release_next.sh`) is set in the Repository settings of CM, and only the person confirms
it there; neither a Ticket nor an agent changes it.

## By hand (the fallback)

1. Update the version in `Cargo.toml` (`[workspace.package]` and the three `[workspace.dependencies]` entries) and
   `Cargo.lock` (`cargo update --workspace`); `crates/spruce-vcs-py/pyproject.toml` needs no change, its version is
   dynamic (`dynamic = ["version"]`, maturin takes it from `Cargo.toml`). Add a section to `CHANGELOG.md` headed
   `## <version>`.
2. Check:
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   cargo package --workspace --exclude spruce-vcs-py   # builds every crate from its packaged sources
   ```
3. Land the change on `main`, then tag and push the tag to GitHub:
   ```sh
   git tag v<version> && git push origin main v<version>
   ```
   The `release` workflow builds `spruce` for Linux and macOS (x86_64 and arm64) and creates the GitHub release with
   the archives, their SHA-256 sums and the changelog section as notes. It also builds the Python bindings — an abi3
   wheel (Python 3.9+) for manylinux x86_64/aarch64 and macOS arm64/x86_64, and the sdist — attaches them to the
   release and publishes them to PyPI as `spruce-vcs`.

   PyPI uses trusted publishing, set up once: on pypi.org, a (pending) trusted publisher for project `spruce-vcs`,
   owner `bobuk`, repository `spruce-vcs`, workflow `release.yml`, environment `pypi`; and an environment named `pypi`
   in the GitHub repository's settings. A version already on PyPI cannot be uploaded again: bump the version.
4. Publish to crates.io, dependencies first (each waits until the previous one is in the index):
   ```sh
   cargo publish -p spruce-vcs-merge
   cargo publish -p spruce-vcs-core
   cargo publish -p spruce-vcs-web
   cargo publish -p spruce-vcs
   ```
   (or `cargo publish --workspace --exclude spruce-vcs-py`, which does the same in order.)
5. When the `release` workflow has made the GitHub release, update the Homebrew formula: `scripts/homebrew.sh --publish`.

The CLI's package is `spruce-vcs` (`spruce` is taken on crates.io); the binary it installs is `spruce`.

## Homebrew

`brew install bobuk-io/tap/spruce` installs the prebuilt archive of the latest release. The formula is
`packaging/homebrew/spruce.rb.in` with `@VERSION@` and one `@SHA256_<TARGET>@` per target (the target in capitals,
`-` as `_`, e.g. `@SHA256_AARCH64_APPLE_DARWIN@`); change the formula there, not in the tap: the next release (or
`scripts/homebrew.sh --publish`) writes it.

`scripts/homebrew.sh` renders it for the version in `Cargo.toml` with the sha256 from the release's 4
`spruce-v<version>-<target>.tar.gz.sha256` assets. It refuses, writing nothing, when the release is a draft or a
prerelease, or lacks an archive or its `.sha256`. With `--publish` it writes the result to `Formula/spruce.rb` in
`bobuk-io/homebrew-tap` through `gh api -X PUT repos/bobuk-io/homebrew-tap/contents/Formula/spruce.rb` (the person's
`gh` login, with the sha of the file it replaces, message `chore(spruce): update formula to <version>`) and prints
`HOMEBREW_UPDATED …`; when the tap already has exactly that content it writes nothing. Run it again on its own after a
failed homebrew stage. Without arguments it prints the formula; `--check` exits 0 when the tap has exactly it.
`HOMEBREW_TAP_REPO` overrides the tap. The tests are in `ci/release_next_test.sh`.

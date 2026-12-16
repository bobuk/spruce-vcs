Починить выкладку spruce-vcs

The deploy of spruce-vcs failed on commit 61271010796eed03997d18830d48d0e4d14804c0.

Failed check: release_next.sh `git fetch origin main` — deploy checkout has no 'origin' remote
Rollback: skipped: no deploy passed before
Failing line: release_next: git fetch origin main failed

The main work of the deploy may have passed: look for the cause where this line failed (when that is another Repository of the Project, see the `Needs: repository` rule below).

Find the cause in the Repository and fix it, so the next deploy passes. Do not deploy yourself: the next deploy goes after this Ticket lands.

When the cause is in another Repository of the Project, change nothing here. Write in `## Gaps` a line `Needs: repository <name>` and a line with a short why, for example `Needs: repository kit` and `the deploy reads kit's old config`. CM then makes a Ticket in that Repository, and this Ticket waits for it.

When the failing line comes from the deploy command itself (a shell syntax error in the command, or a command or file in it that does not exist), the cause is CM's deploy setting, not the Repository. Change nothing in the Repository and write in `## Gaps` a line `Cause in: deploy command` with a short why. Never add a script or file to make the command pass.

When the cause is outside every Repository of the Project (a server, an account, a service), change nothing here and write in `## Gaps` a line `Cause in: <place>` with a short why. A Run that ends with no change and no `Needs: repository` line does not count as a fix: the Ticket goes to Parking and the next deploy still waits.

Criteria:
1. The next deploy of spruce-vcs passes the step where it failed: release_next.sh `git fetch origin main` — deploy checkout has no 'origin' remote.
2. The cause is fixed in the Repository, or `## Gaps` names it with a `Needs: repository` or `Cause in:` line.

End of the deploy log:

```text
$ checkout 61271010796e
$ prepare: cargo fetch
$ deploy: scripts/release_next.sh
release_next: v0.4.0: tag in origin: no; archives missing: spruce-v0.4.0-x86_64-unknown-linux-gnu.tar.gz spruce-v0.4.0-aarch64-unknown-linux-gnu.tar.gz spruce-v0.4.0-aarch64-apple-darwin.tar.gz spruce-v0.4.0-x86_64-apple-darwin.tar.gz; crates missing: spruce-vcs-merge spruce-vcs-core spruce-vcs-web spruce-vcs; PyPI: no
fatal: 'origin' does not appear to be a git repository
fatal: Could not read from remote repository.

Please make sure you have the correct access rights
and the repository exists.
release_next: git fetch origin main failed
[cm] exit code 1
[cm] the deploy agent: rollback
```
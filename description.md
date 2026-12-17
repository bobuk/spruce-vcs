Release spruce 0.5.0: version bump, Cargo.lock and CHANGELOG section with a summary for CM (after gixignore)

Prepare release 0.5.0 in main. Publishing is not part of this Ticket: Deploy spruce-vcs (`scripts/release_next.sh`, see `RELEASING.md`) does it on the person's button.

Gate first. This release must contain Request 234 `gixignore` (`.gitignore` parsed by gix-ignore + gix-glob). When the Run starts, check `grep -Eq '^name = "(gix-ignore|ignore)"$' Cargo.lock` on the fresh base. If it fails (gixignore is not in main yet), make no release commit. Ask the person with `cm ask` whether to wait for gixignore or release without it, and follow the answer. If they say release without it, the gate check in `checks` may be dropped only on their written answer, which is quoted in the Report.

Criteria:
- Version 0.5.0 (not 0.4.2): since v0.4.1, main has new public API: modules `spruce_vcs_core::slot` (`Reuse`, `Reused`, `reuse`) and `spruce_vcs_core::gitfiles`, `spruce_vcs_merge::merge_files`, `Git::merge_base` / `Repo::merge_base`, `Repo::has_remote`. Check this against `git diff v0.4.1..HEAD` of the public items. In the Report, list the new public items and confirm that nothing public was removed or renamed.
- `Cargo.toml`: `[workspace.package] version = "0.5.0"`, and the three `[workspace.dependencies]` entries (`spruce-vcs-core`, `spruce-vcs-web`, `spruce-vcs-merge`) have `version = "0.5.0"`. `Cargo.lock` is updated with `cargo update --workspace`.
- `crates/spruce-vcs-py/pyproject.toml` is NOT changed: it keeps `dynamic = ["version"]` and has no `version =` line (maturin takes the version from Cargo.toml; `release_next.sh` refuses a `version =` line there). This corrects the Request text, which listed pyproject.toml among the files to change.
- `CHANGELOG.md`: the current `## Unreleased` heading becomes `## 0.5.0`. It is one section holding everything now under Unreleased, including the gixignore entry. A new empty `## Unreleased` goes above it. The first three `## ` headings are `Unreleased`, `0.5.0`, `0.4.1`.
- At the start of `## 0.5.0`, a short list headed `What CM changes for 0.5.0`. It points to the detailed paragraphs, which stay as they are (do not rewrite the Tickets' entries). Its items:
  (1) in CM, bump the pinned `spruce-vcs-core` from 0.4 to 0.5; the `spruce` binary on Machines must be 0.5.0 too (merge drivers, `journal record`);
  (2) in spruce mode, `cm_git::release_branch` + `cm_git::reuse_slot` + `spruce_life::run_started` in `SlotPool::prepare` / `steps::spruce_adopt` are replaced by one `slot::reuse(&Reuse { .. })`. The repair rule (`recreate`) stays, hooks and signing stay with CM, and the record at Run start is not pushed;
  (3) in `cm-git/src/spruce.rs` `write_adopt`, `git merge-base` becomes `r.merge_base(..)`. Optionally, `rev-parse` becomes `repo.git.rev(..)` and `remote get-url` becomes `repo.has_remote()` in `ready`/`merged`/`publish`;
  (4) the journal step (229) and the train need nothing more than the new version;
  (5) the `.gitignore` entry: what CM must change, taken from that entry's own note (or "nothing" if it needs nothing).
  The list also says that the public structs `Options`, `Identity` and `Adopt` did not change.
- Code, tests and `scripts/release_next.sh` do not change. No tag, no crates.io/PyPI publish, nothing on GitHub.
- Report (What / Checked / Left): why 0.5.0, with the new public API list; output of `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `GIT_CONFIG_GLOBAL=/dev/null cargo test --workspace` and `cargo package --workspace --exclude spruce-vcs-py`. Left: Deploy spruce-vcs does the release; CM moves to 0.5 in a separate Request.

## Files

- `Cargo.toml`
- `Cargo.lock`
- `CHANGELOG.md`
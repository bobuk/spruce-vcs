Release spruce 0.4.1 (or 0.5.0): version bump and CHANGELOG section

Prepare the spruce release that ships the speed-ups of Requests 211, 213, 214, 219 (journal steps, slot reuse, train calls, `journal_history`). The release itself (tag, archives, crates.io, PyPI) is done later by the Deploy «Выложить spruce-vcs» (`scripts/release_next.sh`), not by this Ticket.

Version choice: 0.4.1 if `## Unreleased` in CHANGELOG.md has only additions to the public API (expected: new module `spruce_vcs_core::journal_history`, hidden `journal::force_git_reads`). Check this against `git diff v0.4.0..main` over `pub` items of spruce-vcs-core, spruce-vcs-merge, spruce-vcs-web and spruce-vcs: a removal, a rename, a changed signature or a new field in `Options`/`Identity`/`Adopt` means 0.5.0 instead. The Report's What says which version and why.

Criteria:
- `Cargo.toml`: `[workspace.package] version` and the `version` of `spruce-vcs-core`, `spruce-vcs-web`, `spruce-vcs-merge` in `[workspace.dependencies]` are the new version; no `"0.4.0"` stays in Cargo.toml.
- `Cargo.lock` is updated only for workspace members (`cargo update --workspace`, as in RELEASING.md): only the versions of the five spruce-vcs packages change; `cargo metadata --locked` passes.
- `crates/spruce-vcs-py/pyproject.toml` is not changed (it has `dynamic = ["version"]`; the script forbids a `version =` line).
- `CHANGELOG.md`: the old `## Unreleased` header becomes `## <version>` with its text unchanged; a new empty `## Unreleased` is on top. The first `## ` header is `Unreleased`, the second is `## <version>`, nothing but blank lines between them, and no `## ` header appears twice.
- The diff touches only `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`. No code, `scripts/release_next.sh`, `RELEASING.md` or CHANGELOG section text changes.
- `bash ci/release_next_test.sh` passes, including its `repository_files` case on the repository's own files with the new version.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo package --workspace --exclude spruce-vcs-py` pass.
- Do not tag, publish, push or install the binary into `~/.local/bin` (AGENTS.md).
- «you check» [check: agent_account] After the person runs the Deploy «Выложить spruce-vcs», it ends with `RELEASED v<version>`. Read-only checks then show the tag `v<version>` and a GitHub release with archives (`gh release view v<version>`), and that crates.io (spruce-vcs-core, -merge, -web, spruce-vcs) and PyPI (spruce-vcs) have the version through their public JSON APIs. A second run gives `NOTHING_TO_RELEASE v<version>`.

## Files

- `Cargo.toml`
- `Cargo.lock`
- `CHANGELOG.md`
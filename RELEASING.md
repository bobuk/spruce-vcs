# Releasing

1. Update the version in `Cargo.toml` (`[workspace.package]` and the three `[workspace.dependencies]` entries) and
   `crates/spruce-vcs-py/pyproject.toml`; add a section to `CHANGELOG.md` headed `## <version>`.
2. Check:
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   cargo package --workspace --exclude spruce-vcs-py   # builds every crate from its packaged sources
   ```
3. Land the change on `main`, then tag and push the tag to GitHub:
   ```sh
   git tag v<version> && git push github main v<version>
   ```
   The `release` workflow builds `spruce` for Linux and macOS (x86_64 and arm64) and creates the GitHub release with
   the archives, their SHA-256 sums and the changelog section as notes.
4. Publish to crates.io, dependencies first (each waits until the previous one is in the index):
   ```sh
   cargo publish -p spruce-vcs-merge
   cargo publish -p spruce-vcs-core
   cargo publish -p spruce-vcs-web
   cargo publish -p spruce-vcs
   ```
   (or `cargo publish --workspace --exclude spruce-vcs-py`, which does the same in order.)

The CLI's package is `spruce-vcs` (`spruce` is taken on crates.io); the binary it installs is `spruce`.

Tests: the code merge driver hands lock files to the lock driver

Add two tests to crates/spruce-vcs/tests/lock_driver.rs that pin a fact CM relies on. When `spruce merge-driver code` gets a lock file, it hands it to the lock driver at once (`lockmerge::is_lock_file` at the top of `code_driver`, crates/spruce-vcs/src/main.rs:1307) and does not merge it as JSON or TOML. Use the file's helpers: have, tool_env, packages, pkg, crate_toml, and the npm and Cargo manifest builders of `npm_package_lock` and `cargo_lock`. No product code changes: not main.rs, not CODE_FILES, not the order of the .gitattributes lines. No CHANGELOG entry.

Criteria:
- New test `code_driver_hands_package_lock_over` (if npm is missing it returns with `eprintln!("npm not installed: skipped")`, like the other tests):
  1. Run `spruce init app --local-main`. Assert that `git check-attr merge package-lock.json` gives `spruce-code`.
  2. The base commit has package.json with some local `file:./…` packages and package-lock.json from `npm install --package-lock-only ... --offline`. Branch add-a adds dependency a and branch add-b adds b; each one updates the lock file.
  3. Take O/A/B of package-lock.json with `git show`. In the work tree, run `spruce merge-driver code O A B package-lock.json` with SPRUCE_MERGE_OURS=add-a and SPRUCE_MERGE_THEIRS=add-b. Separately, run `spruce merge-driver lock` on copies of the same inputs.
  4. Assert: both exit 0; the two results are equal byte for byte; the result has both a and b; there is no `<<<<<<<`; the code driver's stderr contains "regenerated with `npm install" and does not contain "merged by declarations".
- New test `code_driver_hands_cargo_lock_over` does the same with Cargo.toml and Cargo.lock: local path crates, `cargo update -w --offline`, tool_env. Two differences:
  - Assert that `git check-attr merge Cargo.lock` gives `spruce-lock`. CODE_FILES has no pattern that catches Cargo.lock: `*.toml` does not match it and there is no `*.lock`.
  - Call `spruce merge-driver code` directly, because the handoff goes by file name, not by attributes.
  The result equals the lock driver's byte for byte, and stderr contains "regenerated with `cargo update -w".
- The lock driver needs both sides from SPRUCE_MERGE_OURS and SPRUCE_MERGE_THEIRS. Set them in both runs; without them the lock is merged as text and the test would prove nothing.
- No network, and no dependence on the user's git config (use Env from tests/common).
- Rewrite the doc-comment of `write_attributes` in crates/spruce-vcs-core/src/lockmerge.rs so it says what the function really does:
  - It adds `<lock> merge=spruce-lock` lines and, after them, `<pattern> merge=spruce-code` lines.
  - So `*.json` overrides the package-lock.json line, and the lock file reaches the code driver, which hands it to the lock driver.
  - Name both tests: `code_driver_hands_package_lock_over` and `code_driver_hands_cargo_lock_over` in crates/spruce-vcs/tests/lock_driver.rs.
  The doc-comment of `is_lock_file` may point to the same tests. Only the comment text changes: no public item changes.
- Mutation check, reported and not committed: remove the handoff at main.rs:1307 for a moment. Both tests must go red. Write what failed in the Report, then put the code back.
- In the Report, say whether both tests ran or were skipped (npm present or not).
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass.

## Files

- `crates/spruce-vcs/tests/lock_driver.rs`
- `crates/spruce-vcs-core/src/lockmerge.rs`
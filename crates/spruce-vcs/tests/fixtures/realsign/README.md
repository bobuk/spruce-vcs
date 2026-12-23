# A commit GitHub signed

Saved for `tests/realsign.rs`, which verifies it offline, with no account.

- `github-pr.commit`: the commit object `42a046da7fe9df4edeae1aa50ece178da2ed1ff1`, byte for byte as
  `git cat-file commit` prints it. GitHub made and signed it when pull request
  [#28](https://github.com/bitfocus/companion-module-sennheiser-ewdx/pull/28) of the public repository
  `bitfocus/companion-module-sennheiser-ewdx` (MIT license) was squash-merged on its site: author `dependabot[bot]`,
  committer `GitHub <noreply@github.com>`. Fetched on 2026-12-23 with
  `git fetch --depth=1 --filter=tree:0 https://github.com/bitfocus/companion-module-sennheiser-ewdx <commit>`.
  Its id proves the bytes: `git hash-object -t commit --stdin < github-pr.commit`.
- `web-flow.asc`: the public keys GitHub signs with, as <https://github.com/web-flow.gpg> gave them on 2026-12-23:
  `968479A1AFF927E37D1A566BB5690EEEBB952194` (since 2024-01-16; it signed this commit) and
  `5DE3E0509C47EA3CF04A42D34AEE18F83AFDEB23` (before, expired).

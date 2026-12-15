Branch names with a slash

**What.** Branch names may now hold `/` (`feature/x`, `cm/<ticket>`) wherever spruce takes a new name: `start --name`, `worktree add`, `split --name`, `revert --name`, `branch adopt` / `Repo::branch_adopt`, stacks (`--on`). So `branch_adopt` can track CM's `cm/<ticket>` branches, and CM no longer has to write the metadata itself.

Audit of every place a branch name becomes something other than a ref:
- refs (`refs/heads/`, `refs/remotes/<remote>/`, `refs/spruce/branches/`): nested names already work; listing goes through `for-each-ref` (recursive) and reads the name from `branch.toml`.
- Worktree directory: `{branch}` used to become `-` for `/`, so `cm/t1` and `cm-t1` would get the same directory. Now it becomes `~`, which git does not allow in branch names, so it is unambiguous (`app-cm~t1`). New `ops::worktree::dir_name`.
- `.git/spruce/` files, journal fields, locks table, op log and `op undo`, trailers / `why` / `verify`, the merge drivers, JSON: they hold the full name as a string or a full ref name. No change needed; covered by the test.
- Viewer: links already encoded `/` as `%2F` (decoded after the path is split). Routing now also takes the rest of the path: GET `/branch/cm/t1`, POST `/branch/<name...>/<action>`.
- `branch list`: the name column grows to fit the longest name (at least 32 as before).
- Completions are static (clap); no branch names in them.
- `util::slug` is unchanged: names made from a summary never hold `/`.

Git's limit: `cm` and `cm/x` cannot both exist (a file/directory clash in refs). `validate_name` now checks local and remote branches, main and every spruce metadata ref (merged and closed branches keep their name) and fails with a usage error `name_clash` (exit 2) that names both branches, with `clashes_with` in `--json`. A name made from a summary gets a random suffix instead, as with `branch_exists`. Names that start with `<remote>/` or `refs/`, and `HEAD`, are refused (`bad_name`): they would be ambiguous with remote-tracking refs.

**Checked.**
- New `crates/spruce-vcs/tests/slash_names.rs`: the full cycle with `feat/a` (start --name, commit, push, finish, merge, `why`, `verify`), close / reopen / switch of `feat/b`, op log, split / start --on / revert with slash names, `worktree add` (`app-feat~c` next to `app-feat-c`) and `worktree remove`, `Repo::branch_adopt` of a plain-git `cm/t1` with push, the viewer (`/branches` links, `/branch/cm%2Ft1`, `/branch/cm/t1`, 404 for an unknown one, POST close of `feat%2Fb`). A second test covers the clash: `cm` vs `cm/t1`, `cm/t1/x`, `main/x`, a closed branch still holding its name, the suffix for a summary name, `bad_name` cases (`origin/x`, `refs/heads/x`, `a//b`, `a/`, `/a`, `a/.b`, `a.lock/b`), and `branch adopt cm`.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `GIT_CONFIG_GLOBAL=/dev/null cargo test --workspace`: all 44 test binaries pass.
- No changes to `Options`, `Identity`, `Adopt` or any existing public item or JSON field (`clashes_with` is a new error field).

**Left.**
- Clash detection sees what this clone has fetched; a branch that exists only on the remote and was never fetched still ends up as a git error on push (start / adopt fetch first, so this is a narrow race).
- Existing worktree directories made before this change are not renamed (no branch could have had `/` before, so none are affected).
- `spruce op undo` of an operation that both deleted `cm` and created `cm/x` in one go could hit git's file/directory clash when putting refs back; no spruce operation does that today.
- README's "there are no stacks" sentence in Core concepts is outdated (not part of this task).
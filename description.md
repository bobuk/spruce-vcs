Разбор .gitignore в снимке через gix-ignore 0.24 / gix-glob 0.29

The journal snapshot without git (crates/spruce-vcs-core/src/snapshot.rs) decides whether a path is ignored with the libraries gix-ignore 0.24 and gix-glob 0.29. Today our own port of git's wildmatch.c/dir.c in crates/spruce-vcs-core/src/ignore.rs does it; that parser goes. Use 0.24/0.29 because their rust-version is 1.88, like the workspace; 0.25/0.30 need 1.95.

Criteria:
- crates/spruce-vcs-core/Cargo.toml gets `gix-ignore = "0.24"` and `gix-glob = "0.29"`. Cargo.lock holds gix-ignore 0.24.x and gix-glob 0.29.x. Patterns are parsed with `Ignore { support_precious: false }` (a `$x` pattern means the file `$x`). Matching uses `Case::Sensitive`: `core.ignorecase` still goes to git.
- Remove from ignore.rs: `wildmatch`/`dowild`/`is_glob_special`, `Pattern`, `PatternList` (parse/matches/is_empty), `trim_trailing_spaces` and their unit tests (`wildmatch_follows_git`, `ignore_lines_are_parsed_as_git_does`). `attributes_may_convert` and its use stay.
- Keep the code in snapshot.rs that picks which rule files to read: `.gitignore` per folder during the walk, `<common>/info/exclude`, `core.excludesFile` or `$XDG_CONFIG_HOME/git/ignore`, path expansion from config, and the bail to git when `.gitignore` is a symlink. `Walk.frames` and `globals` become lists of `gix_glob::search::pattern::List<gix_ignore::search::Ignore>`. A nested `.gitignore` gets its base so a rule of folder `a/b/` applies to paths below it (`List::from_bytes(bytes, <root>/a/b/.gitignore, Some(<root>), ..)`). `Walk::ignored` takes the last match: frames from the deepest first, then globals (`gix_ignore::search::pattern_matching_relative_path`). A negative pattern (`is_negative()`) means not ignored. The order and the rule that tracked files are updated even when ignored do not change.
- Where a test shows gix-ignore differing from git, send that case to git (Bail) and do not fix it with our own parsing. Describe each such case in the Report.
- Unchanged: which other cases go to git, the index format, the stat walk, the step's `exclude`, `snapshot_ignore`, `.gitattributes` handling, pathspec excludes, the public API of spruce-vcs-core and the structs CM builds (Options, Identity, Adopt). MSRV stays 1.88.
- CHANGELOG.md `## Unreleased`: rewrite the paragraph about ignore.rs (gix-ignore now parses the patterns). Add a line: spruce-vcs-core has new dependencies gix-ignore/gix-glob, the public API does not change, and CM needs no change. The module headers of snapshot.rs and ignore.rs describe the new design.
- crates/spruce-vcs-core/tests/journal_snapshot_same.rs gets a new test. Through `Pair::step`, the snapshot tree equals the `git add -A` tree, plus explicit asserts of what got in and what did not. Its cases:
  - `!` negation, including inside an ignored folder: with `dir/` + `!dir/keep`, git does not bring the file back;
  - `**` at the start, in the middle and at the end;
  - a pattern with `/` in the middle and no stars (`doc/x.txt`), which is anchored to the folder of its `.gitignore`;
  - a folder pattern with a trailing `/` against a file of the same name;
  - escapes `\#`, `\!`, `\ ` (the trailing space is kept), and unescaped trailing spaces trimmed;
  - a nested `.gitignore` rule that overrides a root rule;
  - a `.gitignore` with a BOM and CRLF lines;
  - the pattern `$houdini` ignores the file `$houdini`;
  - every case of the removed unit test `ignore_lines_are_parsed_as_git_does`.
- MSRV: `cargo +1.88 check --workspace --all-targets` passes, which is what the CI msrv job runs. If the 1.88 toolchain cannot be installed on the machine, say so in the Report.
- Speed: on one machine, on this repository, run `cargo run --release -p spruce-vcs-core --example journal_bench -- <repo> --cm --at e1f8d03` 3 times before the change and 3 times after, interleaved. Build the base through `git archive <base> | tar -x` into a temp folder. The median `turn ms` after is at most the median before × 1.05. The Report lists all 6 `turn` and `call` lines.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `GIT_CONFIG_GLOBAL=/dev/null cargo test --workspace` are green.

## Files

- `crates/spruce-vcs-core/Cargo.toml`
- `Cargo.lock`
- `crates/spruce-vcs-core/src/ignore.rs`
- `crates/spruce-vcs-core/src/snapshot.rs`
- `crates/spruce-vcs-core/tests/journal_snapshot_same.rs`
- `CHANGELOG.md`
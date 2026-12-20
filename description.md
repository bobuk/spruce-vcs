Path classes cache/local/hidden and `spruce explain PATH` (d-0015)

## What

One ordered list of path rules, `[paths] rules = ["<class> <pattern>", ...]` in `.spruce/config.toml`, gives every path a class. The first match wins. The order is: the project's rules, then the old keys, then the built-in rules. A pattern is a `.gitignore` glob or the predicate `secret`. Paths are checked from the top, as `.gitignore` does: the first folder whose rule is not `source` decides for everything below it.

- `cache`: built-in for `target/`, `node_modules/`, `.gradle/`, `.next/`, `dist/`, `vendor/`. A new worktree gets it cloned copy-on-write when the main worktree has it ignored. Snapshots never hold it.
- `local`: `secret`, that is `.env*` (but not `.env.example`, `.sample`, `.template`, `.dist`), `*.pem`, `*.key`, `*.p12`/`*.pfx`/`*.jks`, `id_rsa*`/`id_ed25519*`, `.npmrc`, `.pypirc`, `.netrc`, `.git-credentials`, `credentials.json`, and the folders `.aws/`, `.ssh/`, `.gnupg/`. A new worktree gets a copy when it is ignored in the main worktree. Journal snapshots never hold it.
- `hidden`: `.venv/`, a `.env/` folder, `__pycache__/`, `.pytest_cache/`, `.mypy_cache/`, `.ruff_cache/`, `.tox/`, `.DS_Store`, `Thumbs.db`. Never copied, never snapshotted.
- `source`: everything else.
- Old keys still work. Each `worktree.copy` name becomes `cache /<name>`. Each `journal.snapshot_ignore` name becomes `hidden <name>/` only when the config sets the key (or `cache` when a built-in rule says cache).
- Tracked paths: a tracked path is always source for copying, and snapshots keep it. The rules exempt the tracked paths (or tracked folders) they would leave out, so one tracked `*.pem` does not switch off `local secret` for `.env`. `spruce doctor`, run inside a repository, warns about tracked paths of class `local` (JSON `tracked_secrets`).
- New worktrees (`ops/worktree.rs::copy_classes`): spruce takes the main worktree's `git ls-files --others --ignored --exclude-standard --directory` plus the `worktree.copy` names. It clones the `cache` ones and copies the `local` ones. It never overwrites an existing path and never creates a folder the new worktree lacks (sparse). `Prepared` gains `copied` (JSON `prepared.copied`); `start` prints "copied .env".
- Snapshots: the in-process walker (`snapshot.rs`) skips new files and new folders the rules leave out. The git path runs `ls-files --others` on the private index and adds exclude pathspecs for those paths, which costs one more git process. `journal_turn_cost` now allows 4 processes in the sparse case. The rule set and its exemptions are part of the private index name. The tracked exemptions are cached per index in `<git dir>/spruce/path-rules-tracked.json`, the same way `untracked_caches` is. A `source` rule before a `snapshot_ignore` name keeps that name's folders in.
- New command `spruce explain PATH [--json]` (the top-level name was free: the existing explain is `spruce conflict explain`). It prints:
  - the class
  - the deciding rule, on the path or on one of its folders
  - the rule's origin: built-in, `.spruce/config.toml` with its line number, the personal config, or an old key
  - whether the path is tracked or ignored, whether a new worktree gets it, and whether snapshots keep it

  A bad rule is the error `bad_path_rule`; worktree preparation and snapshots skip bad rules. `outside_worktree` is the error for a path outside the worktree.
- Code: new `paths.rs` (`PathRules`, `Class`, `Origin`, `is_secret`) and `ops/paths.rs` (`explain`, `doctor`). `Options`, `Identity`, `Adopt` and `Config` did not change: `[paths]` is read through `config.section`. JSON only gained fields.
- Docs: `[paths]` in `DEFAULT_CONFIG`; README gets the config block, the key table, the command rows and a new "Path classes" section; SPEC.md gets §6e (Russian); `docs/json.md` documents `explain`; CHANGELOG has an Unreleased entry.

## Checked

- `cargo fmt --all --check` passes.
- `cargo clippy --workspace --all-targets -- -D warnings` is clean.
- `cargo test -p spruce-vcs-core`: all passed (182).
- `cargo test -p spruce-vcs`: all passed. The full run had 2 failures, both fixed and re-run: a README check that ran before the README update, and a fixture.
- New tests:
  - `paths::tests` (10): rule order, the project's rules before the built-in ones, the secret predicate, old-key mapping, bad rules, tracked exemptions, rule line numbers.
  - `journal_snapshot_same::path_rules_leave_out_local_and_hidden_paths`: the in-process and the git snapshot give the same tree, local and hidden paths are left out, and a tracked secret and `source` rules stay in.
  - `prepare::path_classes_give_a_new_worktree_its_caches_and_local_files`: `.env` and `config/.env.local` are copied, `target` and a project `cache` folder are cloned, `.venv` and `build` are not copied.
  - `tests/explain.rs`: explain JSON and human output, relative paths, `outside_worktree`, `bad_path_rule`, doctor's tracked secrets.
- Changed fixtures: `secret/key.pem` became `secret/key.txt` and `secret.env` became `notes.cfg` in the snapshot-exclude tests, because the built-in rules now leave those names out. `rewritten_excludes_keep_out_what_plain_ones_did` now compares against plain git minus what the built-in rules leave out.
- Not run: the whole workspace suite, the Linux run and the Python tests.

## Left

- The decision also says local files are "redacted when an agent reads them". Not done here: redaction still covers only `.env` values, as before (`redact.rs`).
- Inside a folder that is ignored as a whole and whose class is `source`, the main worktree's local files (for example `build/.env`) are not copied, because git lists the folder as one entry.
- `ops::worktree_gc::cache_paths` (d-0017, auto-prune) still uses `target`, `node_modules` and `worktree.copy`. It could use the `cache` class instead.
- Patterns are case-sensitive (`core.ignorecase` is not applied to path rules).
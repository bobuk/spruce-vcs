Local people.toml and verify.toml; merge drivers from info/attributes (for CM's «no tool files» option)

**What**

- When main's tree has no `.spruce/people.toml` (or `.spruce/verify.toml`), `spruce verify` reads
  `<git common dir>/spruce/people.toml` (`.../verify.toml`), the folder of the personal config. Main's file always
  wins; the local one is then not read. Roles, violations, accepted exceptions and warnings work the same with
  either file; messages and parse errors (`bad_people`, `bad_verify_toml`) name the file read. `People::load` and
  `Accepts::load` fall back the same way.
- `verify --json` and `landing::Report` gain `people_file` and `verify_file` (the file read, or null). New public
  consts `people::PATH`, `people::LOCAL`, `accept::LOCAL`. Nothing renamed; `Options`/`Identity`/`Adopt` unchanged.
- There is no `spruce accept` command (the file is edited by hand), so nothing writes `verify.toml`; documented.
- Merge drivers from `<git dir>/info/attributes`: no code needed it. `spruce merge` (merge-tree in the worktree)
  reads `info/attributes`; nothing else reads `.gitattributes` for the drivers except `lockmerge::wanted`, used only
  by `spruce clone` (a fresh clone has no `info/attributes`). The snapshot fast path already reads
  `info/attributes`. Documented in README «No spruce files in the tree».
- Journals stay local with the existing key `[journal] push = "none"` (in `<git dir>/spruce/config.toml`).
- README, SPEC (decision in section 12, layout in section 3), docs/json.md, CHANGELOG `## Unreleased`.

**Checked**

- New `crates/spruce-vcs/tests/local_policy.rs`: people/verify from the git dir (roles, agent_landed,
  unknown_lander naming the local file, accepts, a linked worktree reads the same files, a broken local file is
  `bad_people`), main's people.toml and verify.toml win over the local ones; a repository with no `.gitattributes`
  and no `.spruce/` in main, the drivers in `info/attributes`: a Python file merges by declarations and `go.sum` by
  the lock driver (both conflict as plain line merges).
- json-shapes snapshot updated (only the two added fields).
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test -p spruce-vcs-core -p
  spruce-vcs`.

**Left**

- `spruce log` shows no roles (only `merged_by`), so nothing changed there; roles are in `verify`.
- `spruce clone` sets up the drivers only when the tree's `.gitattributes` asks; a repository with the lines in
  `info/attributes` needs `spruce merge-driver install --no-attributes` and the lines again after a clone (CM's job).
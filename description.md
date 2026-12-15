spruce ls and cat, with --remote: reading files without a clone

What
- `spruce ls [--remote URL|NAME] [-r] [REV] [PATH]`: entries of a directory at a revision (mode, type, id, size,
  path; a file's own entry when PATH is a file; `-r` every file below). One argument `REV:PATH` works too.
- `spruce cat [--remote URL|NAME] REV:PATH` (or `PATH` alone, read at main): the file's raw bytes on stdout
  (binary-safe, written straight from `main()`); with `--json` a document with `encoding` `utf-8` / `base64` and
  `content`, plus `binary`, `size`, `id`, `mode`, `commit`, `ref`.
- REV: `main`, a task branch, a mark (`marks/prod`), a tag, `HEAD`, a commit id (full or abbreviated). Without
  `--remote`: this repository with no fetch (main as spruce sees it via `main_ref`, a task branch local first, then
  published, then anything git resolves). With `--remote`: a git URL, a local path (made a canonical `file://` URL)
  or a remote name of the current repository; works outside any repository.
- Core: new module `spruce_vcs_core::remote_read` (`Source::{Repo, Remote}`, `Remote::open(cache_root, url,
  git_env)`, `resolve`, `ls`, `cat`, `ls_cmd`, `cat_cmd`, `remote_url`, `split_spec`) and `Git::run_bytes`
  (binary-safe stdout with the usual error classification). No existing public item or struct changed. The core still
  reads no environment: the CLI picks the cache root (`$SPRUCE_CACHE_DIR`, else `$XDG_CACHE_HOME/spruce`, else
  `~/Library/Caches/spruce` on macOS / `~/.cache/spruce`, then `remote/`).
- Cache: a bare repository per URL (`<root>/remote/<sha1(url)[..20]>`), configured as a partial clone
  (`extensions.partialClone`, `remote.origin.promisor`, `partialclonefilter=blob:none`). Each read runs
  `git ls-remote`, fetches only the needed ref into `refs/cache/<ref>` (`--filter=blob:none --no-tags
  --no-write-fetch-head`) when the commit is not already there, and fetches missing blobs explicitly in one request
  (`fetch origin <ids...>`); git runs with `GIT_NO_LAZY_FETCH=1` otherwise, so a network failure is always a `fetch`
  error (exit 6), never a lazy fetch inside `cat-file`. A full commit id already in the cache is read offline.
  An abbreviated id not in the cache fetches heads, marks and tags. Concurrency: a lock file `<hash>.lock`
  (create_new, waits up to 120 s, stale after 10 min, exit 3 `cache_locked`); a new cache is made in a temp dir and
  renamed into place; a cache that got no refs (wrong URL) is removed again.
- Errors: `unknown_ref`, `unknown_path` (exit 2, `ErrorKind::NotFound`), `is_directory`, `is_submodule` (2),
  `network` (6).
- README (new "Reading files without a clone" section, library table row), docs/json.md (`ls`, `cat`), CHANGELOG
  (Unreleased).

Checked
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `GIT_CONFIG_GLOBAL=/dev/null cargo test --workspace`: all pass.
- New `crates/spruce-vcs/tests/remote_read.rs` (bare remote by file URL with `uploadpack.allowFilter`):
  outside any repository: ls root / dir / `-r` / `REV:PATH`, sizes; blobs not read are absent from the cache
  (checked with `GIT_NO_LAZY_FETCH`) and arrive when read; cat of main, `PATH` alone, `marks/prod`, a pushed task
  branch, a full and an abbreviated commit; a binary file raw and as base64; unknown ref/path (2), directory (2),
  missing remote (6, and no cache left behind); cache reused (a marker file in it survives, still one cache dir,
  a cached commit reads with the remote moved away, a ref then fails with 6). In a repository: main, local and
  published task branches, a mark, HEAD, binary raw, no cache used; `--remote origin` reads a branch the clone has
  not fetched; the same remote by path maps to the same cache. Six concurrent `cat --remote` on an empty cache all
  succeed with the right bytes, leaving one cache and no lock or temp dirs.
- Unit tests: base64 against RFC 4648 vectors, `split_spec`, path cleaning, URL normalisation.
- By hand: human output of `ls`, raw `cat` piped through `od`.

Left
- `ls` reports blob sizes, so it fetches the blobs it lists (one request); `ls -r` on a large remote downloads every
  file of that revision (still no history). A `--no-size` option (or the protocol's `object-info`) could avoid it.
- No Python binding for `ls`/`cat` yet.
- The `json_shapes` snapshot does not cover `ls`/`cat` (shared snapshot file, left alone to avoid conflicts with
  parallel tasks); docs/json.md documents them.
- No cache eviction or `spruce cache` command: the cache can be deleted by hand. Fetching a commit by id relies on the
  server serving it (protocol v2 does); otherwise heads, marks and tags are fetched to find it.
- Tested only with file URLs; ssh/https use the same git commands.
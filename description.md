Чтение ссылок из файлов: не терять SHA-256 packed-refs

Failure: journal_history::Reader::files (crates/spruce-vcs-core/src/journal_history.rs:65) calls Files::new without checking the object format. Other callers only reach Files::new when repo.odb / Fast is present, so a SHA-256 repository never gets there. In a SHA-256 repository after `git pack-refs --all`, Files::refs_under (crates/spruce-vcs-core/src/git.rs:998) cuts each packed-refs line at 40/41 characters. The name part then starts with hex digits, fails `starts_with(prefix)` and is skipped before is_sha1 is checked, so the call returns Some(empty) instead of None. Reader::sessions and Reader::steps then silently return nothing instead of falling back to git. Files::ref_id (git.rs:903) has the same problem: it matches `l.get(41..) == Some(name)` and returns Some(None), meaning 'no such ref', when it should return None.

Fix: in refs_under and ref_id, parse packed-refs lines with split_once(' '). Return None (the caller then asks git) whenever an id in packed-refs is not a 40-char SHA-1, checked before the prefix or name test. Alternatively, Files::new can return None for a repository whose extensions.objectformat is not sha1 (read from the config file, without starting git). The reader must also not depend on the user's git config.

Criteria: on a SHA-256 repository (`git init --object-format=sha256`) with journal sessions, Reader::sessions and Reader::steps give the same result before and after `git pack-refs --all`, the same as the git path. On SHA-1 repositories nothing changes.

Narrow test: a new unit test in crates/spruce-vcs-core/src/git.rs (next to the existing pack-refs test near line 1072) and one in journal_history.rs. Make a sha256 repository with a ref under the journal prefix and run `git pack-refs --all`. Assert that Files::refs_under(prefix) is None (or matches git for-each-ref) and that ref_id(name) is not Some(None). Assert that Reader::sessions lists the session. Run `cargo test -p spruce-vcs-core journal_history` and `cargo test -p spruce-vcs-core git::`.

A Finding of the review after main of histfast#01.

Severity: medium
Place: crates/spruce-vcs-core/src/git.rs:998

Reader::files calls Files::new without checking the repository's object format, relying on Files returning None on SHA-256 repos. In packed-refs, Files::refs_under slices l.get(..40)/l.get(41..) and tests name.starts_with(prefix) before checking is_sha1(id), and Files::ref_id (git.rs:903) tests l.get(41..) == Some(name). On a SHA-256 line (<64-hex> <ref>), l.get(41..) starts with 23 hex digits so the match always fails; instead of returning None to fall back to git, Reader::sessions and Reader::steps silently return empty results after git pack-refs / git gc. Parse packed-refs lines with split_once(' ') and return None whenever any ref id is not a 40-char SHA-1 (or reject non-SHA-1 in Files::new).
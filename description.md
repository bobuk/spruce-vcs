Add persistent line review threads across core, CLI, viewer and GitHub PRs

Extend the existing review and PR workflows after viewerlogin#01 lands. Keep one shared thread model and one calculation of open change requests.
- Extend review.toml compatibly. Store stable thread IDs, author, time, original commit, path, diff side, inclusive line range, original snippet with context, text, replies, requested-fix flag and resolution. Support added, deleted and unchanged lines. Reject invalid ranges and cross-file or cross-side selections. Preserve general reviews, existing public calls, safe-content checks and concurrent writes.
- Remap anchors using line changes, path, renames and context. Preserve original coordinates on success. Missing or ambiguous matches show an outdated flag, original version, coordinates and snippet. Test insertion, rename, deletion and duplicate matches in temporary repositories.
- An unresolved requested fix clears readiness and remains blocking across commits, pushes, ready, approval, replies and stale anchors. Ordinary threads never block. Test two independent requests resolved in sequence alongside a general change request, retaining existing general verdict rules. Use the same result in review, status, viewer lists, merge policy and PR summary.
- Extend the public core API and spruce review to create line and range threads, request fixes, read history, reply and resolve by ID. Show unresolved ordinary and blocking threads in spruce status. Text and additive JSON expose IDs, original and current locations, snippets, authors, messages, replies and states. Test equivalent API and CLI scenarios, old records, reopen persistence, concurrent replies and resolved history. Execute the reply and resolve examples from updated agent guidance and documentation. Update json_shapes.rs, its snapshot and docs/json.md, with direct assertions for fields outside the snapshot.
- Extend the branch page with line-number selection, ranges, optional fix requests, inline replies and resolution, accessible outdated snippets, syntax highlighting and unified or side-by-side views. Keep the general review form. Replace MAX_DIFF truncation with bounded chunks and explicit continuation. Add an automated local viewer interaction test comparing results with CLI, checking escaped code and comments, highlighting, side and line numbers in both views, and a diff over 2,000,000 bytes with no gaps or duplicates through the last line and next file. Open a thread beyond the first chunk. Exercise viewerlogin access rules for reads, chunks and writes, CSRF protection, unauthenticated network write denial and --read-only.
- Extend existing pr.toml, spruce pr sync and pr reply through the user's gh. Map local IDs to GitHub thread and message IDs. Exchange line and range comments, replies and resolution in both directions while retaining authorship, side and original/current anchors. Preserve redaction and general verdict import. Reconcile published operations after lost responses, avoid echoing imports and distinguish equal-text messages by identity. Keep rejected locations or actions locally with a visible unsent reason. Never publish journals or unlinked branch comments. Test both directions, outdated imports, repeated sync, lost responses, pr reply followed by sync, equal-text messages and rejections using fake gh only.
- Add focused integration targets line_comments in core and CLI, viewer_line_comments and pr_line_comments in CLI. Cover the criteria above automatically without real GitHub access. Preserve existing review, PR and viewer login tests.

## Files

- `crates/spruce-vcs-core/src/review.rs`
- `crates/spruce-vcs-core/src/ops/review.rs`
- `crates/spruce-vcs-core/src/ops/work.rs`
- `crates/spruce-vcs-core/src/policy.rs`
- `crates/spruce-vcs-core/src/meta.rs`
- `crates/spruce-vcs-core/src/records.rs`
- `crates/spruce-vcs-core/src/pr/data.rs`
- `crates/spruce-vcs-core/src/pr/gh.rs`
- `crates/spruce-vcs-core/src/pr/sync.rs`
- `crates/spruce-vcs-core/src/pr/ops.rs`
- `crates/spruce-vcs-core/src/pr/mod.rs`
- `crates/spruce-vcs-core/tests/line_comments.rs`
- `crates/spruce-vcs-core/tests/pr.rs`
- `crates/spruce-vcs/src/main.rs`
- `crates/spruce-vcs/src/agent.rs`
- `crates/spruce-vcs-web/src/lib.rs`
- `crates/spruce-vcs-web/src/html.rs`
- `crates/spruce-vcs-web/src/pages.rs`
- `crates/spruce-vcs-web/src/review.rs`
- `crates/spruce-vcs-web/src/review.css`
- `crates/spruce-vcs-web/src/style.css`
- `crates/spruce-vcs/tests/line_comments.rs`
- `crates/spruce-vcs/tests/viewer_line_comments.rs`
- `crates/spruce-vcs/tests/pr_line_comments.rs`
- `crates/spruce-vcs/tests/json_shapes.rs`
- `crates/spruce-vcs/tests/snapshots/json-shapes.json`
- `docs/json.md`
- `README.md`
- `CHANGELOG.md`
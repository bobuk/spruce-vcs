slot::reuse: пути рабочих деревьев, подпись и путь через git

Review findings on slot::reuse (crates/spruce-vcs-core/src/slot.rs), landed in slotfast#01. All four checked against main.

1. Main worktree path (medium). Plan::read builds common = git_dir.join(<commondir>) without normalizing. In a linked worktree commondir is "../..", so common is <repo>/.git/worktrees/<id>/../.. and common.parent() (worktrees(), line ~265) is <repo>/.git/worktrees/<id>/.. instead of <repo>. Errors (branch_checked_out) show a broken path, a main checkout under slots is reported/settled at the wrong path. Also the relative gitdir in .git/worktrees/<id>/gitdir (worktree.useRelativePaths=true, lines ~280-281) is joined but not normalized, so under_slots starts_with fails. Fix: canonicalize common (fall back to by_git if it fails) and canonicalize or lexically normalize worktree paths before comparing; compare against canonical slots.

2. Signing key from the request (low). Plan::read decides 'signs' only from config files; req.identity.signing_key (turned into GIT_CONFIG_* by base_env later) is ignored, so by_files writes the adopt record straight to the ODB via Fast::with_config instead of through git commit-tree with signing, unlike Repo::open. Fix: when req.identity has signing_key, push user.signingkey and commit.gpgsign=true into plan.config (or go by_git).

3. Relative slot path (low). When Reuse::slots is None and Reuse::slot is a one-component relative path (".", "slot"), slot.parent() is Some(""); Path::starts_with("") is always true, so every worktree, also outside the slots folder, is detached instead of branch_checked_out. Same at by_git_after line ~747. Fix: derive the slots folder from the canonicalized slot path in one shared helper used by both paths.

4. Fallback through git (low). by_git_after (reftable, SHA-256, GIT_* env) skips worktrees outside slots, so a branch checked out outside slots fails later in git switch with a generic git error instead of branch_checked_out, which by_files returns. Check those worktrees first and return checked_out_elsewhere unchanged. Also line ~802 resolves req.start after git switch -C has moved HEAD, so HEAD-relative starts (HEAD~1) give the wrong base in the record. Resolve req.start to a commit id before any switch and use that id for both switch and base.

Criteria: each case above has a test in crates/spruce-vcs-core/tests/slot_reuse.rs: error path for a branch held by the main checkout is <repo> (canonical); a worktree with relative gitdir under slots is freed; identity.signing_key with no signing in config gives a record written through git (signed or via commit-tree path, as Repo::open does); slot given as relative "slot" with cwd at the slots parent does not detach a worktree outside it; by_git path (force fallback, e.g. a harmless-breaking GIT_* env) returns branch_checked_out for a branch outside slots, and start "HEAD~1" gives base = old HEAD~1. Narrow test: cargo test -p spruce-vcs-core --test slot_reuse.

A Finding of the review after main of slotfast#01.

Severity: medium
Place: crates/spruce-vcs-core/src/slot.rs:265

Plan::read joins git_dir with commondir ("../.." in every linked worktree) without canonicalizing it, so plan.common is <repo>/.git/worktrees/<slot>/../.. and plan.common.parent() at line 265 yields <repo>/.git/worktrees/<slot>/.. instead of <repo>. On every real CM slot this puts a broken .git/worktrees/<slot>/.. path in branch_checked_out errors (including in tests/slot_reuse.rs), and if the main checkout is under slots it reports the wrong freed path and breaks settle (git runs inside .git/worktrees). Similarly, line 280-281 leaves unnormalized relative gitdir paths (worktree.useRelativePaths=true), breaking starts_with in under_slots.


A Finding of the review after main of slotfast#01.

Severity: low
Place: crates/spruce-vcs-core/src/slot.rs:203

Plan::read checks config files for commit.gpgsign/user.signingkey/i18n.commitencoding, but ignores req.identity.signing_key (which base_env turns into GIT_CONFIG_* only after Plan::read runs). When signing_key is set only via Reuse::identity, by_files passes plan.config without signing entries to Fast::with_config, so meta::write writes straight to the ODB instead of falling back to git commit-tree as Repo::open does.


A Finding of the review after main of slotfast#01.

Severity: low
Place: crates/spruce-vcs-core/src/slot.rs:212

When Reuse::slots is None and Reuse::slot is a single-component relative path such as ".", req.slot.parent() returns Some("") and canonicalize fails, leaving slots as [""] (same in by_git_after at line 747). Since Path::starts_with("") is always true in Rust, every worktree in the repository—including checkouts outside the slot's parent directory—is treated as a slot and detached instead of returning branch_checked_out.


A Finding of the review after main of slotfast#01.

Severity: low
Place: crates/spruce-vcs-core/src/slot.rs:758

In by_git_after (fallback for reftable, SHA-256, or GIT_* env), worktrees outside slots are skipped instead of checked first, so if req.branch is checked out outside slots it settles req.slot and fails in git switch with a generic git error instead of returning branch_checked_out unchanged. Additionally, line 802 resolves req.start after git switch -C has already moved HEAD, producing the wrong base in branch.toml for HEAD-relative start revisions like HEAD~1.
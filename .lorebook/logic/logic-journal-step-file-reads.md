```toml
key = "logic-journal-step-file-reads"
kind = "logic"
state = "active"
version = "v-cd17e818b2695197"
seq = 2
author = "worker:work"
human = false
adr = false
title = "How a journal step avoids git processes"
short = "Tip/HEAD read from ref files and loose objects; ls-files and HEAD's tree cached in <git dir>/spruce/; git when the files cannot tell"
at = 2026-12-16T19:39:29Z
```

(jturn#01) journal::append_from reads the journal ref, its event.json, HEAD and HEAD's tree through git::Files (loose refs, packed-refs, loose objects inflated with miniz_oxide) when the repository is SHA-1 (repo.odb is Some), has no reftable, no replace refs and no GIT_DIR/GIT_COMMON_DIR/GIT_OBJECT_DIRECTORY/GIT_NAMESPACE/GIT_REPLACE_REF_BASE override; anything else (a packed object, a per-worktree ref) falls back to the old cat-file batch. HEAD's tree is read only when 'changed' needs it (the tip event has no tree: in the usual turn the step before a snapshot has none, so nearly every snapshot step needs it); when HEAD's commit is packed (a clone, after gc) the commit->tree pair is kept in <git dir>/spruce/head-tree. untracked_caches keeps its ls-files answer in <git dir>/spruce/untracked-caches.json keyed by the real index's dev:inode, size and mtime ns plus the snapshot_ignore names (no cache with GIT_INDEX_FILE). journal::force_git_reads(true) (doc-hidden, thread-local) forces the old path for tests and journal_bench --git-reads. tests/journal_turn_cost.rs counts processes with GIT_TRACE2_EVENT.

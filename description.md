Auto-prune ignores hidden paths too (d-0017)

What: a change to a path of class hidden (.DS_Store that Finder writes, __pycache__) no longer keeps a finished worktree from being removed; the touched check skips cache and hidden paths. README, SPEC 6c, CHANGELOG say so.

Checked: cargo fmt, clippy -D warnings, worktree_gc unit tests, tests/worktree_prune.rs.

Left: nothing.
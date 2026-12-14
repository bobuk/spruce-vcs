# spruce-vcs-core

The library behind spruce: branch-as-task version control for AI agents on top of plain git.
Task branches with their metadata, the agents' step-by-step journal with file snapshots, and the history of what
landed on main all live in ordinary git refs (`refs/spruce/*`), so any git host keeps them.

The library keeps no hidden state: it does not read the current directory or environment variables and never
prints. Everything comes in through `Options`, and `Repo` is `Send + Sync`.

```rust
use spruce_vcs_core::{Options, Repo};

let repo = Repo::open(std::path::Path::new("."), Options::from_config())?;
for b in repo.branch_list()? {
    println!("{} {}", b.name, b.status.as_str());
}
let origin = repo.why("src/lib.rs", 42, None)?; // commit, task branch, agent step, prompt
```

Typed API on `Repo`:

| Area | Methods |
|---|---|
| Task branches | `branch_list`, `branch`, `branch_adopt`, `branch_ready`, `branch_merged` |
| Journal | `journal_record`, `journal_sessions`, `journal`, `journal_diff`, `restore_step`, `journal_push` |
| History | `why`, `log`, `verify` |
| Worktrees | `prepare_worktree` |

`spruce_vcs_core::ops::*` are the commands of the `spruce` CLI (each returns data plus a human summary).
Runnable examples: `cargo run -p spruce-vcs-core --example list_branches -- PATH`,
`--example record_steps`, `--example why_line -- FILE LINE [REPO]`.

Needs `git` (2.38 or newer) on `PATH`. License: MIT.

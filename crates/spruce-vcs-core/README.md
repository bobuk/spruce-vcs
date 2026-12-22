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
| Journal | `journal_record`, `journal_sessions`, `journal`, `journal_diff`, `restore_step`, `journal_push`, `journal_sources`, `journal_source`, `journal_sessions_in`, `take_journal_warnings` |
| History | `why`, `log`, `verify` |
| Worktrees | `prepare_worktree` |

## Where journals are kept

`journal.mode` in the clone's personal config (`<git common dir>/spruce/config.toml`) says where new sessions go: the
project's git objects (`normal`), ordinary files (`local`), or a git database exchanged with a private repository
(`remote`):

<!-- journal-example: remote -->
```toml
[journal]
mode = "remote"
remote = "git@github.com:you/private-journal.git"
```

The calls are the same in every mode. `Options::journal_push` and `Repo::journal_push` choose *what* is pushed, never
*where*: in `local` mode nothing is, in `remote` mode only the journal repository gets it. A failed exchange with it does
not fail a fetch or a push of the project; `take_journal_warnings` tells about it.

```rust
for s in repo.journal_sources() {
    println!("{} {} {:?}", s.id, s.sessions, s.sync_error); // normal, local, remote-<hash>
}
let events = repo.journal("local:run-42")?;       // <source>:<session>; the source only when several have the id
let r = repo.restore_step("local:run-42", 3)?;    // r.undo_session, r.undo_step: the tree as it was
```

`journal_record` refuses a session that began in another source (`session_source`) and everything while the
configuration is not valid (`journal_mode`, `journal_remote`, `journal_remote_is_project`,
`journal_remote_substituted`): nothing is written elsewhere instead. `journal_history::Reader` reads every source too.

`spruce_vcs_core::ops::*` are the commands of the `spruce` CLI (each returns data plus a human summary).
Runnable examples: `cargo run -p spruce-vcs-core --example list_branches -- PATH`,
`--example record_steps`, `--example why_line -- FILE LINE [REPO]`.

Needs `git` (2.38 or newer) on `PATH`. License: MIT.

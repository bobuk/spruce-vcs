# spruce for Python

Bindings to `spruce-vcs-core`, the library behind spruce (branch-as-task version control for AI agents on top of plain
git). Task branches, the agents' journal with file snapshots, and who landed what on main, from Python.

```python
import spruce

repo = spruce.Repo(".", name="Build Bot", email="bot@example.com")
for b in repo.branches():
    print(b["name"], b["status"])

# a program without agent hooks records its own steps, with a snapshot of the files
repo.journal_record("run-42", "tool", "ran the formatter", data={"turn": 3}, worktree=repo.root)
for e in repo.journal("run-42"):
    print(e["seq"], e["type"], e["summary"])

print(repo.why("src/app.py", 10))   # commit, task branch, agent step, prompt
try:
    repo.branch("nope")
except spruce.SpruceError as e:
    print(e.kind, e.code, e.slug, e.next)
```

Methods mirror `spruce_vcs_core::Repo`: `branches`, `branch`, `branch_ready`, `branch_merged`, `branch_adopt`,
`journal_sessions`, `journal`, `journal_record`, `journal_diff`, `restore_step`, `why`, `log`, `verify`,
`prepare_worktree`, `journal_push`, `journal_sources`, `journal_source`, `take_journal_warnings`,
`take_publication_notices`. They return plain dicts and lists (the same fields as the library's types; see
`spruce.pyi`), release the GIL while git works, and raise `spruce.SpruceError` with `kind`, `code` (the CLI exit
code), `slug`, `message`, `next` and `data`.

Where the journal is kept is the clone's `journal.mode` (`.git/spruce/config.toml`): in the project's git objects
(`normal`), in ordinary files (`local`) or in a private repository of its own (`remote`). The calls stay the same;
`journal_push="all"` never sends a `local` or `remote` journal to the project's remote:

```python
for s in repo.journal_sources():
    print(s["id"], s["active"], s["sessions"], s["pending"], s["sync_error"])   # normal, local, remote-<hash>
repo.journal("run-42", source="local")                     # or repo.journal("local:run-42")
r = repo.restore_step("run-42", 1, source="local")         # files as they were after step 1
repo.restore_step(r["undo_session"], r["undo_step"])       # and back
```

`source` is needed only when several sources have the session (`ambiguous_session`). A session that began in another
source is not continued (`session_source`): use a new id.

The commands of the CLI's task workflow are there too, without the binary: `spruce.init(path, local_main=True)`,
and on `Repo`: `start`, `commit`, `push`, `pull`, `resolve`, `status`, `desc`, `ready`, `finish`, `merge`, `close`, `reopen`,
`switch`, `restore`. Each returns the same document as the command's `--json` and goes into the operation log
(`op_log`, `op_undo`) like the CLI's:

```python
spruce.init("lids", local_main=True, name="Build Bot", email="bot@example.com")
repo = spruce.Repo("lids", name="Build Bot", email="bot@example.com")
repo.start("Threaded lid", name="lid")
...                                   # change files
repo.commit()                         # {"ok": True, "committed": True, "commit": "...", ...}
repo.finish("Threaded lid\n\n- M60 thread")
repo.merge("lid")                     # squash into main; a person usually decides this. Not ready, changes requested or
                                      # approvals missing: SpruceError, kind "merge_policy" (override_reason="..." lands it;
                                      # not when owners of protected files, .spruce/owners, have not approved)
p = repo.pull()                       # main into the current branch
if p["conflicts"]:                     # committed with markers: fix the files, then
    repo.resolve()
```

Marks (named deploy pointers to commits on main, like `spruce mark ...`): `mark_list`, `mark_show`, `mark_create`,
`mark_move`, `mark_rollback`, `mark_pause`, `mark_resume`, `mark_log`, `mark_delete`, with the CLI's arguments. Each
returns the command's `--json` document; every one but `mark_list` and `mark_show` goes into the operation log:

```python
repo.mark_create("prod")                     # at the head of main
...                                           # land more work
repo.mark_move("prod")                        # {"ok": True, "from": "...", "to": "...", "changed": True, "mark": {...}}
repo.mark_log("prod", "deployed to eu-1")
repo.mark_rollback("prod", "main~1", reason="broke login")
repo.mark_pause("prod", reason="incident")     # mark_move raises SpruceError (slug "mark_paused") until mark_resume
print(repo.mark_show("prod")["events"])       # newest first
```

Build and install into the current environment (Python 3.9+, Rust, git 2.38+):

```sh
uvx maturin build --release -m crates/spruce-vcs-py/Cargo.toml -o dist
uv pip install dist/spruce_vcs-*.whl
```

Tests: `crates/spruce-vcs-py/run-tests.sh` (builds the wheel and the CLI, runs pytest in a throwaway environment);
`crates/spruce-vcs-py/test-journal-modes.sh` runs the journal mode tests on a debug build.

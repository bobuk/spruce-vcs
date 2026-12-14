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
`prepare_worktree`, `journal_push`. They return plain dicts and lists (the same fields as the library's types; see
`spruce.pyi`), release the GIL while git works, and raise `spruce.SpruceError` with `kind`, `code` (the CLI exit
code), `slug`, `message`, `next` and `data`.

Build and install into the current environment (Python 3.9+, Rust, git 2.38+):

```sh
uvx maturin build --release -m crates/spruce-vcs-py/Cargo.toml -o dist
uv pip install dist/spruce_vcs-*.whl
```

Tests: `crates/spruce-vcs-py/run-tests.sh` (builds the wheel and the CLI, runs pytest in a throwaway environment).

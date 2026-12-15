`spruce branch wait`: block until something happens to a task branch

**What.** SPEC §2 (`branch wait`, for agents) and §5 (`ls-remote` polling). `spruce branch wait [NAME] [--for EVENTS]
[--timeout SECS] [--interval SECS] [--from STATE]` waits until one of the events happens to the branch (default: the
current one) and prints it. Events: `merged`, `closed`, `review` (new comments, change requests, approvals), `ready`
(the ready flag changed), `pushed` (the branch head moved), `main` (main moved, Oak's `--on-main-move`), `all`;
default `merged,closed,review`. `merged` and `closed` are states, not transitions: a branch that already is merged is
reported at once, so an agent never waits forever on it.

- The logic is in the core crate: `spruce_vcs_core::branch_wait` (`wait_cmd`, `Event`, `State`, `observe`); the CLI
  only parses `--for` and prints.
- What is compared is a `State`: the branch's meta commit, its head (published, else last known) and main's head.
  Every interval one `git ls-remote` asks for `refs/heads/<name>`, `refs/spruce/branches/<name>` and main; it fetches
  only when one of them differs from this clone's copy. Offline polls are skipped, not errors.
- The baseline is what this clone saw before the call (its refs from the last fetch/push: so a review that came in
  right after `finish` is not missed), or `--from STATE`, the `state` token (`META.HEAD.MAIN`) an earlier wait printed.
- `--json`: `event`, `events`, `comments` (the new ones), `state`, `before`, `branch` (as in `branch list`), `main`,
  and `recommended_next_commands` (`spruce review NAME`, `spruce pull`, `spruce status`, ... and, while the branch is
  open, the next `spruce branch wait NAME --from STATE`). Timeout: exit 3, `timeout`, with the same state and next
  wait. Bad input: `bad_event`, `bad_state`, `unknown_branch` (exit 2).
- Shared with `mark watch`: the polling loop (deadline, last sleep cut short) moved to `util::poll`; `mark watch`
  uses it, behaviour unchanged.
- Docs: README command row, docs/json.md section, CHANGELOG (Unreleased), and one line in the agent instructions
  (`agent.rs`) on waiting after `finish`.

**Checked.**
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: all pass (44 test binaries), including the new `crates/spruce-vcs/tests/branch_wait.rs`
  (a wait running as a child process while a second clone comments, requests changes, pushes, lands another task
  and merges the branch; timeout; `--from` catching a comment this clone had already fetched; bad arguments) and
  unit tests for state tokens and event lists; `marks_follow` still passes after the `mark watch` refactor.
- By hand with `GIT_TRACE`: an idle 3 s wait with a 1 s interval ran 4 `ls-remote` and no `fetch`.

**Left.**
- No Python binding for `branch wait` (not asked; would block the interpreter anyway).
- The token is full commit ids only; abbreviated ids are refused (`bad_state`) because the old meta commit may not
  exist locally to resolve them.
- A `--from` state whose meta commit was rewritten away is treated as unknown: `review` and `ready` cannot fire
  against it (state events and `pushed`/`main` still do).
- With a local main (`main.mode = local`), `main` is read from the local branch, not polled on the remote.
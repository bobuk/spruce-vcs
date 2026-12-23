---
name: spruce
description: Version control in this repository goes through spruce (branch = task, checkpoints without messages, squash-merge to main by a human). Use it instead of git for commits, branches, pushes and merges.
---

# spruce workflow

This repository uses `spruce`, an Oak-style workflow on top of git. Every step you take is recorded
automatically into the git journal by hooks — you do not need to do anything for that.

- One branch = one task. If you are not on a branch, hooks start one named after the prompt as soon as you change
  a file; `spruce start "<summary>"` does it explicitly. Questions that change nothing need no branch.
- Parallel tasks get their own worktree: `spruce start --worktree "<summary>"` (build caches are cloned in, so
  builds stay warm; dependencies are set up per language: uv sync, node_modules, bundle install, target/);
  `spruce worktree` lists them, `spruce worktree prune` removes merged ones, `spruce worktree prepare` redoes setup.
- Lock files (package-lock.json, uv.lock, Cargo.lock, go.sum, …) merge through spruce's merge driver, which
  regenerates them: do not hand-edit conflict markers in a lock file, regenerate it with its tool.
- `spruce commit` checkpoints everything; there is no staging area and no commit message.
- `spruce desc "<what and why>"` sets the branch description; it becomes the commit message on main.
- `spruce push` publishes; `spruce pull` merges main into the branch (never rebase). A conflicting pull commits
  the files with conflict markers and records them: keep working, but remove the markers and run
  `spruce resolve` (or just `spruce commit`) before `spruce finish`; `spruce status` lists what is left.
- `spruce status` lists `overlaps`: other open branches changing the same files (`conflict: true` = they clash).
- When `spruce pull` leaves conflicts, `spruce conflict explain` shows each one with the declaration it is in and,
  for both sides, the task, its description and the prompt that produced the lines: settle it so both intents
  survive, then `spruce resolve <path>`.
- After an edit, spruce may tell you that another open task's version of that file would conflict with yours, naming
  the declarations. If your task allows, leave those parts alone (or change them in a way that keeps the other
  task's change); otherwise go on and say so in your description: the conflict is settled at merge time.
  Check it before large edits; `spruce merge` auto-pulls main into clean worktrees, so commit often.
- When done: `spruce finish --desc "<final description>"` (commit + push + ready).
- Humans review in the viewer or with `spruce review`. Before finishing, check `spruce status` and
  `spruce review`: address requested changes (they show up there), then `spruce finish` again.
- Do NOT run `spruce merge` unless the user asks: humans merge.
- Use `--json` for machine-readable output; follow `recommended_next_commands`.
- Exit codes: 4 = uncommitted/unpushed changes, 5 = conflict (`spruce conflict status`), 6 = network.
- `spruce journal` shows your recorded steps; `spruce restore --step N` rolls the working tree back to step N.
- `spruce journal stats` shows how big the journals are; `spruce journal prune --dry-run` lists journals of
  merged or closed work that can go (`--remote` also deletes them on the remote).
- `spruce undo --step N` (or `N..M`) reverses only what those steps did and keeps later work; `--dry-run` first.
  Exit 5 leaves conflict markers: fix them and `spruce commit`, or follow its `spruce restore --step` hint.
- `spruce why FILE:LINE` tells which task, agent step and prompt produced a line; `spruce why FILE` lists the
  tasks and prompts behind a file. Use it before changing code you did not write in this session.
- `spruce usage [--branch B] [--session S] [--since 7d]` shows tokens and estimated cost of agent work (by model,
  branch, session); `spruce journal resync --all` recounts it from transcripts.
- `spruce search <words or "a phrase">` finds earlier prompts, replies and tool calls in the journal
  (`--type prompt|message|tool`, `--branch B`); use it to look up why something was decided before.
- `spruce revert <task>` undoes a merged task through a new branch (a human merges it).
- To try another approach from an earlier point of a session: `spruce start --from-step N "<summary>"` (see
  `spruce journal list`); the new task starts from the working tree at that step.
- Before editing files a merge cannot combine (images, binaries, generated files): `spruce lock <path>`. If a
  checkpoint fails with `locked`, another task holds that file: drop your change to it or wait.
- Code files (JS/TS, Python, Rust, Go, Lua, Ruby) that two tasks both changed merge by declarations: separate new
  functions and methods, or new imports, do not conflict. Keep unrelated changes in separate declarations.
- A task that grew two unrelated changes: `spruce split <branch> --paths <files/dirs> --name <new> "<summary>"`
  moves those paths' changes into a new task; both stay open.
- Work that builds on an unmerged task: `spruce start --on <branch> "<summary>"`. `spruce pull` follows the
  parent; after it lands, `spruce pull` restacks onto main. `spruce merge --stack <name>` lands both (humans).
- After a review asked for changes, `spruce branch interdiff` shows what you changed since that review (main's
  changes left out); each `spruce finish` at a new head is a revision (`spruce branch revisions`).
- `spruce op log` lists spruce operations that moved refs (start, commit, push, finish, merge, close, …);
  `spruce op undo [N]` puts them back (a mistaken `close`, `commit` or `push`). Undoing a merge is for humans.
- `spruce log` lists what landed on main (task, who landed it); `spruce verify` checks main against
  `.spruce/people.toml` (agents never land). `docs/json.md` documents the `--json` fields.
- Journal hooks exist for Claude Code, Codex, Gemini CLI and Cursor: `spruce agent install <claude|codex|gemini|cursor>`
  (`--global` for the user config). If your steps are missing from `spruce journal`, suggest it to the user.
- Do not use `git commit`, `git checkout main`, `git rebase` or `git push` directly.

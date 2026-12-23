# spruce

[![ci](https://github.com/bobuk/spruce-vcs/actions/workflows/ci.yml/badge.svg)](https://github.com/bobuk/spruce-vcs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/spruce-vcs.svg)](https://crates.io/crates/spruce-vcs)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Branch-as-task version control for AI agents, on top of plain git.**

spruce gives coding agents (and the humans who supervise them) an [Oak](https://oak.space)-style workflow without
leaving git:

- **One branch = one task.** Agents start a branch, checkpoint without commit messages, describe *what and why* once,
  and mark the branch ready. A human squash-merges it into `main` — one commit on `main` per task. Where the project
  allows it, a registered agent [lands its verified work itself](#landings-by-agents), in its own name and for a person.
- **Every agent step is in git.** Hooks record each prompt, tool call, reply and a snapshot of the working tree into
  `refs/spruce/journal/*`. You can read the history in the CLI or the web viewer, roll the working tree back to any
  step, and ask `spruce why FILE:LINE` which task, step and prompt produced a line.
- **Parallel agents, each in its own worktree.** `spruce agent run "<task>"` creates a branch in a fresh worktree
  (build caches such as `target/` cloned copy-on-write, so builds stay warm) and launches the agent there.
- **Nothing but git.** All state — branch descriptions, ready flags, journals — lives in refs of the repository.
  The remote can be GitHub, GitLab, a bare repository over ssh or a folder on disk. Clone the repo and you have the
  full history of tasks and agent steps; move hosts with `git push --mirror`.

Status: early, actively developed. The CLI is designed for agents first: every command takes `--json`, uses fixed
exit codes and suggests `recommended_next_commands`.

## Contents

- [Installation](#installation)
- [Quick start](#quick-start)
- [Core concepts](#core-concepts)
- [Command reference](#command-reference)
- [Configuration](#configuration)
- [Public repositories](#public-repositories)
- [Safe mode](#safe-mode)
- [Protecting main](#protecting-main)
- [The viewer](#the-viewer)
- [Worktrees and parallel agents](#worktrees-and-parallel-agents)
- [Sparse worktrees](#sparse-worktrees)
- [JSON output and exit codes](#json-output-and-exit-codes)
- [Using spruce as a library](#using-spruce-as-a-library) (and [from Python](#from-python))
- [License](#license)
- [Roadmap](#roadmap)

## Installation

Requirements: **macOS or Linux** and **git ≥ 2.38** (spruce relies on `git merge-tree --write-tree`).

With [Homebrew](https://brew.sh) (macOS or Linux, arm64 or x86_64), with shell completions:

```sh
brew install bobuk-io/tap/spruce
```

If Homebrew asks you to trust the formula, run `brew trust --formula bobuk-io/tap/spruce`, then install again.

Prebuilt binaries for Linux and macOS (x86_64 and arm64) are attached to every
[release](https://github.com/bobuk/spruce-vcs/releases): unpack the archive and put `spruce` on your `PATH`.

With a Rust toolchain (≥ 1.88, e.g. from [rustup](https://rustup.rs)), from crates.io (the package is `spruce-vcs`,
since `spruce` is taken there; the command it installs is `spruce`):

```sh
cargo install spruce-vcs
```

Or from a checkout, with shell completions:

```sh
git clone https://github.com/bobuk/spruce-vcs spruce && cd spruce
./install.sh
```

`install.sh` checks the git version, builds a release binary and installs it to `${PREFIX:-$HOME/.local}/bin/spruce`,
plus bash, zsh and fish completions under `$PREFIX/share`. Use `PREFIX=/some/dir ./install.sh` to install elsewhere
and `--no-completions` to install the binary only. Alternatively: `cargo install --path crates/spruce-vcs`.

```sh
spruce --version        # spruce 0.1.0 (1a2b3c4d5e6f) — the crate version and the commit it was built from
```

### Shell completions

`install.sh` installs them for you; to do it by hand:

```sh
spruce completions bash > ~/.local/share/bash-completion/completions/spruce
spruce completions zsh  > ~/.zfunc/_spruce        # with fpath=(~/.zfunc $fpath) before compinit
spruce completions fish > ~/.config/fish/completions/spruce.fish
```

`elvish` and `powershell` are supported too.

## Quick start

```sh
# 1. Set up a repository. spruce needs a remote: any git URL, or let it create a local bare one.
cd my-project
spruce init --create-remote ../my-project.git     # or: spruce init --remote git@github.com:me/my-project.git

# 2. Connect your agent: Claude Code hooks (record every step) + the spruce skill (teaches the workflow).
spruce agent install claude            # this repository (.claude/settings.json)
spruce agent install claude --global   # or once for all spruce repositories (~/.claude)

# 3. Hand out tasks. Each one gets its own branch and worktree; the agent is launched inside it.
spruce agent run "Add a health check endpoint"
spruce agent run --detach "Fix flaky login test"   # headless, in the background; log in the worktree's git dir

# 4. Watch and review: branches, diffs, descriptions and every agent step.
spruce serve --open                    # http://127.0.0.1:7420/
spruce worktree                        # which agents work where, uncommitted changes
spruce branch list --ready

# 5. You merge: one squash commit on main per task, the description becomes its message.
spruce merge --dry-run add-a-health-check-endpoint
spruce merge add-a-health-check-endpoint
#    Or let the agent land what passed your checks: register it in .spruce/people.toml ("Landings by agents").
spruce worktree prune                  # remove worktrees of merged branches now (they also go by themselves after a day)
```

Inside the task worktree the agent (or you) works like this:

```sh
spruce commit                          # checkpoint everything, no message, no staging
spruce desc "Add /health" --append     # the future commit message on main
spruce pull                            # merge the latest main into the branch (never rebase)
spruce start --on <branch> "<summary>" # stack a task on an open one; it lands after it
spruce finish --desc "Add /health endpoint

- returns build version and uptime
- used by the load balancer"           # commit + push + description + ready
```

Without an agent, the same flow is `spruce start "<summary>"` → edit → `spruce commit` → `spruce finish`.

## Core concepts

**Task branches.** `spruce start "<summary>"` creates a branch from the head of `origin/main`, named after the
summary (`--name` to choose; without a summary `<user>-<6 hex>`). Branches start from `main`, or from another open
task with `--on` (a stack: it lands after its parent). Locally `main` is never checked out — you are either on a task branch or detached at `main`
(`spruce switch --detach`). `main` changes only through `spruce merge`. A name may hold `/` (`feature/x`, or
`cm/<ticket>` made by another program and adopted); git cannot keep a branch next to a folder of branches with its
name (`cm` and `cm/x`), so such a name is refused (`name_clash`, naming the other branch; merged and closed branches
keep their name). Names made from a summary never contain `/`.

**Checkpoints.** `spruce commit` records all changes (`git add -A`) as a commit with an empty message
(`checkpoint.message`). There is no staging area, no stash, no rebase and no amend; history of a branch is never
rewritten. `spruce pull` merges `main` into the branch.

**Descriptions → squash commits.** `spruce desc` sets the branch description. It is what a reviewer reads and it
becomes the message of the single squash commit on `main`, followed by trailers:

```
Add /health endpoint

- returns build version and uptime

Spruce-Branch: add-health-endpoint
Spruce-Head: <last commit of the branch>
Spruce-Author: <who started it>
Spruce-Journal: <agent session id>    # one per session that worked on the branch
```

**Ready and merge.** `spruce ready` (or `spruce finish`) marks the branch ready *at its current
head*: the flag records the head sha, so any later push makes the branch not-ready again. `spruce merge` lands only what
the [merge policy](#merge-policy) allows: a branch that is ready and has no open change request. It squashes the
branch onto `main` with a single atomic push (it does not need a working copy and retries when `main` moved), closes
the branch and deletes `refs/heads/<branch>`. Agents publish; a human runs `spruce merge`, or, where main allows it, a
registered agent runs `spruce merge --agent <its address>` after the project's checks ([Landings by
agents](#landings-by-agents)). Nothing else lands: not `spruce finish`, not a push, not a hook at the end of a turn.
`spruce close` abandons a branch (`spruce branch reopen` brings it back); `spruce revert <task>` undoes a merged task
through a new branch that is finished and landed like any other.

**The journal.** With hooks installed, every agent step becomes a commit in `refs/spruce/journal/<session>`:
`event.json` (type, time, agent, branch, step number, data) with the previous event as first parent and a snapshot of
the working tree as second parent (taken without touching your index; unchanged files cost nothing). Event types
include `session.start`, `prompt`, `tool.call`, `tool`, `message`, `subagent.stop`, `compact`, `notification` and
the session transcript at the end. When an agent changes a file outside of a task branch, a branch named after the
prompt is started for it (`journal.auto_start`); at the end of every turn the branch is checkpointed and pushed
together with the journal (`journal.checkpoint_on_stop`). Outputs are truncated and secret-looking strings masked
(`journal.redact`). Agents without hooks can write events with `spruce journal record`. All this is in the project's
repository and goes to its remote; `journal.mode` keeps journals out of both ([Where journals are
kept](#where-journals-are-kept)).

**Conflicts seen before they happen.** Right after an agent edits a file (Claude Code's `PostToolUse`), spruce merges
the file in the working tree with the version of every other open task that changed it, as `spruce merge` would
(merge by declarations included). When that would conflict, the agent is told at once, as context for its next
step: which task (and its description's first line), which file and which declarations ("task `other` (\"Make a()
return ten\") also changes app.py: merging it with yours would conflict in def a"). Each conflict is told once per
session; `journal.warn_conflicts = false` turns it off.

**Marks — deploy pointers.** A mark is a named pointer to a commit on `main` (`prod`, `staging`) for deploys:
`spruce mark create prod` puts it at the head of `main`, `spruce mark move prod` moves it forward after the next
landing, `git checkout marks/prod` checks out what it points to. It moves only forward along `main`; going back is an
explicit `spruce mark rollback prod <commit> --reason ...`. `spruce mark pause` keeps it from moving forward (an
incident, a freeze) until `spruce mark resume`, and `spruce mark log prod "deployed to eu-1"` keeps a free-form
record of what was done with it at its current commit. Every change is a commit of the mark's history
(`refs/spruce/marks/<name>`: `mark.toml`, the event as the message, the target as the second parent) pushed together
with `refs/marks/<name>` (the target itself) in one compare-and-swap push, retried when another clone changed the mark
meanwhile; `spruce verify` reports a mark that went back without a rollback or whose `refs/marks/<name>` was moved
with plain git. `spruce mark follow prod --check ./check.sh --run ./deploy.sh` moves the mark by itself: it checks
each new head of `main`, moves the mark when the check passes, deploys, and rolls back and pauses the mark when the
deploy fails; `spruce mark watch prod` blocks until the mark moves or is paused (for agents waiting on a deploy).

**Refs layout.**

```
refs/heads/main                   code of main; changes only through `spruce merge`
refs/heads/<branch>               code of an open task branch (plain git)
refs/spruce/branches/<branch>     branch metadata history: branch.toml, description.md, ready
refs/spruce/journal/<session>     agent journal: one commit per step, snapshots as second parents
refs/spruce/marks/<mark>          mark history: mark.toml, one commit per event, the target as second parent
refs/marks/<mark>                 the commit the mark points to (`git checkout marks/<mark>`)
refs/spruce/journal-meta/<id>     a journal without its text, on a remote that others can read
.spruce/config.toml (in main)     repository policy, see Configuration
<git dir>/spruce/config.toml      personal overrides (not committed)
```

Each metadata commit's message is the event (`start`, `push <sha>`, `desc`, `ready`, `close`, `merge <sha>`) and
its parents are the previous metadata commit and the branch head, so merged and closed branches stay reachable and
`git log refs/spruce/branches/<branch>` is the audit log of a task. They come with
spruce's own fetches, not with a plain `git fetch`. A remote that is not known to be private has anonymous copies of
records and marks instead, under names like `task-<id>`: see [Public repositories](#public-repositories).

A record written here that the remote has not taken (a refused push, no network) stays through every fetch and goes out
with the next `spruce push` that succeeds; `spruce status` and `spruce doctor` say how many wait. When a record was changed
here and on the remote, both versions are kept, neither is sent, and `spruce records` shows how to decide.

## Command reference

Every command accepts `--json`. `spruce <command> --help` shows all options.

### Setup

| Command | What it does |
|---|---|
| `spruce init [PATH] [--remote URL \| --create-remote PATH] [--local-main] [--no-lock-driver]`, also `spruce setup` | Set up spruce in a directory (runs `git init` if needed) and add the refspecs of journals. Says who can read the remote and what it will get ([Public repositories](#public-repositories)). If the remote has no `main`, seed it: an empty repository gets a default `.spruce/config.toml` and an initial commit. Ends detached at `main`. `--create-remote` creates a bare repository and uses it as the remote. `--local-main` keeps `main` as a local branch (`main = "local"`): no remote is needed, merges move the local branch with compare-and-swap, fetch never moves it; with a remote, task branches and their metadata still go there, main does not. Also sets up the lock-file merge driver (below) unless `--no-lock-driver`: `.gitattributes` lines (in the initial commit of a new repository, else left for you to commit) and git config. |
| `spruce clone URL [DEST] [--path DIR]...` | Clone a spruce repository and leave it detached at `main`; configures the lock-file merge driver when `.gitattributes` asks for it. With `--path`, a partial clone (`--filter=blob:none`) with a sparse checkout of those directories (see [Sparse worktrees](#sparse-worktrees)). |
| `spruce merge-driver install [--no-attributes]` | Set up the lock-file and structural merge drivers in this repository: git config, and `.gitattributes` lines for every known lock file and source file type (commit them; or, with `--no-attributes`, put the lines in `<git dir>/info/attributes`: see [No spruce files in the tree](#no-spruce-files-in-the-tree)). In a bare repository only the git config (see [Merging through `git merge-tree`](#merging-through-git-merge-tree-programs-such-as-the-cm-train)). |
| `spruce merge-driver code O A B PATH` | The structural merge driver, run by git (`%O %A %B %P`) for source files: a line merge first, and where that conflicts a merge by declarations (see "Code merges by declarations"); exit 1 on a conflict. |
| `spruce merge-driver lock O A B PATH` | The driver itself, run by git (`%O %A %B %P`): regenerates lock file PATH from the merged manifest; exit 1 on a conflict. |
| `spruce agent install <claude\|codex\|antigravity\|pi\|cursor\|gemini> [--global \| --local] [--absolute]` | Install journal hooks and the spruce skill for an agent. Claude Code: `.claude/settings.json` (default), `.claude/settings.local.json` (`--local`) or `$CLAUDE_CONFIG_DIR` / `~/.claude` (`--global`). Codex, Antigravity, Pi and Cursor: see [What is recorded of each agent](#what-is-recorded-of-each-agent); Gemini CLI: `.gemini/` or `~/.gemini`. Global hooks act only in spruce repositories. Existing config is merged and backed up; installing twice changes nothing. The output says what is left to do before the agent runs the hooks (`activation`). `--absolute` makes hooks call this binary by absolute path. |
| `spruce agent uninstall <claude\|codex\|antigravity\|pi\|cursor\|gemini> [--global \| --local]` | Remove spruce hooks and the skill. |
| `spruce completions <bash\|zsh\|fish\|elvish\|powershell>` | Print a shell completion script. |
| `spruce safe check [--history]` | Look for secrets, unknown binary files and oversized files in what a commit would take now, or in everything the refs reach and the journals hold. See [Safe mode](#safe-mode). |
| `spruce doctor [--fix]` | Check everything the work depends on: git, the spruce programs, the agents with their hooks and instructions, room and access, merge drivers, remotes, the signing key, the journal, tracked secrets. Changes and sends nothing; `--fix` puts back what spruce installs. See [Checking everything: `spruce doctor`](#checking-everything-spruce-doctor). |

### Checking everything: `spruce doctor`

`spruce doctor` looks at what the work with spruce depends on and says of each thing whether it is `ok`, a `warning` or a
`blocker`, why, and which command to run next. It works outside a repository too (the machine and your own agent setup).
`-` marks what does not apply here, and *incomplete* what could not be found out: that is a warning, never "ok".

| Checks | What is looked at |
|---|---|
| `git.version`, `spruce.binary`, `spruce.path` | git 2.38 or newer; whether `PATH`, hooks and merge drivers lead to the spruce that is running |
| `agent.<name>`, `.hooks`, `.command`, `.instructions`, `.duplicate` | Claude Code, Codex, Gemini CLI and Cursor, if they are here: hooks and the spruce instructions for you (`global`), for the project and in Claude Code's `local` settings. One healthy place is enough. Instructions as an older spruce installed them (`old`) are told from those somebody changed (`changed`) |
| `repository`, `attributes`, `driver.lock`, `driver.code` | A repository that is broken, not just absent; the `.gitattributes` rules in effect and the merge drivers they name |
| `disk.*`, `access.*` | Room (a warning below 1 GiB, a blocker at none) and the right to read and write, for the worktree, git, spruce, journal and temporary folders |
| `remote.project`, `remote.journal` | Whether the remotes can be read: `offline`, `timeout`, `not_authorized`, `missing`, or `missing_or_denied` when the host does not say which |
| `visibility.*`, `journal.delivery`, `journal.content` | Where the journal goes, whether everybody may read it there (asked with `gh`), and how much of it is sent by the policy in force; full content in a public place is pointed out by itself |
| `publications` | What the project's remote has of journals, records and marks already. Full ones that others may read are a warning, with the commands that take them away ([Public repositories](#public-repositories)) |
| `journal.mode`, `.queue`, `.transcripts`, `.unsent` | The settings in effect; steps that wait to be written, finished steps the journal lacks (`spruce journal resync --all` adds them), and sessions not sent yet: three separate counts |
| `signing` | Whether the key git signs with is ready, locked or missing. Nothing is signed |
| `fsmonitor`, `paths.secrets`, `repository.metadata` | git's fsmonitor daemons whose repository is gone (macOS); tracked files whose [path class](#path-classes) is `local`; records not on the remote |

It reads only. No agent is started, no ref changes, no step is imported or sent, and nobody is asked for a password. Slow
questions run at the same time, 3 seconds each and 10 in all; what does not answer by then is stopped and reported.
Contents of files, keys, logins and what tools print are never shown.

`spruce doctor --fix` repairs three things: instructions an older spruce installed and nobody changed, hooks missing
beside other hooks of spruce's, and merge drivers the attributes ask for that git's config lacks. Each file is copied
first, and the report has the command that puts the copy back. What git tracks, links, files changed by hand and files
that cannot be read stay as they are and are listed with the reason. **It stops no process**: a leaked fsmonitor daemon
comes with the command that stops that one.

Exit codes: 0 with nothing worse than warnings, 6 when everything in the way is the network or a login, 1 otherwise. The
report is complete in each case. For `--json` see [docs/json.md](docs/json.md#spruce-doctor).

Other commands remind you, at most once a day for each installation, when the instructions of an agent are from an older
spruce: one line on stderr, never with `--json`, in hooks or in merge drivers.

### Working on a task

| Command | What it does |
|---|---|
| `spruce start [SUMMARY...] [--name NAME] [--worktree [--dir DIR] [--path DIR... \| --full]]` | Start a branch from the head of `main` and push it; `--worktree` puts it in a new worktree, which checks out the sparse paths of this one (`--path`: these directories, `--full`: every file). |
| `spruce status` | Where you are (branch, description, ready, ahead/behind, changes, sparse paths), review comments asking for changes, other open branches that touch the same files (and whether they conflict), and what to do next. |
| `spruce commit [PATHS...] [--push] [--no-verify]` | Checkpoint all changes (or only PATHS); no staging, no message. `--no-verify` skips the pre-commit hook. |
| `spruce desc [TEXT...] [--file F] [--append]` | Show or set the branch description (the future commit message on main). |
| `spruce diff [--branch] [--stat] [-- GIT-DIFF-ARGS]` | Uncommitted changes; with `--branch` everything the branch contributes relative to `main`. |
| `spruce push [-f]` | Publish the branch and its metadata. |
| `spruce push --dry-run` | Send nothing and show who would get what: each address (and whether the public can read it), branches and commits, records, journals and the size. Of the journals it says whether they have prompt texts, replies of the agent, output of commands and snapshots of files, read from the very commits that would go, not from the settings. What a public place (or one nobody can tell about) gets for the first time is set apart; where it gets anonymous copies ([Public repositories](#public-repositories)), those are what is shown. `finish --dry-run` and `merge --dry-run` show the same; `--json` has it as `would_send` ([docs/json.md](docs/json.md)). Hooks do not run. |
| `spruce start --from-step N [--session S] "<summary>"` | Start a task from the working tree of a journal step (the last snapshot at or before step N; session: the current one): the first checkpoint is that snapshot, on the main commit the step's branch was based on. The metadata keeps `forked_from` (session, step); the viewer links back to the step, and a step page has a "Start a branch from here" form (creates the branch without checking it out; not in `--read-only`). |
| `spruce start --on BRANCH "<summary>"` | Stack a task on another open one: it starts at that branch's head and its diff (CLI, viewer) is against it. `spruce pull` follows the parent while it is open (not main). Merging it while the parent is open is refused (`parent_open`); `spruce merge --stack NAME` lands the parent(s), then it. Once the parent landed (or was closed), `spruce pull` restacks it: only its own changes are replayed onto main (conflicts are recorded as with any pull); `spruce merge` also lands only its own changes even without a restack. The viewer shows the stack on the branch pages. |
| `spruce pull [--continue \| --abort]` | Merge `main` (and the remote copy of the branch) into the current branch. A conflict does not stop the work: the merge is committed with conflict markers in the files and the conflicts are recorded in the branch metadata (`conflicts`: path and the base/ours/theirs blobs). The branch shows as `conflicted` until they are resolved; `finish`, `ready`, `merge` and another `pull` refuse (exit 5, `unresolved_conflicts`). `--continue`/`--abort` finish a merge left in progress by older spruce versions. |
| `spruce lock PATH... [--reason R]` | Lock files or directories for the current branch (for what a merge cannot combine: images, binaries, generated files). Until the branch is merged or closed, a checkpoint, `finish` or `merge` of another branch that changes a locked path is refused with exit 5 (`locked`, naming the branch, owner and reason). The table lives in `refs/spruce/locks/table` (`locks.toml`), updated with compare-and-swap pushes and fetched with every fetch. With `[locks] required = ["*.png", "assets/**"]` (gitignore-like globs) a branch must hold the lock to change such paths (`lock_required`). `spruce status` lists the locks the branch holds and the locked files it changes; the viewer has `/locks` and a card on the branch page. |
| `spruce unlock [PATH...] [--force]` | Release locks of the current branch (all of them without paths); `--force` breaks another branch's lock. Locks are released by themselves when their branch is merged or closed. |
| `spruce locks` | List the locks (and `[locks] required`). |
| `spruce records` | Where task records are kept (`records = "remote" \| "local"`), which ones wait for a push, are in conflict or are held here, and what to do about them. |
| `spruce records publish [--yes] [--diverged ours\|theirs]` | After a switch back from `records = "local"`, or for records in conflict or held here: show the records (and how many commits) that would go to the remote; with `--yes`, publish them and share records from then on. Records changed on both sides need `--diverged`. |
| `spruce records discard [--yes]` | The other way: show the records the remote does not have as they are here; with `--yes`, delete them here and take the remote's. |
| `spruce split NAME --paths P... [--name NEW] "<summary>"` | Move the changes a task makes under some paths (files, directories, pathspecs; relative to the current directory) into a new task: NEW gets exactly those changes on NAME's base (a stacked NAME's NEW is stacked on the same parent), NAME gets a checkpoint that puts those paths back as they are on its base (its worktree moves with it; refused when it has uncommitted changes to them). Both stay open and are published; NEW's metadata has `split_from`, and its viewer page shows the source's agent steps from before the split. |
| `spruce resolve [PATH...]` | Mark conflicted files resolved: named files must have no markers left (binary or deleted-on-one-side files are resolved by naming them); without paths, every file whose markers are gone. Checkpoints the resolution. A plain `spruce commit` also clears files whose markers are gone. |
| `spruce conflict status` | List conflicted paths. |
| `spruce conflict explain [PATH...]` | Each conflict a pull left, with where both sides come from: the declaration it is in, and for ours and theirs the task, the first line of its description and the prompt of the agent step that wrote those lines (from `spruce why`). So an agent settling it keeps both intents, not only both texts. `spruce pull` suggests it when it leaves conflicts. |
| `spruce conflict take PATH --ours \| --theirs` | Resolve a conflicted path with one side. |
| `spruce restore PATHS... [-s REV]` | Discard changes to paths (from `HEAD`, or from REV). |
| `spruce restore --step N [--session ID] [PATHS...]` | Roll the whole working tree back to the snapshot after journal step N; with PATHS, only them, exactly (files under them the snapshot lacks are removed; ignored files stay). The tree as it was is recorded as a step first, so it can be undone the same way. |
| `spruce undo --step N[..M] [--session ID] [--dry-run]` | Undo exactly what step N (or steps N..M) did and keep everything after it (3-way merge; exit code 5 leaves conflict markers). The undo is journaled, so it can be undone too. |
| `spruce switch [NAME] [--detach]` | Switch to a branch (fetching it if needed), print the current one, or `--detach` to look at `main`. |
| `spruce finish [--desc TEXT \| --desc-file F] [--dry-run]` | Commit, push, set the description and mark ready — the last command of a task. `--dry-run`: do none of it, show who would get what. |
| `spruce ready [--off]` | Mark the branch ready to merge at its current head (or clear the flag). |

### Review and merge

| Command | What it does |
|---|---|
| `spruce branch list [--all] [--ready]` | Open branches (`--all`: also merged and closed) with status, ready flag, description and overlaps with other branches. `spruce branch` alone lists too. |
| `spruce review [BRANCH] [--thread ID]` | The review of a branch: comments, verdicts and [threads on lines](#threads-on-lines); `--thread` shows one thread. |
| `spruce review [BRANCH] -m TEXT [--request-changes \| --approve]` | Comment on a branch; `--request-changes` marks it "changes requested" and un-readies it: it cannot land until a later `--approve`, or a push and a new `spruce ready`. The viewer's branch page does the same with buttons. |
| `spruce review [BRANCH] --at PATH:LINE[-LAST] [--side new\|old] [--request-fix] -m TEXT` | Start a [thread on lines](#threads-on-lines) of the branch's diff. With `--request-fix` the branch cannot land until the thread is resolved. |
| `spruce review [BRANCH] --reply ID -m TEXT`, `--resolve ID [-m TEXT]`, `--reopen ID [-m TEXT]` | Answer in a thread, resolve it, open it again. |
| `spruce branch show [NAME]` | One branch: metadata, description, diffstat against `main` and its event log. |
| `spruce merge BRANCH --dry-run [--offline]` | Check that the branch may land (the same [merge policy](#merge-policy)) and merges cleanly into `main`, and show the stat and who would get what (as `push --dry-run`); `--offline` skips the fetch and says nothing of what would be sent. |
| `spruce merge [BRANCH]` | Squash-merge into `main` with one atomic push; closes the branch. Refuses what the [merge policy](#merge-policy) does not allow (exit 9) and branches without a description. Then merges the new `main` into clean worktrees of other open branches when that merges cleanly (`worktree.auto_pull`). |
| `spruce merge [BRANCH] --override REASON [--stack \| --dry-run]` | Land although the merge policy does not allow it; the reason (one line) and what was bypassed stay in the task's record. |
| `spruce merge [BRANCH] --agent EMAIL [--head COMMIT \| --stack] [--dry-run]` | Land as the agent registered with exactly this address, when main allows it: see [Landings by agents](#landings-by-agents). `--head` is the commit the checks passed at: another one on the branch is `head_moved` (exit 5). No `--override`. |
| `spruce close NAMES... [--reason TEXT]` | Close branches without merging. |
| `spruce branch reopen NAME` | Reopen a closed branch. |
| `spruce branch adopt NAME [--base REV] [--desc TEXT \| --desc-file F] [--external-id ID] [--push]` | Track a branch another program made: writes only its spruce metadata (base, description, `external_id`, an `adopt` event). No worktree, nothing checked out, nothing pushed unless `--push` (with main on the remote, unpublished metadata is dropped by the next fetch). |
| `spruce branch revisions [NAME]` | Revisions of a task (like patchsets): every `finish` / `ready` at a new head records revision N (head, its base on main, time, a hash of the description). The last reviewed one is marked. |
| `spruce branch interdiff [NAME] [--from A] [--to B] [--stat]` | What changed between two revisions (a number, `reviewed`, `head` or a commit). Default: the head of the last review (changes requested / approved), else the previous revision → the current head. When main moved in between, A's own changes are first replayed onto B's base, so main's changes don't show. The viewer's branch page lists revisions and "changes since the last review". |
| `spruce branch wait [NAME] [--for EVENTS] [--timeout SECS] [--interval SECS] [--from STATE]` | Block until something happens to a branch (default: the current one), then print it. Events, comma-separated: `merged`, `closed` (the branch is in that state, also when it already was), `review` (a new comment, change request or approval; a thread on lines that is new, answered, resolved or reopened), `ready` (the ready flag changed), `pushed` (the branch head moved), `main` (main moved), `all`; default `merged,closed,review`. Every `--interval` seconds (default 5) one `git ls-remote` asks for the branch, its metadata and main; it fetches only when one of them changed. The comparison is with what this clone saw before the call, or with `--from STATE`: the `state` an earlier wait printed, so nothing that happened between two waits is missed. Exit 3 (`timeout`) after `--timeout` seconds: retry with the `--from` it recommends. For agents after `spruce finish`. Library: `spruce_vcs_core::branch_wait`. |
| `spruce branch trailers NAME [--by "Name <email>"]` | Print the trailers a landing commit made by another program should end with: `Spruce-Branch`, `Spruce-Head`, `Spruce-Author`, `Spruce-Merged-By`. Library: `spruce_vcs_core::trailers(&BranchMeta)`. |
| `spruce branch merged NAME --commit SHA [--by "Name <email>"]` | Record that another program landed the branch on main as `SHA`: status `merged`, `merged_as`, `merged_by` (default: you). The commit must be on main. |
| `spruce revert TARGET [--name NAME]` | Undo a merged task (branch name) or a commit on `main` through a new branch: checked, finished and landed like any other task, by a person or by an agent that may. |
| `spruce serve [--port 7420] [--bind 127.0.0.1] [--open] [--fetch-interval 30] [--read-only] [--public-read] [--public-url URL]` | Start the web viewer for this repository (one per repository; prints the URL if it already runs). `--port 0` takes any free port; with `--json` the URL, port and pid are printed as one JSON line as soon as it listens. `--read-only` serves pages only: no review, merge or close actions, no background fetch. `--public-url https://host[:port]` (default: none) names the HTTPS reverse proxy through which one can log in from the network, `--public-read` (default: off) lets the network read without a login ([the viewer from the network](#the-viewer-from-the-network)). The theme follows the system; the button at the top right switches auto → light → dark and is remembered in a cookie. |
| `spruce serve status` | Whether a viewer is running for this repository. |
| `spruce serve stop` | Stop it. |

### Threads on lines

A comment can be about lines of a branch's diff, and answered there:

```sh
spruce review --at src/main.rs:10-12 --comment "Why twice?"
spruce review --at src/main.rs:8 --side old --request-fix --comment "This check has to stay"
spruce review --reply <id> --comment "It is back, in parse()"
spruce review --resolve <id>
```

Lines count in the file as the branch has it (`--side new`, the default: added and unchanged lines), or as it was before
(`--side old`: deleted and unchanged ones). A range is in one file and on one side. The viewer does the same with a click on
a line number, and [GitHub PRs](#github-pull-requests) of a task take part with `spruce pr sync`.

- **A thread stays on its lines.** Each read looks up where they are now: through insertions and deletions around them,
  renames, and moves of the block with its text. Lines that changed or are gone, or could be in two places, make the thread
  `outdated`: it shows the commit, the lines and the text it was made on, and can be answered as before.
- **`--request-fix` blocks the landing** (`changes_requested` in the [merge policy](#merge-policy)) until that thread is
  resolved. A push, `spruce ready`, an approval, a reply, or lines that are gone do not end it. Every other thread never
  blocks. Anybody who can review can resolve; who did is kept.
- `spruce status` lists the threads nobody resolved, with their ids and where they are, so an agent finds them.
- Threads are kept in `review.toml` with the rest of the review, and travel with it: a remote that is
  [public or unknown](#public-repositories) does not get them. A spruce before this version drops them from the record when it
  adds a review comment to the task: update all machines.

### Merge policy

`spruce merge`, `merge --stack`, `merge --dry-run`, the viewer's merge button, `Repo::branch_merge` and Python's
`merge()` ask the same of exactly the commit that would land:

- it is marked ready (`not_ready`): `spruce ready` or `spruce finish` on the branch;
- the last verdict on it is not a change request (`changes_requested`). A comment or another `spruce ready` does not end
  a request; a later approval does, and so does a push, after which the branch needs `spruce ready` again. Beside it,
  every [thread that requests a fix](#threads-on-lines) has to be resolved: an approval or a push does not do that;
- `merge.required_approvals` different reviewers approve it (`missing_approvals`; default 0). The last verdict of each
  counts, reviews synced from the task's PR too. The number is the highest of the project's config in the work tree,
  the one on `main`, and the personal one: neither a personal config nor the branch itself can lower it;
- the last result of each of `merge.required_checks` at it, recorded for this very task, is a success (`missing_checks`,
  `failed_checks`; none by default). `spruce run --check NAME -- CMD` and `spruce check record` record results
  ([docs/ci.md](docs/ci.md#results-of-checks)); spruce runs nothing by itself, and what GitHub shows on a PR does not count.
  The names in the project's config, in the one on `main` and in the personal one add up;
- the owners of the protected files it changes on `main` approve these changes (`missing_owner_approvals`), when main has
  [`.spruce/owners`](#path-owners-spruceowners), and the rules there can be used (`invalid_owner_rules`).

What is not met is one error, `merge_policy` with exit code 9, that names every blocker of every branch and how to
remove it; nothing has moved. A stack is checked whole before its first branch lands, and each branch again as it
lands. A PR task (`spruce pr adopt`) needs `spruce ready` too.

`--override "<why>"` lands anyway. It lets past the first four conditions and nothing else (not path owners, a conflict, a
lock, or what safe mode refuses); the reason and the bypassed conditions stay in the task's record, also after the branch is gone:
`spruce branch show <task>`. Reviewers are the names people have in git, not verified accounts: this keeps a team from
landing something by mistake, it is no access control. A program that moves `main` itself asks `Repo::merge_blockers`
before it does; `spruce branch merged` and `Repo::branch_merged` only record what has landed.

### Landings by agents

An agent that has run the project's checks can land its task itself:

```sh
spruce merge <task> --agent claude@agents.example --head <the commit the checks passed at>
```

**Who may.** Only what is on `main` right before the landing says so, and both parts are a person's to give:

1. `[merge] agent = true` in `.spruce/config.toml`. `spruce init` writes it for a **new** project. A project without the
   key, and one with `agent = false`, is landed by people; only the first is told by `spruce status` how to change that.
2. An entry in `.spruce/people.toml` with `role = "agent"`, that address, and `on_behalf_of` a person listed there: the
   sponsor, who answers for what it lands.

```toml
[[people]]
name = "Ann"
email = "ann@example.com"

[[people]]
name = "Claude"
email = "claude@agents.example"     # what `--agent` is given; any address, but the same one everywhere
role = "agent"
on_behalf_of = "ann@example.com"    # Ann adds this herself, and lands it
```

spruce registers nobody by itself. A branch that changes these files does not land by its own word, and a personal config
can only say no (`agent = false`).

**What is asked.** The [merge policy](#merge-policy), required checks and path owners included, as of everyone, at the very
commit that lands, and again at each retry and for each branch of a `--stack`. Three things are stricter:

- no `--override` (`agent_override`, exit 2);
- the agent does not approve its own work: approvals and `--approve` given as the agent, as the task's author or under
  this clone's git identity do not count, nor do they end a request for changes. An agent that commits under its
  sponsor's name thus rules the sponsor's approval out: where approvals are required, give the agent
  a git identity of its own (`user.name` and `user.email`);
- it does not wave a [requested fix](#threads-on-lines) away either: a thread resolved by one of these three, or by
  someone unknown (GitHub does not always say who), counts only when something was committed to the branch since the fix
  was requested. Else a reviewer reopens and resolves it.

What is missing is in the `merge_policy` error (exit 9): `agent_landing_off`, `agent_not_registered`, `no_sponsor`, next to
the other conditions. The task stays open and `main` where it was.

**What is kept.** `Spruce-Merged-By` and `merged_by` name the agent, whatever git identity it works under;
`Spruce-Landed-Via: agent` and `Spruce-Sponsor` (in the task's record: the file `agent_landing.toml`, `agent_landing`
in JSON) say how it landed and for whom. `spruce log --json` and `spruce verify` show both. (The trailers are in the
commit on `main`, for everyone who can read it; [public copies](#public-repositories) of the task's record name neither
the agent nor its sponsor.) verify asks the rules `main` had right before each such landing, so a permission taken back
later does not make old landings wrong, and one given later does not make them right.

**What the agent does.** The installed instructions (Claude Code, Codex, Gemini CLI, Cursor and the others) have it read
`landing` in `spruce --json status` at every task, so one `--global` installation serves projects with different rules:

- `manual`: it checks its work, runs `spruce finish` and stops;
- `agent`: it reads the review, commits, pulls main, runs the project's checks, `spruce finish --desc-file`, lands the
  checked commit, and says so only when `main` has it. After a failed check, a conflict or a requested change it fixes
  that and checks everything again; when an approval or a decision is missing, or a check cannot run where it works, it
  stops with the task open.

**spruce runs no checks for a landing**: the agent runs what the project says, and answers for it with its sponsor. To have
it on record, name the checks in [`merge.required_checks`](docs/ci.md#required-checks): then nothing lands without a
success recorded at that very commit. The agent runs them with `spruce run --check NAME -- CMD`, which records what came
out. A result counts whoever recorded it, the agent too: it is a statement, no proof. Where that is not enough, require
approvals, protect paths with [owners](#path-owners-spruceowners) (`.spruce/` itself is a good first one), or set
`agent = false`.

**In a CM Run** CM's instructions go first: the agent only commits, and CM's train checks and lands. The train lands as
`external_agent`, as before, and does not need `merge.agent`.

**An existing project** changes nothing until a person decides. To let agents land there:

1. Update spruce, then the instructions: `spruce agent install <claude|codex|gemini|cursor>` once more (with `--global` if
   they are there), or `spruce doctor --fix`. Older instructions tell the agent never to merge.
2. Start a task that adds `agent = true` under `[merge]` in `.spruce/config.toml` and the agent's entry to
   `.spruce/people.toml`, and land it yourself: `spruce merge <task>`.
3. `spruce status` now says `landing: agent (Claude <...> for Ann <...>)`.

To keep people landing and hear no more of it, land `agent = false`.

### Path owners: `.spruce/owners`

The file names who must approve changes of which files, whoever else approves the branch:

```text
# .spruce/owners: the last matching line wins
*                   @lead
include .github/CODEOWNERS
/payments/          Ann Smith <ann@example.com> bob@example.com @cid approvals=2
/payments/docs/
*.sql               bob@example.com   # in any folder
```

Here a change of `payments/api.rs` needs two of Ann, Bob and @cid, one of `payments/docs/intro.md` nobody in particular
(a line without owners takes files out), one of `payments/new.sql` Bob. The names are examples: spruce knows no special
folder.

- **Patterns** are those of CODEOWNERS, from the root of the repository. `*` and `?` stay within one folder, `**` spans
  any number. `/docs/` is all there is in that folder, `docs/*` only the files directly in it, `/docs` a file or a folder
  of that name. A pattern with no slash but at its end (`*.sql`, `build/`) holds in every folder. `\ ` is a space in a
  name, `#` before a word starts a comment. Case matters.
- **Owners**: `@login` is the author of a review synced from GitHub (`github:@login`, any case); `ann@example.com` whoever
  has exactly this address in git; `Ann Smith <ann@example.com>` both the name and the address.
- **`approvals=N`** is how many different owners must approve, 1 without it. 0, or more than the line has different
  owners, is an error.
- **`include .github/CODEOWNERS`** puts the lines of that file, as the same commit of `main` has it, in this place; its
  lines can also be copied here as they are. CODEOWNERS alone does nothing in spruce. A team (`@org/team`) is an error,
  because spruce does not ask GitHub who is in it: name its members. `!`, `[ ]` and GitLab's sections are errors too, as
  they are on GitHub; `approvals=` and `Name <email>` are only for `.spruce/owners`.

**Whose rules, which changes.** The rules are those of the commit of `main` right before the landing: a branch that
changes them lands by the old ones. What counts is what the landing changes on `main`, computed by the merge itself:
files that come, go, or change in content, mode or type; a renamed file is one that goes and one that comes, each with
its own owners. All of it is asked again when `main` moves.

**Which approvals.** The last verdict of an owner (comments aside) counts for a file when the commit they reviewed made
the very change that lands: the same content and mode, or the file's removal. So an approval stays good while other files of
the branch change, and has to be given again when this file does, or when merging gives a content the owner has not seen.
An approval that cannot be checked, for example of a commit that is not in this clone, does not count. One person counts
once for a file, and one approval serves both the owners and `merge.required_approvals`, which goes on counting only
approvals of the very commit that lands. An owner may approve their own work, as in the rest of the policy. Someone who
reviews both with git and on GitHub counts as two when a rule names both their address and their login: name one.

**What it says.** `spruce status` (before `spruce ready` too), the branch's page and a refusal for missing owners name
every protected file, those that have all their approvals too, its owners, the approvals that count and those that do not
count any more, how many are missing, who may give them, and `spruce review <task> --approve`. In `--json` that is `path_owners` ([docs/json.md](docs/json.md#path-owners)). A stack
is checked whole, each branch on `main` as the ones below it will leave it, before the first one lands.

**When the rules are wrong** (an unknown word, a team, a missing include) nothing can land: the error names the file and
the line. A branch that would bring such rules to `main` does not land either. If they got there with plain git, someone
who may push `main` fixes them there, and `spruce verify` has the landings of that time (`owner_rules_invalid`) until
[`.spruce/verify.toml`](#accepted-exceptions-spruceverifytoml) accepts them.

**What it does not do.** The client enforces this; whoever may push `main` can go round it, and names and addresses in git
are not verified accounts ([Protecting main](#protecting-main)). `--override` does not let path owners past: they
approve, or someone with write access to `main` pushes there. Afterwards `spruce verify` tells: a landing of protected
files names the reviews it went by (the trailer `Spruce-Review`, a commit of the branch's metadata, which stays when the
branch is gone), and verify asks these reviews again, by the rules of that time. It reports the commit and the files
when approvals are missing (`owner_approvals_missing`), when there is no such record (`owner_evidence_missing`: a push
with plain git, a program that did not ask, or a clone of a remote that gets [no reviews](#public-repositories)), and
never by what is approved later. Landings from before the file are fine.

### GitHub pull requests

Through your `gh` login (spruce stores no token); nothing else in spruce needs GitHub.

| Command | What it does |
|---|---|
| `spruce pr adopt N [--remote R] [--name NAME]` | PR N becomes task `pr-N` (its head fetched, adopted and published like `branch adopt`), its discussion synced. |
| `spruce pr open [TASK] [--remote R] [--title T] [--body B \| --body-file F] [--draft] [--base B]` | Push the task to remote R (default origin), or, when you cannot push there, to your fork (`gh repo fork` once; pushed by URL in the remote's scheme, no remote added; an existing `fork` remote is used), and open a PR; title and body default to the description, the body ends with `made with spruce`. Only code is pushed, never the journal. Later `spruce push` keeps the PR's branch up to date. When the task's remote refuses records, the PR is recorded locally. |
| `spruce pr sync [TASK]` | Keep the PR's discussion in the task's records (`pr.toml` next to `review.toml`, pushed with them): body, comments, reviews, line comments, labels/assignments/review requests, CI checks, commit authors, and attachments (images and files from the texts, up to 10 MiB each and 50 MiB per task; others kept as links). Only what is new. Text is redacted. A GitHub review that requests changes (or approves) is a spruce review comment by `github:@login`. [Threads on lines](#threads-on-lines) go both ways: see below. |
| `spruce pr show [TASK\|COMMIT] [--files DIR]` | The discussion in order, with comment ids and attachments; `--files` writes the attachments into DIR. |
| `spruce pr reply [TASK] [--to ID] --body TEXT` | Comment on the PR, or reply to comment ID (in its thread for a line comment); then sync. |
| `spruce pr attach COMMIT N\|URL` | Keep a PR's discussion for a commit landed before or outside `spruce pr` (in the task that landed it, else a new merged task `pr-N`). |
| `spruce pr list` | Open tasks with a PR and its state as last synced. |

**Threads on lines and the PR.** `spruce pr sync` (and `pr reply`, which syncs) brings threads of the PR into the task's
review, with their lines, side, replies, authors (`github:@login`) and resolution, and then sends the task's own: threads,
replies, and what was resolved or reopened, through your `gh`. This is the only thing of a review that is ever sent; general
comments, verdicts and everything of a task without a PR stay in spruce. A sent message names its author and says whether it
requests a fix, is redacted like the journal, and ends with an invisible mark (`<!-- spruce:<id> -->`). By that mark a sync
finds a message whose answer from GitHub got lost, instead of sending it twice. Who comments on GitHub cannot request a
fix there: a GitHub review that requests changes blocks as before. GitHub takes only lines that its diff shows: a thread it
refuses stays in spruce with the reason (`not sent` in the output, `unsent` in the JSON) and is tried again when the PR's head
changes; after other errors, at the next sync.

`spruce merge` of a task with a PR syncs it once more (not offline; a GitHub that cannot be reached does not stop
the landing; `merge --stack` does not sync: run `spruce pr sync` first) and adds `PR: owner/name#N` and one `Co-authored-by` per author of the PR's commits. `spruce why`,
`log` and `search --type pr` show PRs too. `SPRUCE_GH` names another `gh` program.

### Reading files without a clone

For an agent that needs one file of another repository, or of a branch it does not have.

| Command | What it does |
|---|---|
| `spruce ls [--remote URL\|NAME] [-r] [REV] [PATH]` | Entries of a directory at a revision (default: the root of main): mode, type, size, path; a file's own entry when PATH is a file; `-r` lists every file below. One argument `REV:PATH` works too. |
| `spruce cat [--remote URL\|NAME] REV:PATH` | A file's bytes on stdout, as they are (binary-safe); `PATH` alone reads main. With `--json`: the text, or base64 for a binary file. |

REV is `main`, a task branch by name, a mark (`marks/prod`), a tag, `HEAD` or a commit id. Without `--remote` they
read this repository as it is (no fetch): main as spruce sees it, a task branch as you have it, else as published.
`--remote` takes any git URL, a local path, or the name of a remote of this repository (`origin`), and works outside
any repository. The remote is read through a cache: a bare partial clone (`--filter=blob:none`) per URL under
`~/Library/Caches/spruce/remote/` on macOS, `$XDG_CACHE_HOME/spruce/remote/` (or `~/.cache/spruce/remote/`)
elsewhere, `$SPRUCE_CACHE_DIR/remote/` when that is set. Each call asks the remote for its refs, fetches just the ref
it needs when the cache lacks that commit (commits and trees only), and fetches the files it reads on demand (`ls`
fetches the files it lists, for their sizes); a commit given by its full id that the cache already has is read
offline. Concurrent calls wait on a lock file next to the cache. Errors: an unknown ref (`unknown_ref`) or path
(`unknown_path`) exit 2, an unreachable remote exits 6. The server must allow partial fetches
(`uploadpack.allowFilter`, as GitHub and GitLab do) for blobs to come on demand; otherwise the fetched ref comes
with its files. The cache can be deleted at any time.

### History and the agent journal

| Command | What it does |
|---|---|
| `spruce op log [-n N]` / `spruce op show N` | The operation log of this clone: every spruce operation that moved refs (start, commit, push, pull, finish, merge, close, reopen, review, adopt, …), with each ref's commit before and after. Kept in `refs/spruce/oplog`, never pushed. The viewer shows it at `/ops`. |
| `spruce op undo [N] [--force]` | Put back every ref operation N moved (default: the newest one not undone yet). A landing on the remote's main is refused (exit 9) when `merge.required_approvals` is above 0, `merge.required_checks` names any, or it changed files with [owners](#path-owners-spruceowners): `spruce revert` it. Refused (exit 5) when one of them moved since; `--force` puts local refs back anyway. A branch checked out in a worktree moves with it (`git reset --keep`; the worktree must be clean). Main on the remote is never rewound: undoing a merge lands a revert as its own task (`undo-op-N`) and reopens the branch, so `spruce verify` stays clean; with a local main, main is simply moved back. An undo is an operation too: undo it to redo. |
| `spruce log [-n N]` | Commits on main, newest first (default 20): the task branch each lands, and who landed it (`Spruce-Merged-By`, else the committer). |
| `spruce verify` | Check main since the first spruce landing: every commit is a spruce landing (trailers) whose branch metadata says merged as that commit, landed by a person or an external agent from `.spruce/people.toml` on main (else `<git dir>/spruce/people.toml`), or by an agent through [`spruce merge --agent`](#landings-by-agents) when main right before it allowed that; other landings by agents, landings by unknown identities and by external agents that act for no listed person are violations, so are landings that lack the [signature](#signed-landings) of a lander with a `signing_key`, and so are changes of protected files without their [owners](#path-owners-spruceowners). Also checks every mark: a `move` to a commit that does not descend from the previous target (`move_not_forward`), a `rollback` that does not go back (`rollback_not_back`), another event that changed the target (`silent_move`), `refs/marks/<m>` not equal to the target in `mark.toml` (`ref_mismatch`, `ref_missing`: moved with plain git), a target not on main (`target_off_main`), and `refs/marks/<m>` without metadata (`no_meta`). Violations of landings accepted in [`.spruce/verify.toml`](#accepted-exceptions-spruceverifytoml) on main are reported (`ok~`) but not counted. Each landing is judged by the policy [as it was right before it](#how-the-policy-changes). Exit 1 on violations (the JSON lists every landing with its lander's role and signature, and every mark), 2 when the policy is malformed, 8 when main's history or policy is not here whole. Run it in CI: [docs/ci.md](docs/ci.md). |
| `spruce why PATH:LINE [--rev REV]` | Which task, agent step and prompt produced a line (also `spruce why PATH --line N`). |
| `spruce why PATH [--rev REV]` | Every task (and its prompts) behind a file. |
| `spruce explain PATH` | The [path class](#path-classes) of PATH (relative to the current directory; a trailing `/` names a folder that is not there): `cache`, `local`, `hidden` or `source`, the rule that decided it (on PATH or on one of its folders) and where the rule comes from (`.spruce/config.toml` and its line, the personal config, an old key, built-in); whether git tracks or ignores it, whether a new worktree gets it and whether snapshots keep it. A rule that does not parse is an error (`bad_path_rule`). |
| `spruce journal [-n N] [--session ID]` | Steps of the latest session of this branch (same as `spruce journal list`). |
| `spruce journal list [-n N] [--session ID]` | Steps of a session. |
| `spruce journal sessions [--journal-source ID]` | All recorded sessions with their branch and first prompt; of every source, or of one. |
| `spruce journal sources` | The places journals are kept (`journal.mode`): which one takes new sessions, what is not sent yet and why. A session of one of them is `--session <source>:<id>`, or `--session <id> --journal-source <source>`, in every command that takes a session. |
| `spruce journal show N [--session ID]` | One step in full. |
| `spruce journal diff N [--session ID] [--stat]` | What step N changed in the working tree. |
| `spruce journal resync [--session ID \| --all] [--transcript FILE]` | Add the steps the journal lacks from the agent's own history and recount token usage: Claude Code, Codex, Antigravity and Pi. The format is recognized by the file's content. `--transcript` names the file when the journal does not know it or it was moved. A history that is gone, of another session or in a format spruce does not read is explained (with `--all` for each session it skips) and changes nothing. Restored steps have no snapshot. |
| `spruce journal prune [--older-than 30d] [--dry-run] [--remote] [--journal-source ID]` | Remove journals of finished work (every branch merged or closed, idle longer than the limit); `--remote` also deletes them on the remote. Sessions marked kept (`journal record --keep`) are never removed. When a file of a pruned journal cannot be deleted (`local`, `remote`), it fails with `prune_incomplete` and names what is left; the next prune finishes the work. |
| `spruce journal export --session ID... \| --prefix TEXT [--have FILE\|-] [--journal-source ID]` | Write sessions as one stream to stdout, whatever source they are in; `--have`: only what the receiver lacks. See [Bringing journals to another computer](#bringing-journals-to-another-computer). |
| `spruce journal have --session ID... \| --prefix TEXT [--journal-source ID]` | Write what this clone has, for `export --have` in the other one: the last step of each of these sessions, and the ids of the contents of the whole store. |
| `spruce journal import [--journal-source ID]` | Store the sessions of a stream from stdin. |
| `spruce journal stats` | Number of sessions and events, and the size of journal objects. |
| `spruce search WORDS... ["a phrase"] [--type prompt\|message\|tool\|pr\|all] [--branch B] [--session ID] [-n N] [--deep]` | Full-text search of the journal and of PR discussions kept by `spruce pr sync` (case-insensitive, any language), newest first; `--deep` searches tool outputs too. |
| `spruce usage [--branch B] [--session ID] [--since 7d]` | Tokens and estimated cost of agent work by model, branch and session. `?` is unknown: the agent does not report it. A cost without a price is `unpriced`. `+` after a number: at least that much, a part is unknown. `0` was measured. |
| `spruce journal record --type T [--session ID] [--agent NAME] [--summary S] [--data JSON\|-] [--no-snapshot] [--keep]` | Record an event — for agents without built-in hooks. `--keep` marks the session kept: `journal prune` never deletes it, and every later step carries the mark (for programs whose journal is their history, not a trace of finished work). |
| `spruce journal record [--session ID] STEP\|-` | Record one step given as JSON (a file, or `-` for stdin): `{"session", "kind", "summary", "agent", "data": {…}, "worktree", "exclude": [...], "tree", "branch", "time", "keep"}`. `tree` or `worktree`, not both: `worktree` (relative to the current directory) is snapshotted without the `exclude` paths; `tree` (a tree, a commit or a ref such as `refs/cm/history/t/3`) is the snapshot itself, the worktree is not read, the branch is only `branch` (else none), and a commit's first parent is the snapshot's parent; an unknown tree is `unknown_tree` (exit 2). Without either no snapshot is taken. Several writers may record into one session at once. |

### What is recorded of each agent

Claude Code is the reference: prompts, every reply, tool calls with their results and edits, subagents, tokens and
cost, from its hooks and its transcript together. The other agents, as of 2026-12-23:

| | Codex CLI | Antigravity CLI | Pi | Cursor |
|---|---|---|---|---|
| Tested version | 0.171.0 | 1.6.2 | 1.5.0, also 0.87.1 and 0.79.3 | none, documentation only |
| Project | `.codex/hooks.json` | `.agents/hooks.json` | `.pi/extensions/spruce.ts` | `.cursor/hooks.json` |
| `--global` | `$CODEX_HOME/hooks.json` (`~/.codex`) | `~/.gemini/config/hooks.json` | `~/.pi/agent/extensions/spruce.ts` (`$PI_CODING_AGENT_DIR`) | `~/.cursor/hooks.json` |
| Activation | trust the project, then approve the hooks once in `/hooks` | a new session; `/hooks` lists them | `/reload` or a new session; a project's extension also needs the project trusted (`--approve` without a terminal) | nothing to do: Cursor reloads the file by itself |
| Prompts | yes | yes | yes | unverified |
| Intermediate replies | yes, from the history | yes, from the history | yes | unverified |
| Final replies | yes | yes | yes | unverified |
| Tools and edits | yes; an edit through a shell `apply_patch` comes from the history, without a snapshot of its own | yes | yes | unverified |
| End of turn | yes | yes | yes | unverified |
| Subagents | unverified | unverified: written to the journal of the conversation that started them | unsupported: Pi has none of its own | unverified |
| Native history | yes: `sessions/**/rollout-*.jsonl` | yes: `transcript.jsonl`, `transcript_full.jsonl` | yes: the session file, not with `--no-session` | unsupported: its format is not documented |
| Resync | yes | yes | yes | unsupported |
| Tokens | yes | yes | yes, when the provider reports them | unsupported: its hooks carry none |
| Cache write tokens | yes | unsupported: not reported, shown as unknown | yes | unsupported |
| Cost | yes | yes | yes, for the models in the price table | unsupported |

- **yes**: done by the tested version against a local mock of its model's API, and repeated by the test
  `agent_parity` from recorded hooks and histories. No live model was asked.
- **unverified**: written from the agent's documentation and tested only with made-up payloads; nobody has seen the
  agent itself do it.
- **unsupported**: the agent does not offer it, or not in a documented form. spruce says so and guesses nothing.

A step that both a hook and the history tell is recorded once, by the agent's own ids and, where it has none, by the
order of equal steps; the same words said twice stay two steps. A step whose hook did not run is added at the next one,
at its place in the conversation, without a snapshot. An agent's history format can change with any release: a line
spruce does not know is left out. Prices: [OpenAI](https://developers.openai.com/api/docs/pricing) and
[Google](https://ai.google.dev/gemini-api/docs/pricing), read on 2026-12-23; `[pricing."<model>"]` in the
configuration overrides them and adds others. Gemini CLI's hooks are recorded as before, with the last reply of each
turn and without tokens.

### Marks (deploy pointers)

A mark's events are commits of `refs/spruce/marks/<name>` (message `create <sha>`, `move <old>..<new>`,
`rollback <old>..<new>[: reason]`, `pause[: reason]`, `resume`, `log: <text>`, `check: pass|fail <sha>`); each change
pushes it together with
`refs/marks/<name>` in one compare-and-swap push. COMMIT is any revision; `main`, `main~2` mean main where it lives.

| Command | What it does |
|---|---|
| `spruce mark list` | Every mark: its target, the target's title, how many commits of `main` it is behind, paused. Also plain `spruce mark` and `spruce marks`. |
| `spruce mark show NAME` | One mark and its events, newest first: time, who, event, the target at that event. |
| `spruce mark create NAME [--at COMMIT] [--paths P...]` | Create a mark at COMMIT (default: the head of `main`), which must be on `main` (`not_on_main`, exit 2). `--paths`: what the mark cares about (relative to the current directory; `mark follow` runs only when `main` changed one of them). The name must be one valid ref name component (`bad_mark_name`); an existing one is refused (`mark_exists`, exit 2). |
| `spruce mark move NAME [COMMIT]` | Move the mark forward to COMMIT (default: the head of `main`). Its target must be an ancestor of COMMIT (`not_forward`, exit 5: use `rollback`), COMMIT must be on `main`; the same commit is a no-op (`changed: false`). Refused while the mark is paused (`mark_paused`, exit 5). |
| `spruce mark rollback NAME COMMIT [--reason R]` | Move the mark back to COMMIT, a strict ancestor of its target on `main` (`not_backward`, exit 5). Allowed while paused. |
| `spruce mark pause NAME [--reason R]` | Keep the mark from moving forward until it is resumed. |
| `spruce mark resume NAME` | Let it move again. |
| `spruce mark log NAME TEXT...` | Add an entry to the mark's log at its current target ("deployed to eu-1", "smoke tests passed"). |
| `spruce mark delete NAME` | Delete the mark: both refs, in one compare-and-swap push (`spruce op undo` brings it back). |
| `spruce mark follow NAME --run CMD [--check CMD] [--interval SECS] [--once]` | Move the mark along `main` by itself (a local runner; run it under a supervisor or from cron with `--once`). Every `--interval` seconds (default 30) it fetches and takes the head of `main` as the candidate. A paused mark waits. When the mark has `--paths` and `main` changed none of them since its target, the mark moves to the candidate without running anything (what it deploys is unchanged). Otherwise `--check` runs: a failure is recorded in the mark's history as `check: fail <sha>` and the mark stays; that commit is not checked again until `main` moves (or the mark is paused and resumed). A pass is recorded as `check: pass <sha>`, the mark moves, and `--run` (the deploy) runs. A failed deploy pauses the mark and rolls it back to where it was, the reason (`run failed (exit N) at <sha>`) in both events. |
| `spruce mark watch NAME [--timeout SECS] [--interval SECS] [--from COMMIT]` | Block until the mark's target or paused state changes, polling with a fetch every `--interval` seconds (default 5), then print the mark. `--from COMMIT`: wait for a target other than COMMIT, so a move that happened before the watch began counts. Exit 3 (`timeout`) after `--timeout` seconds: retry. |

`--check` and `--run` are shell commands (`sh -c`) run in the root of the working tree `mark follow` was started
in, whatever is checked out there: the candidate is in the environment, and a command that needs its files checks it
out itself (`git worktree add`, `git archive "$SPRUCE_COMMIT"`). Environment: `SPRUCE_MARK`, `SPRUCE_COMMIT` (the
candidate), `SPRUCE_PREVIOUS` (the mark's target before), `SPRUCE_MARK_PATHS` (the mark's paths, one per line),
`SPRUCE_EVENT` (`check` or `run`). Their output is streamed as it comes; a line `::step NAME` in it becomes a log entry
of the mark (`step: NAME (run <sha>)`). With `--json`, stdout carries one JSON line per event and the commands' output
goes to stderr. `--once` runs one iteration and says what happened in its exit code: 0 the mark moved (`deployed`,
`moved`) or is at `main` (`up_to_date`); 1 the check failed (`check_failed`, also when the head of `main` failed its
check before: `recorded_before`); 5 the mark is paused (`mark_paused`) or the deploy failed and the mark was rolled back
and paused (`run_failed`).

Every command but `list`, `show`, `follow` and `watch` is recorded in the operation log (the changes `follow` makes
are in the mark's history). An unknown mark is `unknown_mark` (exit 2), an
unknown COMMIT `unknown_commit` (exit 2). A write that loses the race to other writers of the same mark fetches and
tries again (pauses from 25 ms up to 1 s) for up to 30 s; a mark that keeps changing on the remote all that time is
`busy` (exit 3), with the mark and the time spent in its data.

### Worktrees and agents

| Command | What it does |
|---|---|
| `spruce agent run TASK... [--name N] [--prompt-file F] [--path DIR... \| --full] [--detach \| --no-launch] [-- AGENT-ARGS]` | Start a branch in a new worktree and launch the agent (`agent.command`) there with the task. `--detach` runs `agent.headless` in the background with output to `<worktree git dir>/spruce/agent.log`; `--no-launch` only creates the worktree; `--prompt-file` gives the agent a longer brief while TASK names the branch. The worktree checks out the sparse paths of this one; `--path` / `--full` as in `spruce start`. |
| `spruce worktree list` | Worktrees with branch, status and uncommitted changes (also plain `spruce worktree`). |
| `spruce worktree add SUMMARY... [--name N] [--dir DIR] [--path DIR... \| --full]` | Same as `spruce start --worktree`. |
| `spruce sparse list` | The directories this worktree checks out, `not sparse` when it has every file (also plain `spruce sparse`). |
| `spruce sparse set DIR...` / `spruce sparse add DIR...` | Check out only these directories (relative to the root), or these too. `set` is refused (exit 4, `dirty_outside`) when uncommitted changes, untracked files included, would be left outside the new paths. A file is refused (`not_a_directory`); a directory the tree does not have yet is allowed (`missing` in `--json`). |
| `spruce sparse disable` | Check out every file again. |
| `spruce worktree remove [BRANCH\|PATH] [--force] [--if-touched TIME] [--if-head SHA]` | Remove a worktree, keeping the branch; refuses with uncommitted or unpushed work unless `--force`. `--if-touched` refuses (exit 4, `touched`) when a file outside the cache paths changed after TIME (RFC 3339 or unix seconds); `--if-head` refuses (exit 4, `head_moved`) when its HEAD is not SHA. Both hold with `--force`: a tool that looked at a worktree does not remove it under a live agent. |
| `spruce worktree prune [--dry-run]` | Remove now the worktrees spruce made for merged or closed tasks, by the rules of `worktree.prune_after` but without the age; `--dry-run` lists what would go (and when it would go by itself) and why each other worktree stays (`kept[].kind`: `not_spruce`, `current`, `locked`, `open`, `no_task`, `fresh`, `dirty`, `unsaved`, `touched`, `missing`, `running`). A `spruce run` worktree is kept while its `spruce run` lives (`running`) and removed, at any age and by `--auto` too, once that process is gone. |
| `spruce run [--rev REV] [--take REV:PATH]... [--keep] [--check NAME [--task TASK]] -- CMD [ARGS...]` | Run CMD in a throwaway worktree detached at REV (default `HEAD`: committed work only, the dirty tree is not there), next to the others with a `run-` name. Each `--take` checks PATH (a file or a folder, from the root) out from another REV (a commit, a task, `main`); what REV lacks under PATH is removed. The worktree is prepared like a new task worktree (build caches cloned, language rules), CMD runs in the directory that matches the current one with the terminal passed through, and the worktree is removed when CMD ends, also on Ctrl-C or SIGTERM (spruce sends the signal on to CMD and waits for it). The exit code is CMD's (128 + N when signal N ended it, 127 when it cannot start). `--keep` leaves the worktree and prints its path. `--json` prints one line after CMD's output: `rev` (the commit), `rev_name`, `takes`, `dir`, `exit`, `seconds`, `kept`, `command`. The journal gets one `run` event (session `SPRUCE_SESSION`, else the current task's, else `spruce-run`). `--check NAME` records the exit as the result of a check of that commit, for TASK (default: the task REV names, else the current one); not with `--take`. Example: `spruce run --rev main --take HEAD:tests/regress_test.rs -- cargo test regress`. |
| `spruce check record NAME --outcome success\|failure [--task TASK] [--commit REV] [--completed-at TIME] [--link URL] [--output TEXT \| --output-file FILE]` | Record the result of a check that ran elsewhere, for the current task and `HEAD` unless told otherwise. The last result of a name at a commit counts; `status`, `branch list`, `branch show` and the viewer show what counts, what is missing or stale, and the history. The output stays in this clone. See [docs/ci.md](docs/ci.md#results-of-checks). |
| `spruce worktree prepare [PATH] [--rule R]...` | Make a worktree ready to build and test again by its language's rule (see below); `--rule` (uv, pip, node, bundler, go, cargo) replaces the configured or detected ones. Never fails: each step reports what it did. |
| `spruce agent hook <claude\|codex\|antigravity\|pi\|cursor\|gemini>` | Hook entry point (reads the agent's hook JSON on stdin); installed by `spruce agent install`. |

## Configuration

`spruce init` writes `.spruce/config.toml` when it seeds a new repository (create it yourself otherwise); it is committed with the code so the whole team (and every agent) shares it.
Personal overrides go to `<git common dir>/spruce/config.toml` — usually `.git/spruce/config.toml` of the main
worktree; it is shared by all worktrees and never committed. Keys missing from both files take the defaults below;
the personal file is merged over the repository one key by key.

```toml
safe = false                # refuse secrets, unknown binary files and oversized files: see "Safe mode"
main = "remote"             # remote: main lives only on the remote, merges push it | local: main is a local branch
records = "remote"          # tasks, reviews, marks, locks: remote: shared through the remote | local: only in this clone

[checkpoint]
message = ""                # message of checkpoint commits; empty = no message, like Oak

[journal]
enabled = true              # record every agent step
mode = "normal"             # normal: refs/spruce/journal/<session> here | local: files in .git/spruce | remote: a git
                            # database of its own, exchanged with the private repository `remote` names
# push = "all"              # all | metadata (which steps, when; no text, no names) | none. Not set: all for a private
                            # repository on github.com, metadata for any other: see "Public repositories"
fetch = "all"               # all | none: fetch teammates' journals on every fetch and clone
snapshots = true            # snapshot the working tree after each step (enables `spruce restore --step N`)
snapshot_ignore = [...]     # folders never snapshotted unless committed: __pycache__, .venv, node_modules, target, ...
record_messages = true      # agent text replies
record_thinking = false     # agent reasoning blocks
record_tool_output = true   # tool results (truncated to max_output_bytes)
max_output_bytes = 16384
redact = true               # mask things that look like secrets
redact_patterns = []        # extra regexes to mask; a (?P<secret>...) group masks only that part
attach_transcript = true    # store the full session transcript at session end
auto_start = true           # start a branch when an agent changes files outside of a branch
checkpoint_on_stop = true   # checkpoint and push at the end of every agent turn
warn_conflicts = true       # tell an agent right after an edit that would conflict with another open task

[worktree]
dir = "../{repo}-{branch}"  # where new worktrees go, relative to the main worktree
rules = []                  # uv, pip, node, bundler, go, cargo; [] = detect from the files in the tree
prepare = ""                # a command run in every new worktree after the rules
copy = []                   # more ignored folders cloned copy-on-write from the main worktree
fsmonitor = "auto"          # git's file-system monitor and untracked cache: auto (20000+ tracked files) | true | false
auto_pull = true            # after `spruce merge` and at the end of every agent turn, merge a new main into task worktrees when clean

[git]
timeout_secs = 20           # deadline for git commands that may wait on the fsmonitor daemon; 0 = none
fetch_fresh_secs = 5        # commands that only show things do not fetch again this soon after a fetch; 0 = always fetch

[merge]
structural = "builtin"      # source files: merge by declarations where a line merge conflicts | mergiraf | off
required_approvals = 0      # reviewers who must approve the commit that lands; a personal config can only raise it
required_checks = []        # checks whose last result at that commit must be a success; a personal config can only add some
agent = true                # agents registered in .spruce/people.toml (role = "agent", on_behalf_of a person there) may land

[paths]
rules = []                  # "<class> <pattern>", first match wins, before the built-in rules: cache | local | hidden | source

[locks]
required = []               # paths a branch must `spruce lock` before changing them, e.g. ["*.png", "assets/**"]

[agent]
command = ["claude"]        # what `spruce agent run` launches in the new worktree; the task is appended
headless = ["claude", "-p", "--permission-mode", "auto"]  # what `spruce agent run --detach` launches

# `spruce usage` estimates cost from built-in list prices (USD per million tokens). Override or add a model:
# [pricing."claude-opus-5-5"]
# input = 4.0
# output = 20.0
# cache_write = 5.0         # 5-minute cache writes
# cache_write_1h = 8.0      # 1-hour cache writes
# cache_read = 0.2
```

| Key | Default | Meaning |
|---|---|---|
| `safe` | `false` | [Safe mode](#safe-mode). On when either file says `true`, or with `--safe`. `[safe_rules]` and `[[safe_exceptions]]` are described there. |
| `records` | `"remote"` | Where task records (tasks with reviews and `pr.toml`, marks, locks) are kept: `remote` (shared through the project's remote) or `local` (only this clone; code is pushed as before). See [Nothing of spruce leaves my computer](#nothing-of-spruce-leaves-my-computer). |
| `checkpoint.message` | `""` | Message of checkpoint commits. |
| `journal.enabled` | `true` | Record agent steps at all. |
| `journal.mode` | `"normal"` | Where journals are kept: `normal` (this repository's git objects), `local` (ordinary files, never sent) or `remote` (a repository of their own). See [Where journals are kept](#where-journals-are-kept). |
| `journal.remote` | none | With `mode = "remote"`: the journal repository, an absolute path, SSH or HTTPS address. Read from the personal config only. |
| `journal.push` | by who can read the remote | `all`: push journals with the branch; `metadata`: push a copy that says which steps there were and when, with no text and no names; `none`: do not push them (with `mode = "normal"` they still are git objects of this clone). Not set: `all` when the remote is a private repository on github.com, `metadata` when it is public or unknown; with `mode = "remote"`, `all`. See [Public repositories](#public-repositories). |
| `journal.fetch` | `"all"` | `all`: fetch the journals others pushed; `none`: never. |
| `journal.snapshots` | `true` | Working-tree snapshot after each writing step. |
| `journal.record_messages` | `true` | Store agent replies. |
| `journal.record_thinking` | `false` | Store reasoning blocks. |
| `journal.record_tool_output` | `true` | Store tool results. |
| `journal.max_output_bytes` | `16384` | Truncate tool output to this size. |
| `journal.redact` | `true` | Mask tokens, keys, private key blocks, JWTs and password assignments in events and transcripts. |
| `journal.redact_patterns` | `[]` | Extra regexes to mask; a `(?P<secret>...)` group masks only that part. |
| `journal.attach_transcript` | `true` | Attach the full transcript when the session ends. |
| `journal.auto_start` | `true` | Start a task branch when an agent changes files outside of one. |
| `journal.checkpoint_on_stop` | `true` | Checkpoint and push at the end of every agent turn. |
| `journal.warn_conflicts` | `true` | Right after an agent edits a file, tell it when another open task's version of that file would conflict with its own. |
| `worktree.dir` | `"../{repo}-{branch}"` | Worktree location template (`{repo}` = main worktree directory name, `{branch}` with `/` → `~`, which no branch name can contain: `cm/t1` → `cm~t1`). |
| `worktree.copy` | `["target", "node_modules"]` | Ignored directories cloned copy-on-write into new worktrees. Tracked paths are never copied. Old: read as the path rules `cache /<name>`, after `paths.rules`. |
| `paths.rules` | `[]` | [Path classes](#path-classes): `"<class> <pattern>"` rules, the first match wins, before the old keys and the built-in rules. A class is `cache`, `local`, `hidden` or `source`; a pattern a `.gitignore` glob or `secret`. |
| `worktree.fsmonitor` | `"auto"` | Enable git's built-in `core.fsmonitor` (macOS, Windows) and `core.untrackedCache` in new worktrees unless already set: `auto` only for repositories with 20 000 tracked files or more (the index entry count), `true` always, `false` never. Removing a worktree (`worktree remove`, `worktree prune`) stops its daemon. |
| `git.timeout_secs` | `20` | A git command that may wait on the fsmonitor daemon (`status`, `diff`, `ls-files`, `add`, `commit`, `checkout`, `switch`, `merge`, `reset`, `stash`, `worktree`, ...) and runs longer while `core.fsmonitor` is on is taken for a stuck daemon: spruce kills it, stops the daemon (`git fsmonitor--daemon stop`, then SIGTERM on macOS when it still holds its socket), and runs the command again with `-c core.fsmonitor=false` when that is safe (reads always; `add`/`commit` when the index and HEAD did not change; others only when they left no trace, else the error `git_timeout`), with a warning on stderr. Network commands (`fetch`, `push`, `pull`, `clone`, `ls-remote`) always run without fsmonitor and have no deadline. `0`: no deadline. |
| `git.fetch_fresh_secs` | `5` | Commands that only show what is on the remote (`status`, `log`, `branch list`, `branch show`, `review`, `locks`, `mark list`, ...) do not fetch again within this many seconds of the last good fetch; `fetched_secs_ago` in their `--json` says how old it is. `pull`, `merge` (also `--dry-run`), `finish`, `verify`, `branch wait` and everything that changes something always fetch. `0`: always fetch. |
| `worktree.auto_pull` | `true` | After `spruce merge`, merge the new `main` into clean worktrees of other open branches when it merges cleanly (never leaves a conflict), and push them if they were in sync with the remote. A worktree busy at that moment gets it at the end of its agent's turn, between the turn's checkpoint and its push (with `journal.checkpoint_on_stop`); the agent's next prompt is told what came in, or, when main would conflict, where (once per state of `main`). |
| `worktree.prune_after` | `"24h"` | Remove a worktree spruce made this long after its task was merged or closed (a duration: `30m`, `24h`, `7d`), when it is clean, holds no commit that is neither on a remote nor in the task, and no file outside the paths of class `cache` or `hidden` (see [Path classes](#path-classes): `target/`, `node_modules/`, `worktree.copy`, ...) changed after the task ended. Looked for at most once an hour by `status`, `start`, `commit` and `serve`, in the background. `"0"`: never. |
| `merge.structural` | `"builtin"` | How `spruce merge-driver code` merges source files a line merge cannot: `builtin` (by declarations), `mergiraf` (the external tool, when installed; else builtin), `off` (line merge only). |
| `merge.required_approvals` | `0` | How many different reviewers must approve the very commit a landing takes ([merge policy](#merge-policy)). A whole number, 0 or more, else `bad_merge_policy` (exit 2). The highest of the project's, `main`'s and the personal config counts. |
| `merge.required_checks` | `[]` | Names of the checks whose last recorded result at the very commit a landing takes must be a success ([docs/ci.md](docs/ci.md#required-checks)). A list of names, else `bad_merge_policy` (exit 2). Those of the project's, `main`'s and the personal config add up. |
| `merge.agent` | not set | `true`: agents registered in `.spruce/people.toml` [may land](#landings-by-agents) with `spruce merge --agent`. `false` or not set: people land. `spruce init` writes `true` into the config of a new project. Only the config on `main` can allow it; a personal `false` forbids it in this clone. Neither `true` nor `false`: `bad_merge_policy` (exit 2). |
| `locks.required` | `[]` | Gitignore-like globs of paths a branch must hold a lock on (`spruce lock`) to checkpoint, finish or merge a change to them. |
| `agent.command` | `["claude"]` | Command `spruce agent run` launches; extra args after `--` and then the task are appended. |
| `agent.headless` | `["claude", "-p", "--permission-mode", "auto"]` | Command for `spruce agent run --detach`. |
| `pricing."<model>"` | built in | Per-million-token prices (`input`, `output`, `cache_write`, `cache_write_1h`, `cache_read`) used by `spruce usage`; costs are estimates, tokens are exact. |

Example personal override — do not push journals and use another agent for background runs:

<!-- journal-example: normal, not pushed -->
```toml
# .git/spruce/config.toml
[journal]
push = "none"

[agent]
headless = ["my-agent", "--yes"]
```

### Where journals are kept

`journal.mode` says where new agent sessions are recorded. Put it in the personal config, `.git/spruce/config.toml`:
it wins over `.spruce/config.toml` and is shared by all worktrees of the clone.

| `mode` | Kept in | Sent to |
|---|---|---|
| `normal` (default) | `refs/spruce/journal/*`, git objects of this repository | the project's remote, as `journal.push` says |
| `local` | ordinary files in `.git/spruce/journal-local/` | nowhere, whatever `journal.push` says |
| `remote` | a git database of its own in `.git/spruce/journal-remotes/` | the journal repository, as `journal.push` says; never the project's remote |

Only on this machine:

<!-- journal-example: local files -->
```toml
# .git/spruce/config.toml
[journal]
mode = "local"
```

In a private repository of yours:

<!-- journal-example: a private repository over ssh -->
```toml
# .git/spruce/config.toml
[journal]
mode = "remote"
remote = "git@github.com:you/private-journal.git"
push = "all"                # all | metadata | none: what goes to the journal repository
fetch = "all"               # all | none: bring what your other clones sent there
```

or over HTTPS, where git asks its credential helper (for GitHub: `gh auth setup-git`, once):

<!-- journal-example: a private repository over https -->
```toml
[journal]
mode = "remote"
remote = "https://github.com/you/private-journal.git"
```

**Setting up a private GitHub repository.** spruce makes no repository, asks for no token and stores none.

1. Create an empty **private** repository yourself (GitHub: New repository → Private, no README).
2. Look at who can read it: *Settings → Collaborators*, and for an organization its owners, base permissions and
   teams. Everybody there reads every prompt, tool output and uncommitted file of the sessions you push.
3. Check that git gets in without a question: `git ls-remote git@github.com:you/private-journal.git`.
4. Write the config above, then `spruce journal sources`: the active source is `remote-<hash>` with your address.
5. Do the same in each clone that should share the journals. A teammate who has no access keeps working: the code is
   pushed as ever, and spruce warns that the journals were not.

The address is an absolute path, `git@host:path`, `ssh://` or `https://` without credentials in it. It counts only in
the personal config: whoever can change the project's files must not choose where your journals go. spruce refuses the
project's own repository under any name (another spelling, ssh for https, a symlink, an ssh host alias) and an address
that git's `url.<base>.insteadOf` leads to another repository. git runs outside the project for these exchanges:
`core.sshCommand` and credential helpers in the project's `.git/config` do not apply there; set them in your global
git config, or use `GIT_SSH_COMMAND`.

**When something is wrong, nothing is recorded elsewhere.** With an unknown mode, or `remote` without a valid address,
new steps are refused with an explanation (hooks write it to `.git/spruce/hook.log` and tell the agent once); spruce
never falls back to the project's repository. Code and tasks work as before.

**Offline.** Recording never needs the network. What could not be sent stays, with a warning, and goes with the next
exchange (`spruce push`, the end of an agent's turn):

```sh
spruce journal sources      # "1 session(s) with steps not sent yet", and why the last exchange failed
spruce push                 # sends them once the journal repository answers
```

Journals are only ever fast-forwarded: when two clones added different steps to one session, the second push is
refused, not forced, and both keep what they have.

**When the disk is full.** An agent goes on when its step cannot be written. The step waits in a private queue next to the
journals of its source (`.git/spruce/journal-spool/`, or `spool/` inside the folder of a `local` or `remote` source), and
the next successful spruce command (any but `spruce doctor`, which only looks) writes it as it was: its time, its
contents, its snapshot. The queue is checked and masked like the journal itself, never sent, and pruned with its session. A step that not even the queue
takes is lost, and says so: `spruce journal` and `spruce doctor` count the pending and the skipped steps of each source,
and `spruce journal` lists when, in which session, what kind and why, never what was in it.

**Changing the mode.** New sessions go to the new place. Old ones stay where they are, readable and restorable; nothing
is moved, copied or sent again, and only the active source is exchanged. A session that began in another source is not
continued: start a new agent session. Each place is a *source* with a stable id (`normal`, `local`,
`remote-<hash of the address>`):

```sh
spruce journal sources                                   # every source; * takes new sessions
spruce journal sessions --journal-source local           # one source's sessions
spruce journal diff 12 --session local:3f2a9c1e          # a session of one source: <source>:<session>
spruce restore --step 12 --session 3f2a9c1e --journal-source local
spruce journal prune --journal-source local              # another source than the active one, here only
```

The source has to be named only when several have a session of that id (`spruce-run`, the session of `spruce run`
outside a task, is in each). A restore from another source records the tree as it was in a new session of the active
one; the output says which. `spruce journal prune --remote` deletes in the active source's repository only.

**What the modes do and do not promise.**

- `push = "none"` in `normal` mode sends nothing by itself, but the journal is still git objects and refs of the
  clone: a mirror push, a copy of the folder's objects or `git push origin 'refs/*'` takes it along. With `local` and
  `remote`, neither the clone's git objects nor the project's remote ever get events, attachments, transcripts or
  snapshots, and merge commits have no `Spruce-Journal` line. Journal refspecs that spruce had added to
  `remote.<name>.fetch` are removed; yours stay.
- What `normal` mode has already published stays published (`spruce doctor` says what that is). Remove it with
  `spruce journal prune --remote` before the change; forks, clones and the host's caches keep what they have. git history is not rewritten.
- Code and tasks are published as ever: checkpoints of the task branch (every file git does not ignore), its name and
  description. A task an agent starts by itself is named after the first words of the prompt: `auto_start = false`
  stops that.
- Files you restore from a snapshot and then commit are ordinary files of the project from there on.
- Who reads a journal repository is up to its owner and its host; spruce does not check that it is private and does
  not encrypt. `local` files are as safe as the account and the disk they are on; secret-looking strings are masked in
  every mode, but no mask is complete. With [safe mode](#safe-mode) on, a step that has one is refused in every mode.
- A snapshot in a journal repository names the project commit it was taken on (the id, no contents). Snapshots there
  are complete, so in a partial clone recording may fetch files the clone does not have yet.

### Nothing of spruce leaves my computer

A remote that is public or unknown gets metadata only, by default ([Public repositories](#public-repositories)). For one
that should get code and nothing else, set both in the personal config:

```toml
# .git/spruce/config.toml
records = "local"           # tasks, reviews, pr.toml, marks and locks stay in this clone

[journal]
mode = "local"              # prompts, replies and tool output: ordinary files, never sent
```

The two are independent: `records` is about task records, `journal.mode` about journals. (With `records = "local"` the
project's remote gets no journal either, in any mode; a journal repository of your own, `mode = "remote"`, still does.)
Branches and `main` are pushed as before, with the same commit messages and [trailers](#core-concepts) as before: a
landing still names its task, author and who merged it. In `.spruce/config.toml` the settings hold for everyone who
clones the project; the personal file wins.

- **Records do not travel.** Another clone, another computer or a CM Machine does not see the tasks, reviews, marks and
  locks of this one, and `spruce verify` there (also in CI) reports `no_meta` for its landings. Worktrees of one clone
  share them. A lock or a review binds nobody else; `lock`, `locks` and `review` say so, `status` and `doctor` say that
  records are local. Back up `.git` if you need them.
- **What was published stays on the remote** until you delete it there: `git push origin --delete <ref>` for each ref
  `git ls-remote origin 'refs/spruce/*' 'refs/marks/*'` lists (`spruce doctor` sorts them). First set `records = "local"` in every clone and run
  `spruce records` there, so that no fetch of theirs takes the deletions over.
- **Switching back** to `"remote"` publishes nothing by itself. The clone stays local until `spruce records publish`
  has shown you what would go and you repeat it with `--yes` (or take the remote's with `spruce records discard`).
- **A remote that lost its records** (with `records = "remote"`): a fetch that finds all of them, or many at once, gone
  keeps the ones of this clone, says so and leaves records local until you choose. One record deleted elsewhere is
  deleted here too, as always, and records the remote never had do not count. A plain `git fetch --prune` does not touch
  records once a spruce command has run in the clone (it takes out the refspecs that versions up to 0.9.2 wrote).

### Bringing journals to another computer

When no git remote carries the journals (`mode = "local"`, or a journal repository that cannot be reached), a stream
does. Both sides are clones of the project:

```sh
ssh machine 'cd app && spruce journal export --prefix ticket-12-' | spruce journal import
```

A repeated transfer is small when the receiver says first what it has:

```sh
spruce journal have --prefix ticket-12- |
  ssh machine 'cd app && spruce journal export --prefix ticket-12- --have -' | spruce journal import
```

- **Where a session goes**: to the source it comes from (`local` to `local`, `remote-<hash>` to the same one, also when
  this clone has not heard of it), or to the one `--journal-source` names (tell `have` too, then). `import` pushes
  nothing, and nothing of a `local` or `remote` session gets into the project's git objects or refs. A session in
  `normal` is one like any other there: the next `spruce push` sends it as `journal.push` says.
- **What comes**: events, attachments and snapshots with all their files. `spruce journal`, `restore`, `why` and the
  viewer read them as if they had been recorded here. A snapshot the sender cannot read whole (a damaged file, a file of
  a partial clone whose server is away) is left out, and both sides say so.
- **What cannot be sent at all**: a step whose event or attachment cannot be read, or whose attachment has a name with
  `/`, `\` or `:`, ends its session there. The steps before it and the other sessions are sent; `export` names the session
  and the reason (`unreadable` in its JSON), and still ends with 0.
- **What `have` tells**: the last step of the sessions you name, but the content ids of the whole store, whichever session
  they are of (ids only: no contents, no names). In `normal`: of the files of `HEAD`, main and these sessions' last
  steps. Someone with that list can tell whether you have a file they have too.
- **Cut, repeated, different**: a step is stored last, after everything it needs, so a cut stream leaves whole steps;
  the next one goes on from there, and nothing is added twice. A session that has other steps here keeps them and is
  reported as diverged; the others of the stream come in. `diverged` can come with steps added: someone wrote to the
  session while it came in, and nothing was added from there on. A session sent after a list of `have` that is not true
  any more is reported as `gap`; run `have` and `export` again.
- **A stream is data from outside.** Every id is computed again, no name in it can be a path, and contents (1 GiB, a
  million new ones in a step), steps, folders and the whole stream (256 GiB) have limits. With [safe mode](#safe-mode)
  on at the receiver, each step is looked at before any of it is stored; a refusal ends the import, and the steps before
  it stay. It is not signed: take streams only from computers you trust with the session's history.
- A snapshot of a `normal` session names the project commit it was taken on. When `normal` receives it and that commit
  is not here, the session stops before that step (`missing_base`): fetch the project first, or import into `local`. A
  partial clone does the same: `import` asks the project's server for nothing.
- A session of `local` or `remote` imported into `normal` has no diff for its first snapshot.

### Who may land: `.spruce/people.toml`

`spruce verify` reads the file as main has it (a branch's copy, or an edit in the worktree, is a proposal, not policy).
The lander is who the commit says: `Spruce-Merged-By`, else the committer. The entry it is judged as is the one with
that email (any case), else the one with that name:

```toml
[[people]]
name = "Ann"
email = "ann@example.com"           # role = "person" (default): may land

[[people]]
name = "Merge Queue"
email = "queue@example.com"
role = "external_agent"             # a program that lands on Ann's behalf: a merge queue, CI, a build robot
on_behalf_of = "ann@example.com"

[[people]]
name = "Claude"
email = "claude@agents.example"
role = "agent"                      # works on branches; lands only with `spruce merge --agent`, where main allows it
on_behalf_of = "ann@example.com"    # who answers for its landings; without it, it may not land
```

Any other landing by an `agent` is a violation (`agent_landed`). One through `spruce merge --agent` is judged by this file
and `merge.agent`: `agent_landed` when main did not allow agents, `unknown_lander` when no such agent was registered,
`no_sponsor` when nobody listed answered for it or the landing names someone else. Every landing, by whomever, is judged by
the policy [as it was right before it](#how-the-policy-changes), not by the one of now.

When main has no `.spruce/people.toml`, verify reads `<git common dir>/spruce/people.toml` (usually
`.git/spruce/people.toml`, shared by all worktrees, never committed) instead: a repository that keeps spruce's
files out of its tree has its policy there. Main's file always wins when it is there; the local one is then not read.
`people_file` in verify's JSON names the file that was read. The same holds for `verify.toml` below. The local file serves
landings by agents too, but it has no history: verify judges by what it says today (and says so: `judged_by` is `local`),
and in a clone without it (CI, a colleague's) nobody checks who landed. Put the file on main where that matters.
Landings from before main's first `people.toml` are judged by the local file, or by nobody where there is none.
`merge.agent` has no local form: agents land only where main has a `.spruce/config.toml` that says so.

A program that lands a branch itself ends its commit message with `spruce branch trailers NAME --by "<identity>"`
and then runs `spruce branch merged NAME --commit SHA --by "<identity>"` (or calls `trailers()` and
`Repo::branch_merged` in the library). When main has [`.spruce/owners`](#path-owners-spruceowners), it asks
`Repo::merge_blockers` first and adds the trailer `Spruce-Review: <commit of refs/spruce/branches/NAME it asked about>`:
without it verify reports the protected files of the landing.

#### Signed landings

Names and emails in a commit are text that anyone who pushes `main` can write. Give an entry a `signing_key`, and verify
counts a landing as theirs only when the commit on `main` is signed with that key:

<!-- realsign: keys -->
```toml
[[people]]
name = "Ann"
email = "ann@example.com"
signing_key = "SHA256:EUrc0u15bOhmLU+rZZQggRUj8o+LVxjJooNiN33BkQ8"   # an SSH key

[[people]]
name = "Bob"
email = "bob@example.com"
signing_key = "7D454E910DABCD116EAA78EF647DC7CEA10B42E3"             # an OpenPGP key

[[people]]
name = "Eve"
email = "eve@example.com"
signing_key = "revoked"                                              # had a key; may not land until there is a new one

[github]
signing_keys = ["968479A1AFF927E37D1A566BB5690EEEBB952194"]          # what GitHub signs merged pull requests with
```

- **SSH**: `SHA256:` and 43 characters, as `ssh-keygen -l -f key.pub` prints it. The signature brings the public key along:
  there is nothing to install, and no `allowed_signers` file is read.
- **OpenPGP**: the full fingerprint, 40 hex digits (64 for keys of version 5 and 6) without spaces, in any case: the `fpr`
  line of `gpg --list-keys --with-colons`. The main key's stands for its signing subkeys too; a subkey's for itself alone.
  gpg must have the public key: `gpg --import ann.asc`. The key need not be trusted there.
- **`"revoked"`**: no signature counts. Leaving `signing_key` out is something else: then no signature is asked for.
- Anything else (a short key id, an empty text, a key of `[github]`) makes the file malformed: `bad_people`, exit 2.

`ssh-keygen` (OpenSSH 8.2 or later) and `gpg` (GnuPG 2.1 or later) verify; spruce compares the fingerprint they name. No
network, account or git configuration is used. What the landing line and `signature.status` in the JSON say:

| `signature.status` | Violation | Meaning |
|---|---|---|
| `verified` | | Signed with the lander's own key. |
| `missing` | `signature_missing` | A key is required, the commit is not signed. |
| `wrong_key` | `signature_wrong_key` | The signature is valid, by another key: somebody else's, also when they may land too, an old one, or GitHub's. |
| `invalid` | `signature_invalid` | The signature is not of this commit, or damaged. |
| `unavailable` | `signature_unavailable` | It cannot be verified here: gpg lacks the public key, or the program is missing. |
| `revoked` | `signature_revoked` | The lander's key is `"revoked"`. |
| `not_authenticated` | | The lander has no `signing_key`: who landed is what the commit says, and no signature proves it. |

All of these violations end verify with exit code 1; none falls back to the name. The rules above (role, sponsor, agents,
owners, metadata) hold next to it. `spruce merge` itself does not sign its landings: whoever has a `signing_key` lands with
something that does, for example `git commit-tree -S` and `spruce branch merged` (below).

**GitHub.** A pull request merged on GitHub's site is signed by GitHub, not by the person who pressed the button. With
GitHub's key in `[github] signing_keys`, verify says so: `signer` is `github`. That proves that GitHub made the commit, not
who asked for it, so it never stands for a personal key: a lander with a `signing_key` has `signature_wrong_key`. Without
one the landing is admitted or not as before, by the name in it (GitHub's own committer is `GitHub <noreply@github.com>`),
and is `not_authenticated, signed by GitHub`. The name alone, without that key's signature, never says GitHub.

#### How the policy changes

`people.toml`, `verify.toml` and `merge.agent` are one policy. verify walks `main` from its first spruce landing on, in the
order of first parents (dates in commits play no part), and judges each landing by the policy the ones before it left:

- **Where trust begins.** The policy `main` had right below the first spruce landing is trusted as it was (`boundary` in the
  JSON), and nothing older is checked. Without files there, the first landing that brings one is judged without it: look
  at that commit yourself.
- **A change counts from the next landing on, and only when the landing that brings it passes.** No landing can excuse
  itself, with a new key, a removed file or an exception. The change of a landing that did not pass counts for nothing, also
  after `verify.toml` accepted its violations: the last trusted policy stays in force, verify warns `policy_not_trusted`,
  and a landing that passes puts it right by changing the file. Such a landing answers for the whole file as it leaves it.
- What the task's record says (`no_meta`, `meta_not_merged`, `meta_other_commit`) is a violation, but does not decide
  this: anyone who can push may delete a record, and must not be able to undo a revocation with that.

**Replace a key** with a landing signed with the old one; **revoke** one with a landing by somebody else who may land.
The order, with Ann's keys A, B and C, and Bob, who has his own:

<!-- realsign: rotation -->
| Lander | `signing_key` of Ann in this landing | Signed with | `signature.status` |
|---|---|---|---|
| Ann | A | A | `verified` |
| Ann | B | B | `wrong_key` |
| Ann | B | A | `verified` |
| Ann | B | A | `wrong_key` |
| Ann | B | B | `verified` |
| Bob | revoked | Bob | `verified` |
| Ann | revoked | B | `revoked` |
| Ann | C | C | `revoked` |
| Bob | C | Bob | `verified` |
| Ann | C | C | `verified` |

(In the second line Ann signs with the key she is only bringing in; the change is turned down, and the third makes it.)
What a key signed while it was in force stays right after it is replaced or revoked. If a key was stolen, look at the
landings between the theft and the revocation yourself: they are signed with it, and `verified`. Register a second person:
the only one who may land cannot restore their own revoked key. That a key expired or was revoked in gpg's keyring does not
count here; only this file does.

**What it does not prove.**

- The policy is as strong as the weakest entry that may land. Somebody without a `signing_key` is only a name: whoever can
  push `main` can land as them, and change anybody's key that way. Where signatures matter, give every person and
  `external_agent` a key, let only them push `main`, and protect `.spruce/people.toml` with
  [owners](#path-owners-spruceowners).
- verify reports afterwards. It does not stop a push; the hosting does ([Protecting main](#protecting-main)).
- Whoever can rewrite `main` can move the boundary: block force pushes.

**What cannot be read is an error, never a pass**: a file that is malformed on `main` now (`bad_people`, `bad_verify_toml`,
exit 2), a shallow clone whose `main` is cut off (`incomplete_history`, exit 8) and a file or folder of the policy missing in
the clone (`policy_unreadable`, exit 8). verify does not take the local file instead. A malformed version that was
repaired since is the violation `policy_malformed` of the landing that brought it, and was never in force.

### Accepted exceptions: `.spruce/verify.toml`

History on a shared main is not rewritten, so a commit landed around spruce (after the first spruce landing, by
plain git or by a program that wrote no trailers) would fail `spruce verify` forever. List it in
`.spruce/verify.toml`, edited by hand and reviewed like code; verify reads it as main has it, like `people.toml`:

```toml
[[accept]]
commit = "91c392c483f5a2e1c3b9d0e8f7a6b5c4d3e2f1a0"   # the full commit id (short ones are refused)
reason = "landed by CM in jj mode, before spruce mode"
kinds = ["no_trailers"]                            # optional: only these violation kinds (default: all of them)
```

Accepted violations are still listed (`ok~`, `~ kind: ...` and the reason in the human output; `accepted` in the
JSON) but do not count: exit 0 when nothing else is wrong. Signature violations can be accepted like the others, by a later
landing that passes; [the policy the commit changed](#how-the-policy-changes) is not trusted by that. An entry that accepts nothing (its commit is not a
checked commit of main or has no violations, or a kind it lists is not among the commit's violations) is a
warning, not a violation. A malformed file is an error (`bad_verify_toml`, exit 2). Violations of marks cannot be
accepted: most of them are the mark's present state, fixed by moving it with spruce.

Without `.spruce/verify.toml` on main, verify reads `<git common dir>/spruce/verify.toml` (edited by hand there;
`verify_file` in the JSON names the file read). There is no command that writes either file: a reviewed exception
goes to main's file through a branch, or to the local one by hand.

### No spruce files in the tree

A repository can keep every spruce file out of its tree: the personal config (`<git common dir>/spruce/config.toml`)
holds the settings `.spruce/config.toml` would (but `merge.agent = true`: only main can allow landings by agents), `people.toml` and `verify.toml` are read from the same folder when
main has none (above), and the merge drivers work from `<git common dir>/info/attributes`: put there the lines
`spruce merge-driver install` would add to `.gitattributes` and run `spruce merge-driver install --no-attributes`
for the git config. git reads `info/attributes` in every merge in that repository (`spruce merge`, `pull`, `git
merge`); a clone does not get it, so a new clone needs the same two steps. `[journal] push = "none"` in the
personal config keeps the journals from being pushed; `mode = "local"` keeps them out of git altogether
([Where journals are kept](#where-journals-are-kept)).

### Lock files merge without conflicts

Two branches that each add a dependency both change the lock file, and the lock files conflict as text even when
the manifests merge cleanly. With the merge driver set up (`spruce init` does it; `spruce merge-driver install` in an
existing repository), git hands lock files to spruce, which merges the rest of the tree, takes the lock's directory
from the merged result into a temporary directory and has the lock's own tool regenerate it:

| Lock file | Regenerated with |
|---|---|
| `package-lock.json` | `npm install --package-lock-only --ignore-scripts` |
| `pnpm-lock.yaml` | `pnpm install --lockfile-only --ignore-scripts` |
| `uv.lock` | `uv lock` |
| `poetry.lock` | `poetry lock` (`--no-update` with Poetry 1) |
| `Gemfile.lock` | `bundle lock` |
| `Cargo.lock` | `cargo update -w` |
| `go.sum` | the union of both sides' lines, then `go mod tidy` when go is installed and can do it |

It works for `spruce merge`, `spruce pull`, the automatic pull into other worktrees and plain `git merge`. When a
manifest itself conflicts, the tool is missing or fails, or the two sides of the merge are unknown (a rebase or a
cherry-pick), the lock is merged as text and git reports a conflict if that does not merge; git's own message names the
reason. The tools may need the network to resolve new dependencies, as they do when you add them.

### Code merges by declarations

Two agents adding a function each at the end of the same file, or a method each to the same class, or an import
each, conflict as text although nothing clashes. For the languages below the merge driver (`spruce merge-driver code`,
set up with the lock driver) first merges as git would (`git merge-file`); a merge that is clean that way stays as it
is. Where it conflicts, the driver parses the three versions with tree-sitter and merges them by declarations. JSON
(`package.json`, `tsconfig.json`, …) and TOML (`Cargo.toml`, `pyproject.toml`, …) merge key by key: objects and tables
member by member, with JSON's commas put right after keys were added at the end of an object on both sides. A lock file
matched by `*.json` (package-lock.json) still goes to the lock driver.

| Language | Files | Merged by declarations | Cargo feature | Limits |
|---|---|---|---|---|
| JavaScript, JSX | `*.js` `*.mjs` `*.cjs` `*.jsx` | functions, classes and their methods, `const` and `let` declarations, imports | `javascript` | |
| TypeScript, TSX | `*.ts` `*.mts` `*.cts` `*.tsx` | as JavaScript; interfaces, types, enums, namespaces | `typescript` | |
| Python | `*.py` `*.pyi` | functions, classes and their methods, imports | `python` | |
| Rust | `*.rs` | functions, types, impls, traits, modules and their items, `use` | `rust` | |
| Go | `*.go` | functions, methods, types, import blocks | `go` | |
| Lua | `*.lua` | `function M.x`, `M.x = function`, `local function`, `require` locals | `lua` | |
| Ruby | `*.rb` `*.rake` `*.gemspec` | classes, modules and their `def`s, `require` | `ruby` | |
| JSON | `*.json` | objects, key by key | `json` | |
| TOML | `*.toml` | tables, key by key | `toml` | |
| Java | `*.java` | classes, interfaces, enums, records, annotation types, methods, constructors, fields, imports | `java` | strict |
| Kotlin | `*.kt` `*.kts` | functions, extension functions, classes, interfaces, objects, properties, constructors, imports | `kotlin` | strict; statements of a script (`*.kts`) stay in order |
| Swift | `*.swift` | functions, methods, initializers, types, protocols, extensions, properties, imports | `swift` | strict |
| C | `*.c` `*.h` | functions, prototypes, structs, unions, enums, typedefs, macros, includes | `c` | strict; preprocessor and `*.h`: below |
| C++ | `*.cc` `*.cpp` `*.cxx` `*.hpp` `*.hh` `*.hxx` `*.h` | as C; methods, constructors, destructors, classes, namespaces, templates | `cpp` | strict; preprocessor and `*.h`: below |
| C# | `*.cs` | namespaces, types, methods, constructors, properties, fields, `using` directives | `csharp` | strict; preprocessor: below |
| PHP | `*.php` | functions, classes, interfaces, traits, enums, methods, properties, namespaces, `use` declarations | `php` | strict |
| Scala | `*.scala` `*.sbt` | classes, traits, objects, enums, methods, values, types, givens, extensions, imports; bodies in braces or by indentation | `scala` | strict; statements and values keep their order |
| Dart | `*.dart` | classes, mixins, extensions, enums, methods, constructors, getters, setters, operators, fields, functions, typedefs, imports | `dart` | strict |
| Elixir | `*.ex` `*.exs` | modules, protocols, functions and macros by name and number of arguments, tests, `alias`, `import` and `require` | `elixir` | strict; the clauses of one function are one declaration |
| Zig | `*.zig` | functions, constants, variables, structs, enums, unions, their fields and functions, tests | `zig` | strict; fields of packed and extern containers keep their order |
| Bash, shell | `*.sh` `*.bash` | functions; the commands between them stay runs in their order | `bash` | strict |
| Markdown | `*.md` `*.markdown` | sections, from a heading to the next one of the same or a higher rank, and the sections inside them | `markdown` | strict; two new sections at one place are a conflict |
| HCL (Terraform) | `*.tf` `*.tfvars` `*.hcl` | blocks by all their labels, nested blocks, arguments | `hcl` | strict; a module's `source` and `version` are one thing; not `.terraform.lock.hcl` |
| Haskell | `*.hs` | functions with their signatures and equations, data types, classes, instances and their methods, imports | `haskell` | strict; code that needs CPP to parse stays git's |
| R | `*.R` `*.r` | functions, values, `test_that` blocks; other commands stay in their order | `r` | strict |

- added on one side: taken; added on both sides under different names: both kept (ours first, then theirs, after the
  declaration they follow);
- changed on one side: taken; changed on both: classes, impls and modules member by member, anything else as a line
  merge inside that declaration only, its signature line and its body each on their own (a changed signature next to
  a changed first line is no conflict);
- moved on one side (renamed, or its body extracted into a new function: a new declaration holds at least half of
  its lines, and it is gone or mostly emptied where it was) and changed in place on the other: the changes follow it
  to where it went. Declarations of fewer than three lines are not matched;
- deleted on one side and changed on the other, or the same name added differently on both sides: a conflict in
  that declaration only;
- imports: a union (one removed by a side and kept unchanged by the other is removed);
- statements outside declarations (module-level code, `app.use(...)`, `describe(...)`): when both sides changed
  some, each run of them is merged as one piece, named after the declaration before it, so changes to different runs
  merge and a clash is a conflict in that run only;
- a file added on both sides: no merge by declarations, a conflict as git gives;
- inside a declaration, a conflict that lies in a list whose order means nothing (enum variants, struct fields,
  `match` arms, object and dict keys, `switch` cases, Lua tables, Ruby hashes) is merged element by element: both
  sides adding variants or arms at one spot keeps both (ours first), one side changing an arm while the other adds
  arms after it takes both. Not when both add an element of the same key, nor when both also changed an existing
  element alike (a renumbering each did for its own addition), and never for statements, arrays or arguments,
  whose order matters.

A conflict stays where it is: the conflict markers surround only the declaration (or the start or end of the class)
both sides changed, and the rest of the file is merged. The markers name it (`<<<<<<< ours (fn run)`, `<<<<<<< ours (method f(int))`) and carry the
base version (`||||||| base`). With `spruce pull` such a file becomes a conflicted
checkpoint as usual ("Conflicts as state"): one function to settle instead of the whole file. The result must parse
with no more syntax errors than the two sides have (with conflicts: both taking ours and taking theirs everywhere),
and a conflict kept to whole declarations must not cover more lines than the line merge's. Matching by names misses
code moved under a new name (a `var` list split into one `var` per line, a block rewritten into a named function), so
the result is also checked by counting lines: a line only one side added or removed must occur in the result as
often as on that side (with conflicts: for one way of settling them), which catches a deletion lost or code kept
twice. When any check fails, the line merge's result with its conflict markers stands. The files merged this way are listed in `spruce merge` and `spruce
pull` output (`structural`), in the branch's metadata and as a "structural merge" pill in the viewer.
`[merge] structural = "off"` keeps plain line merges; `"mergiraf"` uses [mergiraf](https://mergiraf.org) instead when it
is installed (it is GPL-licensed and never bundled).

**The strict languages** (all but the first nine of the table) have overloads, nested scopes, conditional compilation or
statements between their declarations, so a declaration is known by its scope, its kind and the parts of its signature
that tell overloads apart (Java `method f(int)`, Swift `func f(at:Int)`, Elixir `def f/2`), and more is asked of a merge. The line merge stands, byte for
byte with its markers and exit code, when

- one of the three versions does not parse without an error, or holds conflict markers or a NUL byte, or they mix line
  ends;
- it is not clear which declaration is which: two of the same signature in one scope, declarations both sides moved in
  different ways, one name given to two things;
- both sides add something at one place and its order could matter: an `#include` next to a `#define` or `#undef`, a
  macro next to code or a condition that asks for it, two new constants or enum cases of one value, a statement next to a
  field. Anything else added at one place is kept from both sides, ours first;
- the names of the two sides do not go together: one side removes a declaration, an import or a macro that the other
  begins to use, gives a declaration another signature that the other side removes or changes too, or adds a name that
  is something else on the other side;
- an import was edited on one side and edited otherwise or removed on the other, or a side each changed one of several
  constants (`#define`) that stand together, such as the parts of a version;
- what runs from top to bottom would come from both sides at one place: commands of a script, Scala values, module
  attributes of Elixir, clauses of one Elixir function, equations of one Haskell function;
- the result, parsed again, has an error, or lost, doubled, changed or moved a declaration or a comment.

What a merge by declarations does not see in these languages: whether the merged program compiles or means the same.
Nothing is compiled, no type is looked up and nothing is formatted, so an import both sides need for different
reasons may stay unused, and additions may stand in another order than a person would have chosen. Names are compared as
words of this one file: what another file declares, and what an `#include`, a C# namespace or a Swift module brings, is
not known.

**Preprocessor (C, C++, C#).** No macro is expanded and no condition evaluated. `#if`, `#ifdef`, `#ifndef`, `#elif`,
`#else` and `#endif` are scopes: when the conditions are the same in all versions, declarations merge inside
the branch they are in, at any depth, and the same name in two branches is two declarations. A `#define` of several lines is one
declaration. A changed condition, a directive that opens or closes in the middle of a declaration, or an addition whose
place among `#include`, `#define` and `#undef` is not given makes the line merge stand. An `#if` with all its branches counts
there by what it asks and what it holds: next to a `#define X` or `#undef X` of the other side it is refused when its
condition asks `defined X` or for the value of any macro, or when code in it uses `X`, also by way of other macros of
the file, and it is refused next to an `#include`, even when its branches are empty. Two conditions, or conditions and
macros that have nothing to do with each other, are both kept. At any place of the file: when one side adds or
removes a `#define X` or `#undef X`, or changes its parameters, and the other begins to ask for `X`, in code or a
condition that was there too, the line merge stands. A macro of another file that is defined by way of `X` is not seen. So does text that only parses
once macros are expanded: a macro in place of a keyword or a brace, and `extern "C" {` opened and closed in two
`#ifdef __cplusplus` blocks. In such C and C++ code (in projects we tried, 18 to 75 % of the files) the merge is git's.

**Markdown.** A section is a heading, `## Name` or underlined, and all up to the next heading of the same or a higher rank;
sections of a lower rank are inside it, and what stands before the first heading is a piece of its own. Headings in
code blocks, quotes, lists and HTML are text. Each side may work in another section, remove one, or add one where the
other side adds none. Two new sections at one place, a heading that is there twice in one parent and was changed on both
sides, and changes of both sides to the text of one section (two entries in one list of a changelog) are for a person:
the first two leave git's result, the last one a conflict in that section only. So the versions of a `CHANGELOG.md` and
the entries in them keep their order.

**YAML and SQL** are not merged by declarations, nor are HTML, CSS and others:
[docs/langs2-report.md](docs/langs2-report.md) has every candidate with the reason.

**`*.h` files** can be C or C++. The driver takes the one grammar that reads all three versions without an error.
When both do, they must see the same declarations with the same boundaries; when they do not, or neither reads all
three, the line merge stands. In a build with only one of `c` and `cpp`, that one is tried.

The grammars are cargo features of the `spruce` crate (and of `spruce-vcs-merge`), in the table above; all are on by
default, and each can be left out. A file whose grammar is not there merges as git merges it; its `.gitattributes`
line stays the same, so clones with other builds share it. For example only Kotlin, Java and JSON:

```sh
cargo install --locked spruce-vcs --no-default-features --features kotlin,java,json
```

What the strict languages add to the binary and to its build time, and how they did on real merges, is in
[docs/langs1-report.md](docs/langs1-report.md) (Java to PHP) and [docs/langs2-report.md](docs/langs2-report.md) (Scala to R,
with the languages that were looked at and left out). How to add one: [docs/adding-a-language.md](docs/adding-a-language.md).

A merge train merges the same three versions of a file several times (a gate, a check, the Batch itself). The driver
keeps each result in `<common git dir>/spruce/merge-cache/` (at most 256 entries; the oldest go first), keyed by the
three versions, the path, both spruce config files, and the `spruce` and `git` binaries; the same inputs again get
the same result back without parsing anything. A `mergiraf` result is not kept. Deleting the folder is always safe.

### Merging through `git merge-tree` (programs such as the CM train)

Programs that merge without a work tree (the CM train, servers holding bare copies) run `git merge-tree
--write-tree` in a bare repository. Both drivers work there:

- **Set up.** `spruce merge-driver install` in the bare repository writes only the git config (there is no work tree
  for `.gitattributes`; `bare: true` and `attributes_added: []` in `--json`). Or set the four keys by hand, with the
  binary's path quoted:

  ```sh
  git config merge.spruce-lock.name "spruce: regenerate lock files from merged manifests"
  git config merge.spruce-lock.driver "'/usr/local/bin/spruce' merge-driver lock %O %A %B %P"
  git config merge.spruce-code.name "spruce: structural merge of source files"
  git config merge.spruce-code.driver "'/usr/local/bin/spruce' merge-driver code %O %A %B %P"
  ```

  A program using the library calls `lockmerge::configure_git_dir(git_dir, exe)`.
- **Attributes.** A bare repository has no `.gitattributes` of its own: give git a tree to read them from, usually
  the merge base or main: `git --attr-source=<tree> merge-tree --write-tree A B` (git ≥ 2.40) or `git -c
  attr.tree=<tree> merge-tree --write-tree A B` (git ≥ 2.43). The drivers' own inner merges see the same attributes.
- **Lock files** need the two sides: set `SPRUCE_MERGE_OURS=A SPRUCE_MERGE_THEIRS=B` (commits or refs) in the
  environment of `git merge-tree`. Without them, or when the lock's tool (cargo, uv, npm, pnpm, poetry, bundle, go)
  is not installed on that machine, the lock file merges as text, with a note on stderr.
- **`merge.structural`** is always `builtin` in a bare repository: there is no `.spruce/config.toml` to read.
- **Exit codes.** `git merge-tree` exits 0 for a clean merge (the first line of its output is the tree) and 1 for a
  conflict: the conflicted paths follow the tree (with `--name-only`), and their blobs in the tree hold standard
  `<<<<<<<` / `=======` / `>>>>>>>` markers.

## Public repositories

Agents' work says a lot about the people behind it: prompts, command output, paths, names. So before every publication
spruce finds out who can read the place a push really goes to, and **a remote that is public or unknown gets short
metadata only**.

**Who can read it.** The destination is what `git push` would use: `remote.<name>.pushurl`, else `url`, after
`insteadOf` and `pushInsteadOf`; with several push URLs the most public one counts. For a repository on github.com
spruce asks the installed GitHub CLI, for exactly that repository: `gh repo view` (no prompts, at most 5 seconds). Only the
answer "private" makes it private. No `gh`, not logged in, no answer in time, an answer spruce does not understand, a
repository that was renamed, one that all of an enterprise can read, another host, a folder: unknown, handled like
public. The answer holds for one publication with its retries; the next one asks again, so a repository made public gets
nothing more from then on.

| What | Private repository on github.com | Public or unknown |
|---|---|---|
| Journals, `journal.push` not set | `all`: full journals | `metadata` |
| Journals, `journal.push` set | as set | as set |
| Task records and marks | as they are | anonymous copies, always |
| Lock table | as it is | as it is: people, branches, paths, reasons |
| Branches, commits, trailers, authors, files | ordinary git | ordinary git, unchanged |

A command that publishes to a public or unknown remote says so in one line on stderr, with what goes there; with
`--json`, stdout stays one JSON document, and its field `publication` has the same
([docs/json.md](docs/json.md)).

**What is in the metadata.** For each step of a journal: its number, time (UTC, seconds), kind (`prompt`, `tool`, ...; a
kind spruce does not know is `other`), whether it changed files, whether the session is kept, and identifiers of the
session, the agent and the task. For a task: status, commit ids, revisions, times, its parent task. For a mark: target,
paused or not, time. No names, prompts, summaries, output, paths, descriptions, reviews, reasons, snapshots or
transcripts, and no reasoning steps at all. The names are identifiers such as `task-<32 hex digits>`, made with a secret
that stays in this clone (`.git/spruce/anonymous.key`): nobody can test a guessed name against them. The commits are by
`spruce <spruce@public>`, say only the kind of event, and have no other commit behind them than copies like these.

Your own clone keeps and shows everything in full, under the real names. Other clones see the copies: `spruce branch list`,
`spruce mark list` and `spruce journal sessions` have them under the identifiers, with the right statuses and targets,
and `git checkout marks/mark-<id>` works. What somebody does with such a mark or task arrives in your clone under its name.

Reviews are not in the copies. What `merge.required_approvals` and
[path owners](#path-owners-spruceowners) ask for is therefore counted in the clone that lands: approvals given there, and
those of the pull request (`spruce pr sync`). In another clone, also in CI, `spruce verify` has no reviews to look at and
reports landings of protected files as `owner_evidence_missing`: run it in the clone that landed them.

Results of [checks](docs/ci.md#results-of-checks) are not in the copies either: `merge.required_checks` counts what was recorded
in the clone that lands.

**Choosing.** The first of these that is set decides about journals: a program's `Options::journal_push`,
`.git/spruce/config.toml` (yours), `.spruce/config.toml` (the project's), then the table above. To send full journals to
a public or unknown remote anyway, for example to a private server that is not GitHub, choose it personally:

<!-- journal-example: normal -->
```toml
# .git/spruce/config.toml
[journal]
push = "all"                # or "metadata", or "none"
```

- `push = "all"` never publishes full task or mark records: it is about journals only. To publish no records at all,
  see [Nothing of spruce leaves my computer](#nothing-of-spruce-leaves-my-computer).
- **Configs from before.** Up to 0.9.2 the template that `spruce init` wrote had `push = "all"` in it. Nobody chose that
  line, so it does not count: it is recognised by its comment, or by the first line of the template when the comment is
  gone. In doubt it does not count either, and the line about the remote says so. spruce never rewrites a config. The
  same words in the personal config always count.
- `journal.mode = "local"` and `"remote"` work as before: nothing is sent, or everything goes to the journal repository
  you named (`push` defaults to `all` there; with `metadata` it gets the same copies).

**What is there already.** `spruce doctor` (its check `publications`) lists the refs on the server itself and tells apart full
journals, old metadata (up to 0.9.2 it held prompts and tool input), metadata as it is now, full and anonymous records,
marks and the lock table: how many, which refs, and the command that takes the unsafe ones away. It tells an empty remote
from one it cannot reach. A copy counts as safe once all of its history was looked at; what could not be read in time is
counted as the worse kind, and no command names it. It never deletes anything there, with `--fix` neither, and does not put
such a command among the ones it recommends to run next: run it yourself, for example

```sh
git push origin --delete refs/spruce/journal/<session> refs/spruce/branches/<branch>
```

This cannot guarantee that the data is gone: a server may keep the objects and serve them by id, and forks, caches,
backups and every clone made before have them. Ask the host to purge them, and revoke each credential that was published.
Your clone keeps its full records and journals.

## Safe mode

Safe mode refuses to store or publish what looks like a secret, unknown binary files and oversized files. A refused
operation fails before its first object is written: nothing of it stays in `.git`, and nothing reaches a remote. (While
it runs, git stages into a folder of its own, `<git dir>/spruce/quarantine-*`, readable only by you. A process that is
killed, or ended with Ctrl-C, cannot remove it: the next operation in safe mode does, with the `index.lock` the dead one
left, and never touches those of a process that is still running.) That holds for one of several steps too:
`spruce commit --push` makes no commit when the push would be refused, and `spruce merge --stack` lands no task when the
last one would be. (Each step looks again. If someone pushed in between what stops a later step, that step is refused,
and the steps before it stay.) It is off by default.

Any one of these turns it on, and none of them turns off what another turned on (`safe = false` only means "not turned
on here"):

- `spruce --safe <command>`, or `SPRUCE_SAFE=1` in the environment (what spruce sets for the agents, hooks and commands
  it starts itself);
- `safe = true` at the top of `.spruce/config.toml`: for everyone who works on the repository;
- `safe = true` at the top of `<git dir>/spruce/config.toml` (the personal config): for this clone;
- `Options::default().safe()` in the library, `spruce.Repo(path, safe=True)` from Python.

There is no way around it on the command line: `--no-verify` skips git hooks, not safe mode. A policy that cannot be
read or has a mistake in it stops the command instead of counting as "off".

**What is looked at.** Everything an operation is about to store, as the exact bytes git will keep: files (new, changed,
staged before by anyone, and tracked ones that `.gitignore` names), what a merge puts together, commit messages, task
descriptions, reviews, marks, locks, the operation log, journal events with their snapshots and transcripts (wherever
[journals are kept](#where-journals-are-kept)), pull request discussions and their attachments. Before refs are pushed,
or a task lands on `main`, every commit they add is looked at, not only the last: a secret that a later commit removed
still stops them, and one bad ref stops all of them. Journals that go to a repository of their own are looked at in the
same way, and stop the push or the landing they belong to.

**What is refused**, by rule:

| Rule | What |
|---|---|
| `path/secret-file` | Names that hold secrets: `.env`, `*.pem`, `id_rsa`, `.npmrc`, `.aws/`, `.ssh/`, ... (the pattern `secret` of the [path classes](#path-classes); `.env.example` and the like are fine) |
| `path/local-rule` | Paths the project's own `[paths]` rules class as `local` |
| `secret/...` | Private keys, tokens of known services, passwords in URLs and connection strings, `password = "..."` and the like. References such as `$PASSWORD`, `${{ secrets.X }}` or `os.environ["X"]` and evident placeholders are fine |
| `format/...` | Executables (`elf`, `macho`, `pe`), archives (`zip`, `tar`, `gzip`, `7z`, `rar`), by name or by content, and any other binary (`unknown-binary`). PNG, JPEG, GIF and WebP images pass when the text inside them does |
| `limit/file-size` | Files over `max_file_bytes` (10 MiB) |
| `custom/...` | Your own patterns |

A refusal names the file or record, the line, the rule and what to do; never the value, also not in `--json`, the
journal or spruce's logs. An agent hears of it from the hook that records its step, which then ends with an error; of a
reply that reaches its transcript only after the turn, with the next prompt. The journal lacks only what was refused: a
secret in the agent's reply does not keep the code of its turn from being committed, one in a file does.

### Rules and exceptions

In either config file; the lists of both are joined:

```toml
safe = true

[safe_rules]
max_file_bytes = 5000000          # default: 10485760
blocked_formats = ["gif"]         # besides the ones always blocked

[[safe_rules.paths]]
id = "customer-export"            # the rule is then custom/customer-export
pattern = "exports/*.csv"         # a .gitignore glob, no negation

[[safe_rules.contents]]
id = "codename"
pattern = "(?i)project[ -]zebra"  # a regular expression
```

Rules for paths, and the size limit, are for the files of the project. What spruce keeps in its own refs (`event.json`,
`branch.toml`, a transcript, ...) is looked at for secrets, `[[safe_rules.contents]]` and binary formats, whatever its
name: `pattern = "*.json"` does not stop a journal.

An exception lets one finding through: this rule, in this file, with exactly this content. When the file changes, the
exception no longer holds. `sha256` is that of the content as git stores it (`git show :PATH | shasum -a 256` for a
staged file; `shasum -a 256 PATH` when git converts nothing, such as line ends).

```toml
[[safe_exceptions]]
path = "tests/fixtures/token.txt"   # or: record = "commit-message", as the refusal names it
rule = "secret/github-token"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
reason = "a made-up token the parser tests need"
```

A text in a record is named by its place there, as `locks.toml#lock[0].reason` or `review.toml#comment[2].text`, and its
`sha256` is that of the text alone (`printf %s "$TEXT" | shasum -a 256`). JSON and TOML files are also read as a program
reads them: a secret that only shows when escapes such as `\/` or `\n` are resolved is a finding of its own, without a
line, beside those the text shows.

What could not be inspected (an unreadable file, a missing object, a shallow clone) is refused too, and no exception
covers it; nor does one cover `format/unreadable-image-text`, a picture whose compressed text cannot be read. A new or
changed file with a `filter` in `.gitattributes` that has a program, such as git-lfs, is refused the same way: the
program may keep a copy of what it is given, so safe mode does not run it. A git-lfs pointer in the place of its file is
stored as it is. A file with a filter that nobody changed since git wrote it (a checkout, a pull, a revert) is no
obstacle: its times tell, or the hash in the pointer of git-lfs. Where a file system gives all writes of some
milliseconds the same time (Linux before 6.13), a file as new as the index may be refused although nobody changed it; the
refusal says so, and `git status`, which runs the filter, settles it.

### `spruce safe check`

| Command | What it does |
|---|---|
| `spruce safe check` | Look at what a commit or a snapshot would take now. |
| `spruce safe check --history` | Look at everything `HEAD`, the branches, tags, remote-tracking refs and spruce's own refs reach, and at the journals this clone keeps elsewhere (`journal.mode`), of every source. |

Both work with safe mode off and only read, also when `.git` cannot be written (what git stages for them is then kept in
the temporary folder of the system while they run): run them before turning it on. The exit code is 0 when clean, 1 when
something was found, 8 when something could not be inspected (another one but 0 when the check could not start at all).
With `--json`: `safe.status` (`clean`, `findings`, `inspection_failed`), `safe.findings` (`path` or `record`, `line`,
`rule`, `revision`, `source`, `remediation`), `safe.failures`, and what the check cost
([every field](docs/json.md#spruce-safe-check---history)).

Clean results are remembered in `<git dir>/spruce/safe/` as hashes, never contents, and only for the same policy and
version of the rules; names and exceptions are judged every time.

### When a secret got out

A check finds; it does not delete objects, rewrite history or revoke credentials. When it finds a secret in the history:

1. Revoke the credential and make a new one. Do this first: whoever fetched it has it.
2. Rewrite the history that holds it (`git filter-repo`), push that, and have the others clone again; ask the host to
   drop what it keeps (pull requests, forks, caches). Journals keep it too: `spruce journal prune` deletes sessions
   (`--remote`: where they were pushed as well; `--journal-source ID`: in another source, `source` of the finding).
3. Remove what is left here: `git reflog expire --expire=now --all && git gc --prune=now`.
4. `spruce safe check --history` again.

### What it does not do

It guards what goes through spruce, and is a net, not a proof:

- **Plain git goes past it.** `git commit` and `git push` typed by a person, run by an agent, by git hooks or by other
  programs are not checked. The next spruce push or landing of that branch is, and so is `spruce safe check --history`;
  a rule everyone must follow needs a check on the server or in CI.
- **Agents and hooks can do anything their user can**: send a file elsewhere, print it, call git. Safe mode passes on to
  the processes spruce starts, and holds for the spruce commands they run, nothing more.
- **Whoever may change the config may change the policy.** An agent that edits `.spruce/config.toml` can add an exception:
  review changes to that file, and put `safe = true` into the personal config where a branch must not turn it off.
- **What comes in is not checked**: `fetch`, `clone` and the pull request heads spruce fetches store what others
  published. It is looked at when spruce is about to publish or land it.
- **A secret it does not recognise passes**: an unusual format, a password in prose, one split over several files, text in
  a picture, steganography, encrypted or encoded data. Archives are refused, not opened.
- `spruce doctor` only warns about tracked files with secret names. `journal.redact` masks what the journal records, with
  safe mode off as well; in safe mode the original is looked at before anything is masked, and the step is refused, so
  that the secret is dealt with instead of hidden.

## Protecting main

spruce enforces its rules in the client. GitHub or GitLab do not know them: whoever can push `main` can skip
`spruce merge` with a plain `git push`. There is no server mode; three things together cover it:

1. **Only people can update `main`.** Agents get credentials that push branches and `refs/spruce/*`, but not `main`. (To
   [let an agent land](#landings-by-agents), its credentials must be able to push `main`: put it on the bypass list
   below, and know that spruce's rules then hold for it by agreement and in verify, not on the server.)
2. **`spruce verify` in CI** checks the rest: every commit on `main` is a landing with matching metadata, landed by a
   person from `.spruce/people.toml` or by an agent main allowed, protected files approved by their
   [owners](#path-owners-spruceowners), and marks moved only forward. A GitHub Action and a GitLab CI job:
   [docs/ci.md](docs/ci.md).
3. **[`.spruce/people.toml`](#who-may-land-sprucepeopletoml) on `main`**: without it verify does not check who
   landed. It takes the lander from the `Spruce-Merged-By` trailer (else the committer), text anyone who pushes
   `main` can write: without a [`signing_key`](#signed-landings) for each lander, verify catches mistakes and an agent
   landing under its own name, and step 1 stops the rest.

**GitHub.** Settings → Rules → Rulesets → New branch ruleset for the default branch: *Restrict updates*, *Restrict
deletions*, *Block force pushes*, with the people who land on the bypass list (the *Repository admin* role in a personal
repository; a team or role in an organization). Do not require pull requests, or a review from code owners: `spruce
merge` pushes the squash commit itself. Agents push with a deploy key that has write access (Settings → Deploy keys), or as a machine account or
GitHub App with write access that is not on the bypass list. Never with a token of someone who is: a fine-grained
token of the owner bypasses the ruleset like the owner. (Classic branch protection's "Restrict who can push" does the
same, in organization repositories only.)

**GitLab.** Settings → Repository → Protected branches: `main` with *Allowed to merge* and *Allowed to push and
merge* set to Maintainers (or chosen people), force push off. Agents push with a deploy key that has write access and
is not selected there, or with a project access token (paid tiers on GitLab.com) or an account with the Developer
role.

**What the hosting cannot protect.** Rulesets and protected branches cover branches and tags only; neither GitHub
nor GitLab can protect `refs/spruce/*` or `refs/marks/*`. Any credential that can push, the agents' included, can
rewrite or delete branch metadata, locks and marks. It cannot put a commit on `main`, and verify reports what such a
change breaks: a landing whose metadata is gone or changed (`no_meta`, `meta_not_merged`, `meta_other_commit`), a mark
moved with plain git, backwards or off `main`. A forged mark event that moves a mark forward along `main` looks like a
real `move`: a mark that drives deploys is only as safe as the least trusted credential that can push. The same goes for
reviews: a credential that can push metadata can write an approval in an owner's name. Every clone
holds a copy of these refs, so deleted metadata can be pushed back from one.

## The viewer

`spruce serve` starts a web viewer (plain HTML and CSS, no JavaScript, no dependencies) at
`http://127.0.0.1:7420/` (the next free port if that one is taken). Pages are rendered from git on every request, and
the remote is fetched every 30 s (`--fetch-interval`, `0` = never). One viewer runs per repository;
`spruce serve status` / `spruce serve stop` manage it.

Links that stay valid, for tools to point at: `/branch/<name>`, `/journal/<session>`, `/journal/<session>/<n>`,
`/why/<path>?line=<n>`, `/commit/<sha>`, `/mark/<name>`, `/branch/<name>?thread=<id>` (older `/session/…` and `/why?path=…` links still work). The `--json` output of
`status`, `branch list`, `journal`, `log`, `why` and `serve` is documented field by field in
[docs/json.md](docs/json.md); fields are only ever added.

- **Overview** — `main`, open and ready branches, recent history, agent sessions, and the active worktrees with the
  agent currently working in each.
- **Branches** (`/branches`, `/branch/<name>`) — the review page of a task: status, description, the prompts behind it,
  the agent's steps, overlaps with other branches, review comments and the diff against `main`, with buttons to
  merge, comment, request changes, close and reopen. The diff is unified or side by side, in colours; a click on a line
  number starts a [thread](#threads-on-lines) there, a second one makes it a range; threads stand under their lines with
  forms to reply and resolve. A large diff comes in parts, with a link to the next one: nothing is left out. Forms are protected by a per-server token and a check that the
  request comes from a page of this very server (`Origin`, or `Referer` when there is none); the server listens on
  127.0.0.1 by default.
- **History** (`/history`, `/commit/<sha>`) — `main` as a list of tasks, with links from trailers to the branch and
  the journal.
- **Marks** (`/marks`, `/mark/<name>`, linked from History) — every mark with its target, how far behind `main` it
  is and whether it is paused (and why); a mark's page has its whole history, newest first: time, who, the event
  (create, move, rollback, pause, resume, log entries) and the target at that event. Commits a mark points to carry a
  badge on the history graph and the commit page. Read-only: marks move with `spruce mark`, never from the viewer.
- **Journal** (`/journal`, `/session/<id>`, `/session/<id>/<step>`) — every session as a conversation: prompts,
  tool calls, replies; each step with its diff and the snapshot of the working tree.
- **Files** (`/tree/<rev>/<path>`) — browse any revision or snapshot; click a line number to see where the line came
  from (`/why`).
- **Search** (`/search?q=`, the box in the top bar) — prompts, replies and tool calls across all sessions.
- **Usage** (`/usage`) — tokens and estimated cost by model, branch and session, with the same `?` and `+` as
  `spruce usage`.

### The viewer from the network

On the machine it runs on, at `http://127.0.0.1:7420/` or `http://localhost:7420/`, the viewer needs no login. Everybody
else is the network, and by default the network sees nothing: spruce cannot know whether a repository is meant to be
public. To read and act from elsewhere you log in, through an HTTPS reverse proxy on the same machine:

```sh
spruce serve --public-url https://spruce.example.com
```

```nginx
server {
    listen 443 ssl;
    server_name spruce.example.com;
    ssl_certificate     /etc/ssl/spruce.example.com/fullchain.pem;
    ssl_certificate_key /etc/ssl/spruce.example.com/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:7420;
        proxy_set_header Host spruce.example.com;
        proxy_set_header Origin $http_origin;
    }
}
```

- **The port of the viewer stays closed to the network.** Without `--bind` it listens on 127.0.0.1 only, and only the
  proxy reaches it. When 7420 is taken the viewer takes the next free port: the first line it prints says which.
- **`Host` is fixed** to the host of `--public-url` (with its port, unless that is 443). It is what tells the visitors of
  the proxy from you: nginx by itself sends the address of `proxy_pass`, and with that **every visitor would count as
  local and need no login**. After setting it up, open the public address in a private window: it must ask for a code.
- **`Origin` arrives as the browser sent it.** Without it, or a `Referer` in its place, no form is accepted.

**Logging in.** At its start the viewer prints a one-time code to stderr, once. Type it at the public address. It works
for **10 minutes and for one login**; the login lasts **8 hours**, however much it is used. Both live in the memory of
the process: **a restart ends the login and prints a new code** (`spruce serve stop`, then start it again), while
`spruce serve` next to a running viewer changes nothing about it and prints no code. After 5 failed logins from one
address, or 30 from all, within a minute the next ones get a 429 until the minute is over. The address is that of the
connection, so all visitors of the proxy share one.

**Plain HTTP from the network never logs in.** With `--bind 0.0.0.0` or a network address the port answers there too, but
it neither asks for a code nor takes one, or a session: it shows how to set up the proxy. The proxy has to run on the same
machine and connect over loopback, for the same reason.

**Keep the code and the login to yourself.** The code is on the terminal, or wherever you send stderr: a service manager
keeps it in its log. Do not start the viewer from an agent's session, because the output of its commands goes into the
journal. The login is the cookie `__Host-spruce-session`; both travel in headers and form bodies, never in a URL, so the
usual access log of a proxy has neither. Do not add `$http_cookie`, `$sent_http_set_cookie` or `$request_body` to it.

**`--public-read`** lets everybody who reaches the viewer read without a login; actions still need one. Think before you
turn it on: the pages hold more than the code. **The journal has every prompt as it was typed, the agents' replies, and
the output of the commands they ran**, with whatever these contain: names of customers, addresses of internal machines,
tokens a command printed. This holds for unfinished branches and sessions kept only on this computer too.

`--read-only` holds for everybody: who is logged in reads, nobody acts, and nothing is fetched.

## Worktrees and parallel agents

Each task can live in its own worktree so several agents work side by side without stepping on each other:

```sh
spruce agent run "Task one"                  # interactive agent in ../my-project-task-one
spruce agent run --detach "Task two"         # headless in the background
spruce start --worktree "Task three"         # just the worktree, for you
spruce worktree                              # list: branch, status, dirty files
spruce worktree remove task-three            # branch kept
spruce worktree prune                        # remove clean worktrees of merged/closed branches
```

A worktree spruce made goes away by itself `worktree.prune_after` (24h) after its task was merged or closed, when
`git status` in it is clean, its HEAD has no commit that is neither on a remote nor in the task, and no file outside
the paths of class `cache` or `hidden` changed after the task ended. `spruce status`, `start`, `commit` and
`spruce serve` look at most once an hour and leave the removal to a background `spruce worktree prune --auto`
(never slower, never failing); each removal is a line in `.git/spruce/worktree-prune.log`. The task's record and
journal stay. Worktrees another program made (CM's, say) and the main worktree are never touched.

New worktrees come ready to build and test. The rule is `worktree.rules` from the config, else detected from the
files (also `Repo::prepare_worktree(path, rules)` in the library, and `spruce worktree prepare` by hand):

| Project | What a new worktree gets |
|---|---|
| `pyproject.toml` / `uv.lock` | `uv sync` (uv's cache is shared by every project); `.venv` is never copied, it holds absolute paths. Without uv: a `.venv` and `pip install -e .` |
| `package.json` | `node_modules` cloned from the main worktree; without one, `pnpm install --offline` when there is a pnpm lock |
| `Gemfile` | `bundle install` into one `BUNDLE_PATH` shared by all worktrees (`<git dir>/spruce/bundle`, set in the worktree's `.bundle/config`) |
| `go.mod` | nothing: Go's build and module caches are per machine already |
| `Cargo.toml` | `target/` cloned from the main worktree, so the first build is incremental (`RUSTC_WRAPPER=sccache` keeps working) |
| anything else | `worktree.prepare = "<command>"`, run after the rules |

Clones are copy-on-write (`clonefile` on APFS, `cp --reflink` on Linux); where the filesystem cannot do that the folder
is copied and the report says so. A failing step is reported (`spruce start --worktree` prints what it did, `--json`
has `prepared.steps`) and never stops the worktree from being made. Measured on an M-series Mac with the test
fixtures: uv, node, Go and Cargo under 60 ms, Bundler 260 ms (targets: 5 s for Python/Go, 30 s for Rust).

Journal snapshots leave out `__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.venv`, `node_modules`,
`dist`, `.next`, `target` and `vendor` at any depth, even when `.gitignore` does not name them, unless the branch
tracks files there (`journal.snapshot_ignore` changes the list), and everything the path classes below leave out.
git's fsmonitor keeps `status` and journal snapshots cheap. Journal state is per worktree, so hooks of parallel agents
do not race; branch metadata is updated with compare-and-swap pushes and retried.

### Path classes

One ordered list of rules gives every path a class (decision d-0015). It decides what a new worktree gets besides
what git checks out, and what journal snapshots leave out:

| Class | A new worktree | Journal snapshots |
|---|---|---|
| `cache` | cloned copy-on-write from the main worktree, when git ignores it there (build and dependency folders) | left out |
| `local` | copied from the main worktree, when git ignores it there (`.env` and other files of this machine) | left out, so never pushed with a journal |
| `hidden` | not copied | left out |
| `source` | what git checks out | kept |

```toml
[paths]
rules = [
  "source config/dev.env",     # first match wins: this one is not a secret
  "local config/*.yaml",       # copied into new worktrees, never snapshotted
  "cache .cache/",             # cloned copy-on-write into new worktrees
  "hidden scratch/",           # neither
]
```

A rule is `"<class> <pattern>"`; the pattern is a `.gitignore` glob (a trailing `/` matches folders only, a `/` at
the start or in the middle ties it to the root) or the predicate `secret`: `.env`, `.env.*`, `*.env`, `.envrc`, `*.pem`,
`*.key`, `*.p12`, `*.pfx`, `*.jks`, `*.keystore`, `id_rsa*`, `id_dsa*`, `id_ecdsa*`, `id_ed25519*`, `.npmrc`,
`.pypirc`, `.netrc`, `.git-credentials`, `.htpasswd`, `credentials.json` and the folders `.aws`, `.ssh`, `.gnupg`, but
not `*.example`, `*.sample`, `*.template`, `*.dist` or `*.pub`. The rules are, in this order: `paths.rules`; the old
keys (`worktree.copy` names as `cache /<name>`; `journal.snapshot_ignore` names, when the config sets it, as
`hidden <name>/`, or `cache` where a built-in rule says so); the built-in rules:

```
local secret
hidden .venv/  .env/  __pycache__/  .pytest_cache/  .mypy_cache/  .ruff_cache/  .tox/  .DS_Store  Thumbs.db
cache target/  node_modules/  .gradle/  .next/  dist/  vendor/
```

As in `.gitignore` a path is looked at from the top: the first folder on the way whose first matching rule is not
`source` gives its class to everything below it; else the path's own first matching rule; else `source`. A tracked
path is always source for copying (git has it) and stays in snapshots; `spruce doctor` warns about a tracked path
of class `local`. A new worktree gets what `git ls-files --others --ignored --directory` lists in the main worktree
(a folder ignored whole is one entry) whose class is `cache` or `local`, never over a path it has, and never into a
folder it lacks (one outside its sparse paths). `spruce explain PATH` tells the class of a path and why.
`spruce start --worktree --json` lists the local files a new worktree got in `prepared.copied`, next to `cloned`.

## Sparse worktrees

An agent working on one part of a big repository does not need the rest on disk: a worktree with only the paths
the task needs is made faster, and grep and file lists stay small.

```sh
spruce clone https://example.com/big.git --path services/billing --path libs/money   # partial clone + sparse checkout
spruce agent run "Fix rounding in invoices"          # the new worktree has the same paths
spruce agent run --path docs "Document the API"      # other paths
spruce start --worktree --full "Repository-wide rename"
spruce sparse add libs/tax                           # widen this worktree
spruce sparse                                        # what is checked out
```

It is git's cone mode: the named directories, every file at the top level and the files directly in their parent
directories (`services/billing` brings `services/*` files, not `services/other/`). Everything else stays in the
index with the skip-worktree bit, so the work is still on the whole tree: a checkpoint keeps the files outside the
paths as they are (and takes a file the agent writes there anyway), `pull` merges main's changes to them without
checking them out (a conflict in one brings that file onto disk), `finish` and `merge` land the full tree, journal
snapshots record it (files outside the paths unchanged, not deleted), and `restore --step` and `undo` change only
what the steps changed. `spruce clone --path` makes a partial clone (`--filter=blob:none`): file contents outside
the paths are fetched from the remote when something reads them (`why` on such a file, a merge that touches it, a
lock-file regeneration). A local path as URL clones by hard links and ignores the filter (use `file://`).
`status` shows the paths; new worktrees made from a sparse one inherit them.

There is no `--shallow`: spruce reads history all the time (`why` walks it to the step that wrote a line, `verify`
checks every landing on main, merges and stacks need merge bases, `revert` the merged task's commit). A partial
clone already leaves out what is big (file contents) and keeps the history (commits and trees) intact.

## Colours

Human output is coloured when it goes to a terminal: commit ids, branch states (open, ready, merged, closed), journal
step kinds, verify verdicts, errors and the `→` hints. `--color never` (or `NO_COLOR=1`) turns it off,
`--color always` (or `CLICOLOR_FORCE=1`) keeps it in pipes. `--json` output is never coloured.

## JSON output and exit codes

With `--json` every command prints one JSON object: `"ok": true` plus command-specific fields, or `"ok": false` with
`"error": {"code", "kind", "message"}`. Both carry `recommended_next_commands`; in human mode they are printed as
`→ ...` lines on stderr.

| Code | Meaning |
|---|---|
| 0 | OK |
| 1 | General error; also what safe mode refuses |
| 2 | Usage error (bad arguments, wrong state for the command) |
| 3 | Locked — another spruce process holds the lock; retry |
| 4 | Dirty — uncommitted or unpushed changes in the way |
| 5 | Conflict — see `spruce status` (unresolved conflicts) or `spruce conflict status` |
| 6 | Network or authentication failure talking to the remote |
| 7 | Merge prediction not certified (reserved) |
| 8 | Integrity check inconclusive; safe mode could not inspect something |
| 9 | The [merge policy](#merge-policy) does not allow the landing |

In the library every code is one or more `ErrorKind` variants (`spruce_vcs_core::ErrorKind::code()`): 1 `General`, `Git`;
2 `Usage`, `NotFound`; 3 `Locked`; 4 `Dirty`; 5 `Conflict`, `RefMoved`; 6 `Network`, `Auth`; 7 `Uncertified`;
8 `Integrity`; 9 `MergePolicy`.

## Using spruce as a library

The workspace has four crates on crates.io: `spruce-vcs-core` (everything spruce does, as a library), `spruce-vcs`
(the `spruce` CLI, a thin layer of argument parsing and printing, plus the coding-agent adapters and model prices),
`spruce-vcs-web` (`spruce serve`) and `spruce-vcs-merge` (the structural merge driver); plus `spruce-vcs-py`, the
Python bindings.
`spruce-vcs-core` keeps no hidden state: it does not read the current directory or environment variables and does not
print; everything comes in as parameters, so several repositories and identities can be used from several threads.

```rust
use spruce_vcs_core::{Identity, Options, Repo};

let opts = Options {
    identity: Some(Identity { name: "Build Bot".into(), email: "bot@example.com".into(), signing_key: None }),
    git_env: vec![("GIT_SSH_COMMAND".into(), "ssh -i /keys/bot".into())],
    ..Options::default() // journal_push: None; Options::from_config() takes it from .spruce/config.toml
};
let repo = Repo::open(path, opts)?;            // Repo is Send + Sync
for b in repo.branch_list()? { println!("{} {:?}", b.name, b.status); }
let steps = repo.journal(&session)?;           // typed events
let origin = repo.why("src/lib.rs", 42, None)?; // commit, task branch, agent step, prompt
```

The typed methods on `Repo` are the API for programs:

| Area | Methods |
|---|---|
| Task branches | `branch_list`, `branch(name)`, `branch_adopt(Adopt)` (with `parent`: stacked), `branch_ready(name, head, description)`, `branch_merge(name, &MergeOpts)` (land it: a given head, `expect_main`/`expect_tree`, `local_only` with no network, `auto_pull`, more `trailers`, `override_reason`; typed `Merged` / `MergeError`), `branch_merge_as_agent(name, agent, &MergeOpts)` (the same as a registered [agent](#landings-by-agents); gives `MergedByAgent`: the `Merged` and its `AgentLanding`), `agent_landing(name)` (which agent landed a task and for whom, from its record), `landing_mode(name)` (who lands here and what is in an agent's way, as `landing` of `spruce status`), `merge_blockers(name, head)` (what the [merge policy](#merge-policy), path owners and required checks included, has against landing it: ask before moving main yourself), `record_check(&NewCheck)` and `checks(name)` (results of [checks](docs/ci.md#from-a-program)), `branch_merged(name, merged_as, merged_by)` |
| Journal | `journal_record(Step)`, `journal_sessions`, `journal(session)`, `journal_diff(session, step)`, `restore_step(session, step)`, `journal_push`, `journal_policy` (what a push would send now, and who decided), `last_publication` and `take_publication_notices` (who can read what was sent), `journal_sources`, `journal_source(session)`, `journal_sessions_in(source)`, `take_journal_warnings`, `journal_export(&Select, have, &mut writer)`, `journal_import(&mut reader, &ImportOpts)`, `journal_have(&Select, into, &mut writer)` (`spruce_vcs_core::journal_stream`: one content at a time in memory) |
| History | `why(path, line, rev)`, `log(limit)` (landings on main with their trailers), `verify` (landings checked against `people.toml`, and marks); `spruce_vcs_core::landing::verify_signed(&repo)` also says whose signature each has |
| Marks | `marks`, `mark(name)`, `mark_events(name)`, `mark_create(name, at, paths)`, `mark_move(name, to)`, `mark_rollback(name, to, reason)`, `mark_pause(name, reason)`, `mark_resume`, `mark_log(name, text)`, `mark_delete` (recorded in the operation log; `spruce_vcs_core::marks` has the same without it, plus `verify`) |
| Worktrees | `prepare_worktree(dir, rules)` (dependencies cloned or installed per language) |
| Reading files | `spruce_vcs_core::remote_read`: `Source::Repo(&repo)` or `Source::Remote(Remote::open(cache_root, url, git_env)?)`, then `resolve(rev)`, `ls(rev, path, recursive)`, `cat(rev, path)`; `remote_url` turns a `--remote` argument into a URL |

`spruce_vcs_core::ops::*` are the CLI's commands (they return data plus a human summary); `spruce_vcs_core::trailers(&BranchMeta)`
gives the trailers a landing commit made by another program should carry. Long-lived readers can use
`spruce_vcs_core::journal::events(&repo, session)` and `journal::all_events(&repo)`: shared, cached in the process and
in `.git/spruce/journal-cache/`, and re-read only where a journal grew (this is what the viewer uses).

```toml
[dependencies]
spruce-vcs-core = "0.1"
```

Runnable examples in `crates/spruce-vcs-core/examples`: `cargo run -p spruce-vcs-core --example list_branches -- PATH`,
`cargo run -p spruce-vcs-core --example record_steps` (a throwaway repository: three recorded steps with snapshots, read
back with their diff), `cargo run -p spruce-vcs-core --example why_line -- README.md 3`.

### From Python

`crates/spruce-vcs-py` wraps the same API for Python 3.9+ (PyO3, one abi3 wheel; the package is `spruce-vcs`, the
module `spruce`):

```python
import spruce

repo = spruce.Repo(".", name="Build Bot", email="bot@example.com")
repo.journal_record("run-42", "tool", "ran the formatter", data={"turn": 3}, worktree=repo.root)
print([b["name"] for b in repo.branches()], repo.why("src/app.py", 10)["branch"])
```

Methods return dicts and lists and raise `spruce.SpruceError` (`kind`, `code`, `slug`, `message`, `next`, `data`).
The CLI's task commands (`start`, `commit`, `finish`, `merge`, ...) and marks (`mark_create`, `mark_move`,
`mark_rollback`, `mark_pause`, `mark_resume`, `mark_log`, `mark_show`, `mark_list`, `mark_delete`) are methods of
`Repo` too: each returns the command's `--json` document, and those that change something are recorded in the
operation log like the CLI's.
Build: `uvx maturin build --release -m crates/spruce-vcs-py/Cargo.toml -o dist`; tests: `crates/spruce-vcs-py/run-tests.sh`.
The crate is not in the workspace's default members, so `cargo build` / `cargo test` do not need Python.

`journal_record(Step)` appends a step without agent hooks: the journal ref moves by compare-and-swap with retries
(any number of writers per session), the snapshot of `step.worktree` minus `step.exclude` is built in spruce's own
index (the user's index and branch are never touched), secrets are masked. In a usual SHA-1 repository a step
starts no git process: the snapshot is taken in process on spruce's own index (git's index format, git's ignore
rules), the objects are written straight into the object store and the journal ref is moved by its files; a sparse
worktree, attributes that convert files, `core.autocrlf` and the other cases spruce cannot be sure of go through git
as before (see CHANGELOG). About 4 ms median for a 2000-file repository on Linux (`cargo test -p
spruce-vcs-core --release --test journal_record -- --ignored --test-threads=1`); `journal_bench --cm` measures CM's
turn and call. Nothing is pushed until `journal_push()`, which follows the push policy. Data in `refs/spruce/*` carries a `format` number; older formats stay readable, and a newer one than
the library knows is an `Integrity` error.

## License

MIT, see [LICENSE](LICENSE). Changes between releases: [CHANGELOG.md](CHANGELOG.md).

## Roadmap

See `SPEC.md` (in Russian): Windows support. A validating server mode (server-side rules) is not planned for now:
see [Protecting main](#protecting-main). Done: `spruce verify` (and in CI: [docs/ci.md](docs/ci.md)),
deploy marks (`spruce mark`, `mark follow` / `watch`, in the viewer and from Python).

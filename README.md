# spruce

[![ci](https://github.com/bobuk/spruce-vcs/actions/workflows/ci.yml/badge.svg)](https://github.com/bobuk/spruce-vcs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/spruce-vcs.svg)](https://crates.io/crates/spruce-vcs)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Branch-as-task version control for AI agents, on top of plain git.**

You give a coding agent a task. It works on a branch of its own, in a folder of its own, and the task arrives on `main`
as one commit that says what was done and why. Every step the agent took on the way stays readable, and can be undone.

- **One branch is one task.** No staging, no commit messages on the way, no rebase: one squash commit on `main` per task.
- **Every step of the agent is recorded in git**: prompts, commands, replies and the files after each step. Go back to any
  of them, or ask `spruce why FILE:LINE` which prompt a line came from.
- **Several agents at once**, each in its own worktree, with warm build caches and a warning before their work collides.
- **You decide who lands.** People do, or agents you registered, after the project's checks.
- **Nothing but git.** The state lives in refs of your repository. Any git server will do, also a folder on your disk.

spruce is early and actively developed.

## What you need

- **macOS or Linux**, x86_64 or arm64.
- **Git 2.38 or newer**: `git --version`.
- **A coding agent that is installed and logged in.** spruce brings none, and no account for one. The walkthrough uses
  [Claude Code](https://code.claude.com/docs) (`claude` has to start in your terminal);
  [others work too](docs/privacy.md#what-is-recorded-of-each-agent).

## Install

<!-- quickstart: install -->
```sh
curl -fsSL -o install-spruce.sh https://raw.githubusercontent.com/bobuk/spruce-vcs/main/ci/install.sh
sh install-spruce.sh latest "$HOME/.local/bin"
export PATH="$HOME/.local/bin:$PATH"
spruce --version
```

This takes the newest release for your system, compares its checksum and puts one file, `spruce`, into `~/.local/bin`. The
`export` holds for this terminal: add the line to the profile of your shell.

Other ways: `brew install bobuk-io/tap/spruce`, or `cargo install spruce-vcs` with Rust 1.88 or newer, or `./install.sh` in
a checkout of this repository. [Shell completions](docs/commands.md#shell-completions) come with the first and the last.

## Five minutes

<!-- The marked blocks are run as they are by crates/spruce-vcs/tests/quickstart.rs and ci/quickstart_install_test.sh. -->

You make a small project with its server in a folder next to it, register the agent, give it one task, and find the result
on the server's `main`. Run the commands in one terminal, in an empty directory. Your part takes about five minutes. How
long the agent takes depends on its model and its provider: nobody can promise that.

### 1. Make a project and its server

Put your own name and address in. They end up in the commits.

<!-- quickstart: create -->
```sh
mkdir project
cd project
git init -q -b main
git config user.name "Your Name"
git config user.email "you@example.com"
spruce init --create-remote ../server.git
```

`server.git` is a bare git repository on your disk: it stands for GitHub or your own server. spruce put a first commit with
its settings, `.spruce/config.toml`, on its `main`.

### 2. Introduce yourself and the agent

This is the first task, and you do it yourself. The file says who may land on `main`: you, and Claude on your behalf. Use
the name and the address of step 1.

<!-- quickstart: people -->
```sh
spruce start --name setup "Set up spruce"
spruce agent install claude
printf '%s\n' '[[people]]
name = "Your Name"
email = "you@example.com"

[[people]]
name = "Claude"
email = "noreply@anthropic.com"
role = "agent"
on_behalf_of = "you@example.com"' > .spruce/people.toml
```

`spruce agent install` adds hooks, which record what the agent does, and instructions, which teach it this way of working.

### 3. Check, and land it

<!-- quickstart: doctor -->
```sh
spruce doctor
```

There should be no `blocker`. A `warning` comes with its reason and what to run
([what doctor checks](docs/commands.md#checking-everything-spruce-doctor)). Then land the task:

<!-- quickstart: setup -->
```sh
spruce finish --desc "Set up spruce and register the agent"
spruce merge setup
spruce status
```

`spruce finish` says that the task is ready, `spruce merge` puts it on `main`. `spruce status` now has a line that begins
with `landing: agent (Claude`.

### Before you start the agent: what leaves your computer

- **To the agent's provider**: your prompt, the files the agent reads and the output of its commands, as whenever you use
  it. That is between the agent and its provider; no setting of spruce changes it.
- **To your git server**: code, descriptions, names and addresses in commits. Here the server is a folder on your disk.
- **The journal**, with prompts, replies and copies of files, stays in this clone. Only a private repository on github.com
  gets it in full by default; every other server gets step numbers, kinds and times without any text. Where the server has
  all of a journal, the copy here goes 30 days after its tasks have ended; the history and the tokens stay
  ([Journals go away by themselves](docs/privacy.md#journals-go-away-by-themselves)).
- spruce itself has no server and sends no statistics.

What was sent cannot be taken back by a setting. Read [Journals and privacy](docs/privacy.md) before you use spruce with a
real project.

### 4. Give the agent a task

<!-- quickstart: task -->
```sh
spruce agent run --name hello 'Create hello.txt with the one line "Hello from spruce". The only check: grep -qx "Hello from spruce" hello.txt'
```

Claude Code opens in a worktree of its own, `../project-hello`. It may ask whether you trust the folder, and before it runs
commands: that is its own protection, and you answer. When it says that the task has landed, leave it with `/exit`.

### 5. Look at the server

<!-- quickstart: verify -->
```sh
spruce branch show hello
git --git-dir=../server.git show main:hello.txt
```

The first says `hello — merged` and who landed it, the second prints the file from the server's `main`:
`Hello from spruce`. That was all of it.

### Why it landed by itself, and what to do when it did not

`spruce init` allows landings by agents in a new project (`agent = true` in `.spruce/config.toml`), and in step 2 you
registered one. Both count only as they are on `main`, so no branch can let itself in. The instructions tell the agent to
commit, take in `main`, run the project's checks, run `spruce finish`, and then land exactly the commit it checked, in its own
name and on your behalf. `spruce finish`, a push or the end of a turn never land anything.

The agent stops and leaves the task open when a check fails that it cannot fix or run, when an approval is missing, or when
it is not registered. `spruce branch show hello` then says `open`, and the second command finds no file. Read what the agent
says, look at the work in `../project-hello`, and land it yourself:

<!-- quickstart: fallback -->
```sh
cd ../project-hello
spruce finish
cd ../project
spruce merge hello
```

Then look at the server again. To have people land everything, leave the agent out of `.spruce/people.toml`, or set
`agent = false`: [Landings by agents](docs/teamwork.md#landings-by-agents).

### In a project you have

```sh
spruce init --remote git@github.com:you/project.git
spruce agent install claude
spruce agent run "Add a health check endpoint"
spruce serve --open
```

`spruce init` asks for nothing else and leaves an existing `main` as it is. `spruce serve` shows branches, reviews and every
step of the agents in the browser.

## Reference

| Page | What is in it |
|---|---|
| [Commands](docs/commands.md) | Every command, exit codes, `--json`, spruce as a [Rust](docs/commands.md#using-spruce-as-a-library) and [Python](docs/commands.md#from-python) library |
| [Configuration](docs/configuration.md) | Every setting, path classes, merging lock files and [code by declarations](docs/configuration.md#code-merges-by-declarations) |
| [Journals and privacy](docs/privacy.md) | What is recorded, who gets it, how to keep it here, [when it goes away](docs/privacy.md#journals-go-away-by-themselves), [Safe mode](docs/privacy.md#safe-mode) |
| [Teamwork](docs/teamwork.md) | Tasks, reviews, who may land, [signed landings](docs/teamwork.md#signed-landings), protecting `main`, [parallel agents](docs/teamwork.md#worktrees-and-parallel-agents), the viewer and [The viewer from the network](docs/teamwork.md#the-viewer-from-the-network) |
| [GitHub](docs/github.md) | Pull requests, what `gh` is used for, rulesets, Actions |
| [Troubleshooting](docs/troubleshooting.md) | Conflicts, a locked key, no network, a full disk, undoing a landing, stepping back |
| [spruce in CI](docs/ci.md) | `spruce verify` and required checks |
| [JSON output](docs/json.md) | Every field, for programs |

Changes between releases: [CHANGELOG.md](CHANGELOG.md). Design and plans, in Russian: [SPEC.md](SPEC.md).

## License

MIT, see [LICENSE](LICENSE).

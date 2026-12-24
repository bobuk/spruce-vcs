# Security of spruce

Please report a security problem privately: open a
[security advisory](https://github.com/bobuk/spruce-vcs/security/advisories/new) in this repository. Do not
open a public issue for it.

spruce is a program on your computer on top of git. It has no server of its own and sends no
statistics. [docs/privacy.md](docs/privacy.md) says in detail what leaves the computer; this page says
what spruce trusts and what it protects.

## Trusted

- You, your user account, and every program that runs as you, the coding agent included. An agent can
  run any command you can. spruce does not isolate it.
- The git, the ssh and the `gh` you installed, and the project's git server as far as it keeps `main`.
- What you wrote into the personal config, `.git/spruce/config.toml`.

## Not trusted

- **What the project's files ask for.** Where journals go is read from the personal config only: a
  commit of somebody else must not choose it.
- **The config of a repository that is not yours.** `.spruce/config.toml` is committed with the code and can
  name commands that spruce runs: what it launches as the agent, and what prepares a new worktree. Read it
  before you start a task there, as you would read a Makefile.
- **A server that is public or cannot be asked.** It gets short metadata, never prompts or replies,
  unless you choose otherwise.
- **An agent's right to land.** Agents land only where the config on `main` allows it, and
  `spruce verify` checks every landing on `main` against `.spruce/people.toml`.
- **A page in your browser.** The viewer listens on 127.0.0.1 by default; its forms need a token and a
  request from the viewer's own page.

## What spruce does not promise

- **Rules for agents are no wall.** Someone who can push to `main` can go around spruce. Protect `main`
  on the server ([docs/teamwork.md](docs/teamwork.md)). `spruce verify` finds such a commit, it does not
  stop it.
- **`refs/spruce/*` and `refs/marks/*` cannot be protected on GitHub or GitLab.** Everybody who can push
  can change task records, reviews and marks there.
- **Masking is no proof.** `journal.redact` hides what looks like a secret. Snapshots keep files as they
  are. [Safe mode](docs/privacy.md#safe-mode) refuses what looks like a secret; it is off by default.
- **Nothing is encrypted by spruce.** Journals are as safe as the disk and the repository they are in.
- **What was sent stays sent.** A new setting takes nothing back.

## What counts as a security problem

Prompts, replies or snapshots get to a server that should have metadata only; a file of the project
sends journals to a place you did not choose, or makes spruce run a command that no setting names; safe mode lets a refused kind of file
through; `spruce verify` accepts a landing that the policy on `main` forbids; a page on another site
acts through the viewer.

An agent that you started and that reads your files is not one: that is how it works.

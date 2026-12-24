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
- What you wrote into the personal config, `.git/spruce/config.toml`, and the relay service you named in
  `~/.config/spruce/config.toml`.
- A phone you paired, as far as its code allowed: with `--allow act` it acts as you. And the page it loads from the blindrelay
  service: whoever runs the service could give it another one.

## Not trusted

- **An address for journals in the project's files.** The address of the journal repository,
  `journal.remote`, is read from the personal config only: a commit of somebody else must not choose it.
  It is the only journal setting with this rule, see the next item.
- **Other journal settings of the project.** The committed `.spruce/config.toml` can set `journal.push` and
  `journal.mode`. `push = "all"` there sends prompts and replies in full, also to a public or unknown
  server. (The line that `spruce init` wrote up to 0.9.2 does not count.) The same key in
  `.git/spruce/config.toml` wins. To be safe whatever the project says, set `journal.push` in that personal
  config, for example to `"metadata"` or `"none"` ([docs/privacy.md](docs/privacy.md#public-repositories)).
- **The config of a repository that is not yours.** `.spruce/config.toml` is committed with the code and can
  name commands that spruce runs: what it launches as the agent, and what prepares a new worktree. Read it
  before you start a task there, as you would read a Makefile.
- **A server that is public or cannot be asked.** It gets short metadata, never prompts or replies,
  unless `journal.push` says otherwise, in your config or in the project's.
- **An agent's right to land.** Agents land only where the config on `main` allows it, and
  `spruce verify` checks every landing on `main` against `.spruce/people.toml`.
- **A page in your browser.** The viewer listens on 127.0.0.1 by default; its forms need a token and a
  request from the viewer's own page.
- **The relay between the viewer and a phone.** It passes on what is encrypted from end to end. A request counts by the key of
  the paired device alone; no header and no address makes it another one, and it never counts as local. The access is off by
  default and managed at the computer only, and no file of a repository turns it on or names the service.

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

Prompts, replies or snapshots get to a server that should have metadata only by the settings in force; a
file of the project chooses the address of the journal repository, or makes spruce run a command that no
setting names; safe mode lets a refused kind of file through; `spruce verify` accepts a landing that the
policy on `main` forbids; a page on another site acts through the viewer; a device that is not paired, or was
revoked, gets a page through the relay, or one that may only read acts.

These are not, they work as documented: an agent that you started reads your files; `journal.push` or
`journal.mode` in the project's config counts where your personal config does not set it.

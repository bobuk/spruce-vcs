# Journals and privacy

What spruce records, who gets it, and how to keep it to yourself. In short: code goes to your git server, as with plain
git. Prompts, replies and copies of files stay in your clone, unless the server is a private repository on github.com or
you decide otherwise. What the agent sends to its model provider is not in spruce's hands. spruce has no server of its own
and sends no statistics.

## What can leave this computer

There are six kinds of data, each with recipients and settings of its own. **A setting only decides about what is sent
from then on**: what was sent stays where it is ([What was already sent](#what-was-already-sent)).

### Code and history

- **What**: commits with their files, messages, names and addresses; task branches with their names; on `main` one commit
  per task with its description and [trailers](teamwork.md#core-concepts), among them who wrote and who landed it.
- **Who gets it**: your git server, the remote `origin`, and everybody who can read the repository there.
- **When**: `spruce start` publishes the new branch; then `spruce push`, `finish` and `merge`, and **the end of every turn
  of an agent**, which commits every file git does not ignore and pushes it.
- **By default**: sent, to any server, private or public.
- **Restrict it**: `journal.checkpoint_on_stop = false` stops the commit and the push at the end of a turn. Put files that
  must not go into `.gitignore`. [Safe mode](#safe-mode) refuses what looks like a secret. `spruce push --dry-run` shows
  who would get what. No other setting of `[journal]` holds code back, and `records` does not either.

### Task records

- **What**: for each task its description, author, dates, reviews, conflicts and check results; marks; the lock table.
- **Who gets it**: the same git server, in refs of their own (`refs/spruce/branches/*`, `refs/spruce/marks/*`,
  `refs/spruce/locks/*`).
- **When**: with every command that changes a task, a mark or a lock.
- **By default**: as they are in a private repository on github.com. Everywhere else anonymous copies: that there is a task,
  its state and the commits, without names, texts and reviews. The **lock table** always goes as it is, with people, paths and
  reasons.
- **Restrict it**: `records = "local"` keeps all of them in this clone, and then the project's server gets no journal
  either. The other way round nothing is tied: `journal.push` and `journal.mode` change nothing about records
  ([each setting](#each-setting-and-what-the-server-gets)).

### Agent journals

- **What**: every prompt, reply, command with its output (cut to 16 KiB), the transcript, and **snapshots: complete copies
  of your files after each step**, uncommitted ones too.
- **Who gets it**: with `journal.mode = "normal"` the project's git server; with `"remote"` the journal repository you name,
  and never the project's server; with `"local"` nobody.
- **When**: with `spruce push`, `finish` and `merge`, at the end of every turn and of every session of an agent.
- **By default**: recorded in this clone. In full to a private repository on github.com. To every other server only the
  numbers, kinds and times of the steps, without any text. It goes from this clone 30 days after its tasks have ended, if
  the server has all of it, and from the server only if you ask for that; a summary without the contents stays
  ([Journals go away by themselves](#journals-go-away-by-themselves)).
- **Restrict it**: `journal.push = "metadata"` or `"none"`, `journal.mode = "local"`, or `journal.enabled = false` to record
  nothing at all. `journal.redact` (on) masks what looks like a token or a password; it is no proof, and files in snapshots
  are kept as they are, except those of [class `local`](configuration.md#path-classes), such as `.env`.

### GitHub data

- **What**: the question whether a repository is private; with `spruce pr`, pull requests: title, text, your comments, and
  threads on lines, and after a landing one comment with the commit on `main`. Never the journal. What others wrote there is brought into the task's record, with attachments.
- **Who gets it**: GitHub, under the login of your `gh`, and everybody who can read the pull request.
- **When**: the question right before records or journals go to a repository on github.com. The rest only with `spruce pr
  open`, `sync`, `reply` and `attach`, and when `spruce merge` lands a task that has a pull request, or its landing is
  reverted ([After the landing](github.md#after-the-landing)).
- **By default**: only the question. A server that is not github.com is never asked about.
- **Restrict it**: do not use `spruce pr`; `pr.close_after_merge = false` leaves pull requests alone after a landing. Without `gh` there is no question, and the repository counts as public. With
  `records = "local"` neither records nor journals go there, so nothing is asked, and a discussion brought here stays here.

### What the agent sends to its provider

- **What**: whatever the agent puts into a request: prompts, files it reads, output of commands. Also what spruce gives it:
  the instructions of `spruce agent install`, output of `spruce` commands it runs, and short notes from the hooks, for
  example that an edit would conflict with another open task, with the name of that task.
- **Who gets it**: the provider of the agent's model, such as Anthropic, OpenAI or Google, under your account there.
- **When**: in every turn, directly from the agent. It does not pass through spruce.
- **By default**: as the agent and your contract with the provider have it.
- **Restrict it**: in the agent and at the provider: what it may read, how long data is kept, whether it is used for training.
  **No setting of spruce changes this**, also not `records = "local"`, `journal.mode = "local"` or safe mode.
  `journal.warn_conflicts = false` leaves out the notes about conflicts.

### The viewer on a phone

- **What**: with [access from a phone](teamwork.md#the-viewer-on-a-phone), the pages a paired device opens: code, tasks, and
  the journal with every prompt and output, also of sessions kept only on this computer.
- **Who gets it**: the paired device, encrypted from end to end. The service in between learns that this computer and the device
  are connected, their network addresses, when, and how much is sent; not what, nor the names of repositories and devices.
  The device gets the name of this computer. Whoever runs the service also gives the phone the page that decrypts: use your own or
  one you trust.
- **When**: while access is on and a viewer runs, a connection to the service is open. Pages go when the device asks for them.
- **By default**: off. Nothing is sent and no address is looked up before `spruce serve relay enable`, nor after
  `spruce serve relay disable`.
- **Restrict it**: select only the repositories you need, make codes without `--allow act`, revoke a device you do not use. What a
  device has shown it may have kept: revoking takes nothing back. No setting of a repository turns this on or changes the
  service.

The key of this computer, the selected repositories, the paired devices with what they may do, and the codes that wait are in
one folder for you alone (mode 0700, its files 0600): `~/.local/state/spruce/relay`, on macOS
`~/Library/Application Support/spruce/relay`, or `$XDG_STATE_HOME/spruce/relay` where that is set. spruce refuses it when others can
open it or when it is inside a git repository. None of it goes into a repository, a journal, `spruce serve status` or
`spruce doctor`, and a code that an agent printed is masked in its journal. The folder is a secret like an ssh key: whoever has
it can pose as this computer. To forget all devices, turn the access off and delete it.

A command you let spruce run has traffic of its own: a new worktree may install packages (`uv`, `npm`, ... by
`worktree.rules`), and hooks and `worktree.prepare` do what you wrote there.

### Each setting, and what the server gets

Measured with a task by an agent, from its start to its landing. The settings are those of the personal config,
`.git/spruce/config.toml`; "server" is the project's `origin`.

<!-- privacy-table -->
| Server | Settings | Code | Task records | Journal |
|---|---|---|---|---|
| public or unknown | none | yes | anonymous | steps without text |
| public or unknown | `journal.push = "metadata"` | yes | anonymous | steps without text |
| public or unknown | `journal.push = "all"` | yes | anonymous | in full |
| public or unknown | `journal.push = "none"` | yes | anonymous | no |
| public or unknown | `journal.mode = "local"` | yes | anonymous | no |
| public or unknown | `journal.mode = "remote"` | yes | anonymous | no; in full to the journal repository |
| public or unknown | `records = "local"` | yes | no | no |
| private on github.com | none | yes | in full | in full |
| private on github.com | `journal.push = "metadata"` | yes | in full | steps without text |
| private on github.com | `journal.push = "none"` | yes | in full | no |
| private on github.com | `journal.mode = "local"` | yes | in full | no |
| private on github.com | `records = "local"` | yes | no | no |

In `normal` mode the commit on `main` has the id of the session (`Spruce-Journal: <id>`), also with `push = "none"`.

### What was already sent

Changing a setting retracts nothing. After `journal.push = "none"` the journals that were pushed before are still on the
server, and in every clone, fork, cache and backup made since. The same holds for records, code, pull requests, and what a
model provider has.

1. Change the setting first, in every clone that pushes, or the data comes back.
2. `spruce doctor` lists under `publications` what the server has, and names the commands that delete it there. It deletes
   nothing by itself.
3. Run them. Ask the host to purge what it keeps, and revoke every credential that was in it: treat it as known.

More under [Public repositories](#public-repositories), and for secrets in code under
[When a secret got out](#when-a-secret-got-out).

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
| What is left of journals [pruned there](#journals-go-away-by-themselves) | full summaries: names, tokens | with `push = "all"` full ones, else anonymous |
| Task records and marks | as they are | anonymous copies, always |
| Lock table | as it is | as it is: people, branches, paths, reasons |
| Branches, commits, trailers, authors, files | ordinary git | ordinary git, unchanged |

A command that publishes to a public or unknown remote says so in one line on stderr, with what goes there; with
`--json`, stdout stays one JSON document, and its field `publication` has the same
([docs/json.md](json.md)).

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
[path owners](teamwork.md#path-owners-spruceowners) ask for is therefore counted in the clone that lands: approvals given there, and
those of the pull request (`spruce pr sync`). In another clone, also in CI, `spruce verify` has no reviews to look at and
reports landings of protected files as `owner_evidence_missing`: run it in the clone that landed them.

Results of [checks](ci.md#results-of-checks) are not in the copies either: `merge.required_checks` counts what was recorded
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
marks and summaries, and the lock table: how many, which refs, and the command that takes the unsafe ones away. It tells an
empty remote from one it cannot reach. A copy counts as safe once all of its history was looked at; what could not be read in time is
counted as the worse kind, and no command names it. It never deletes anything there, with `--fix` neither, and does not put
such a command among the ones it recommends to run next: run it yourself, for example

```sh
git push origin --delete refs/spruce/journal/<session> refs/spruce/branches/<branch>
```

This cannot guarantee that the data is gone: a server may keep the objects and serve them by id, and forks, caches,
backups and every clone made before have them. Ask the host to purge them, and revoke each credential that was published.
Your clone keeps its full records and the journals it has. One that [went from here](#journals-go-away-by-themselves) may
have its only full copy on the server: `doctor` tells how many are not in this clone, with the `git fetch` that brings them.

## Where journals are kept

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
contents, its snapshot. The queue is checked and masked like the journal itself, never sent and never pruned: a session
with a waiting step stays. A step that not even the queue takes is lost, and says so: `spruce journal` and
`spruce doctor` count the pending and the skipped steps of each source,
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

## Journals go away by themselves

`spruce status`, `start`, `commit` and `spruce serve` look at most once an hour per clone (all its worktrees together)
whether it is time, and leave the work to a background `spruce journal prune --auto`: never slower, never failing. A
session goes only when all of this holds:

- it has at least one task, and all of them are merged or closed. An open, unknown or missing task keeps all of it, and so
  do `--keep`, a step that waits in the queue, and anything that cannot be read;
- it has been idle for `journal.prune_after`, or the journals take more than `journal.prune_max_bytes`. The age is
  applied first, then the sessions idle for longest go until the rest fits. The limit is **soft**: what must stay stays,
  also when it is over the limit;
- **a complete copy is on the server**, in `normal` and `remote` mode: the server is asked at that moment, and has every
  step this clone has. A copy that was only seen there once is not enough, nor is a public one; when the server does not
  answer, nothing goes. So nothing goes by itself where only metadata or nothing is sent, which is what a public or
  unknown remote gets unless you chose otherwise ([Public repositories](#public-repositories)): the only full copy is here.
  A full journal that is still on such a server is no backup, and deleting it there takes none away here.
  In `local` mode there is no other copy either: only `journal.prune_local = true` lets the background delete.

The server's journals are left alone unless `journal.prune_remote_after` or `journal.prune_remote_max_bytes` is set. Then
those go which are exactly as they were judged; when anybody added a step meanwhile, the whole deletion is refused. A
server must have a summary before it loses the journal: both are one atomic push. What was pruned there is not sent again,
in full or as metadata, unless the session goes on. Other sources than the active one are never touched.

**What stays.** Before a journal goes, a small summary is written, and if that fails the journal stays. It has the
session's tasks, its tokens by model, task and time, and which step wrote which line of those tasks (as short hashes;
files over 1 MB are left out): no prompts, replies, commands, file contents or snapshots. It is in
`.git/spruce/journal-summaries/`, and for what was deleted on a server in its ref `refs/spruce/summaries/journal`, which
every clone gets and keeps. So `spruce usage`, `log` and `branch list --all` say what they said before, and `spruce why
FILE:LINE` still names the task and the step, with a note that the details were removed. `spruce restore --step` and
`journal show` of such a session are gone for good, unless a full copy is fetched again; nothing counts twice then.

The names of tasks and files in a summary are for those who may read the journals. A server that gets only metadata gets
an anonymous summary, `refs/spruce/summaries/journal-meta`: identifiers, times and numbers of steps, with no tokens, files
or lines. The full one is written in the clone that prunes, before the journal goes from there.

```sh
spruce journal prune --auto --dry-run     # what would go now, what stays and why, and the bytes
spruce doctor                             # what the journals take, and the last prune
cat .git/spruce/journal-prune.log         # every prune, one JSON line: date, source, sessions, reasons, bytes, outcome
```

In `normal` and `remote` mode journals are git objects. What a prune frees is an estimate: git gives the room back when it
collects garbage (`git gc`, by default two weeks later), and not while something else refers to the objects, as the
clone's memory of the server's copy (`refs/spruce/remotes/...`) does as long as the server has it.

By hand, `spruce journal prune --older-than 30d` needs neither a copy on the server nor `prune_local`, and also takes
sessions without a task: naming it is the permission. `--remote` deletes on the server, `--journal-source` in another
source. The rest of the protection is the same.

## Nothing of spruce leaves my computer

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
Branches and `main` are pushed as before, with the same commit messages and [trailers](teamwork.md#core-concepts) as before: a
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

## Bringing journals to another computer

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

## What is recorded of each agent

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
| `path/secret-file` | Names that hold secrets: `.env`, `*.pem`, `id_rsa`, `.npmrc`, `.aws/`, `.ssh/`, ... (the pattern `secret` of the [path classes](configuration.md#path-classes); `.env.example` and the like are fine). The project can let one ordinary `*.env` file through [by its exact path](#an-env-file-that-holds-no-secrets) |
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

### An `.env` file that holds no secrets

Some projects keep settings that are no secret, such as a version number, in a file called `release.env`. A rule in
`[paths]` of the project's own `.spruce/config.toml` that says of exactly this file that it is `source` lets its **name**
through. It names no hash, so the file may change:

```toml
[paths]
rules = [
  "source /release.env",        # this file at the root, and no other
  "source /deploy/version.env", # this one in deploy/
]
```

| Rule | What it lets through |
|---|---|
| `source /release.env` | `release.env` at the root; not `deploy/release.env`, not `Release.env` |
| `source *.env`, `source /*.env` | nothing: a pattern is not one file |
| `source config/`, `source /config/` | nothing: a folder is not one file |
| `source release.env` | nothing: without the `/` at the start it is any `release.env` |
| `source /./release.env`, `source //release.env` | nothing: not the path as git has it |
| `source secret` | nothing |
| `source /.env`, `source /.env.prod`, `source /server.pem`, `source /.ssh/x.env` | nothing: these names are always refused |

- **Only the name is let through.** The content, the format and the size of the file are looked at as before, each time.
  A change that adds the rule together with a token or a private key in the file is refused.
- **Only for names that end in `.env`** and match nothing else on the list of secret names. `.env`, `.env.*`, keys, key
  stores, credential files and everything below `.aws/`, `.ssh/` and `.gnupg/` stay refused, in capitals too. For them there
  is `[[safe_exceptions]]`, for one content.
- **The rule must decide.** As for every [path class](configuration.md#path-classes) the first rule that matches wins: with
  `hidden *.env` or `source *.env` before it, the exact rule lets nothing through, nor does it below a folder whose class is not
  `source`. `local` rules and `[[safe_rules.paths]]` refuse the file as ever.
- **Only the project can say it.** A rule in the personal config alone, a built-in rule, or that git tracks the file
  already lets nothing through, nor does a `.spruce/config.toml` that is a link to another file. A personal `paths.rules` replaces
  the project's list, so it can take the permission away.
- **The rules of now count, for the past too.** `--history` and the look at old commits before a push go by the config in
  the worktree now, not by the one each commit had: with the rule, old commits with a clean `release.env` pass; without it
  they are refused again. A secret in an old version of the file is found either way.

`spruce safe check` and `--history` list every file such a rule let through, with the rule and its config file, apart from
the findings and without changing `clean` (`safe.source_exemptions` [in `--json`](json.md#spruce-safe-check---history)).

The rule counts as soon as it is in the file, committed or not, and spruce cannot prove who wrote it: a person, an agent
and a merged branch look the same. What shows a new one is the diff of the config, so review it as you would review code:

```sh
git diff origin/main -- .spruce/config.toml                 # what this branch changes, not committed yet too
git log -p -S 'source /release.env' -- .spruce/config.toml  # the commits that added or removed the rule
```

(Where main is a local branch, `main` stands for `origin/main`.) The author git names there is what the commit says, no proof either. Where that matters, let
[path owners](teamwork.md#path-owners-spruceowners) approve changes of `.spruce/config.toml`.

### What cannot be inspected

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
`rule`, `revision`, `source`, `remediation`), `safe.failures`, `safe.source_exemptions` (`path`, `rule`, `config`: files whose
[names a rule of the project lets through](#an-env-file-that-holds-no-secrets)), and what the check cost
([every field](json.md#spruce-safe-check---history)).

Clean results are remembered in `<git dir>/spruce/safe/` as hashes, never contents, and only for the same policy and
version of the rules; names and exceptions are judged every time.

### When a secret got out

A check finds; it does not delete objects, rewrite history or revoke credentials. When it finds a secret in the history:

1. Revoke the credential and make a new one. Do this first: whoever fetched it has it.
2. Rewrite the history that holds it (`git filter-repo`), push that, and have the others clone again; ask the host to
   drop what it keeps (pull requests, forks, caches). Journals keep it too: `spruce journal prune` deletes sessions
   (`--remote`: where they were pushed as well; `--journal-source ID`: in another source, `source` of the finding).
   The summary a prune leaves has names of tasks and files, tokens and hashes, no contents.
3. Remove what is left here: `git reflog expire --expire=now --all && git gc --prune=now`.
4. `spruce safe check --history` again.

### What it does not do

It guards what goes through spruce, and is a net, not a proof:

- **Plain git goes past it.** `git commit` and `git push` typed by a person, run by an agent, by git hooks or by other
  programs are not checked. The next spruce push or landing of that branch is, and so is `spruce safe check --history`;
  a rule everyone must follow needs a check on the server or in CI.
- **Agents and hooks can do anything their user can**: send a file elsewhere, print it, call git. Safe mode passes on to
  the processes spruce starts, and holds for the spruce commands they run, nothing more.
- **Whoever may change the config may change the policy.** An agent that edits `.spruce/config.toml` can add an exception,
  or a [rule for an `.env` file](#an-env-file-that-holds-no-secrets), and spruce cannot tell who wrote it:
  review changes to that file, and put `safe = true` into the personal config where a branch must not turn it off.
- **What comes in is not checked**: `fetch`, `clone` and the pull request heads spruce fetches store what others
  published. It is looked at when spruce is about to publish or land it.
- **A secret it does not recognise passes**: an unusual format, a password in prose, one split over several files, text in
  a picture, steganography, encrypted or encoded data. Archives are refused, not opened.
- `spruce doctor` only warns about tracked files with secret names. `journal.redact` masks what the journal records, with
  safe mode off as well; in safe mode the original is looked at before anything is masked, and the step is refused, so
  that the secret is dealt with instead of hidden.

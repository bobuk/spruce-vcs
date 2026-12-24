# Teamwork

How people and agents work on one repository with spruce: what a task is, how it is reviewed, who may land it, how to
protect `main`, how several agents work side by side, and the viewer. The commands are in [Commands](commands.md), the
settings in [Configuration](configuration.md).

## A task from start to end

By an agent, in a worktree of its own:

```sh
spruce agent run "Add a health check endpoint"       # you watch it work
spruce agent run --detach "Fix flaky login test"     # in the background; the log is in the worktree's git folder
spruce worktree                                      # which agents work where
spruce serve --open                                  # branches, diffs and every step, in the browser
spruce merge --dry-run add-a-health-check-endpoint   # may it land, and does it merge cleanly
spruce merge add-a-health-check-endpoint             # unless the agent landed it itself
```

By hand it is the same without the first line:

```sh
spruce start "Add a health check endpoint"
spruce commit                                        # everything, no message, as often as you like
spruce pull                                          # main as it is now, into the branch
spruce finish --desc "Add /health for the load balancer"
spruce merge
```

`spruce agent install claude --global` sets the hooks up once for all your projects with spruce.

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
the branch and deletes `refs/heads/<branch>` (not when it is the source of a [pull
request](github.md#after-the-landing), which GitHub would close without a word). Agents publish; a human runs `spruce merge`, or, where main allows it, a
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
kept](privacy.md#where-journals-are-kept)).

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
records and marks instead, under names like `task-<id>`: see [Public repositories](privacy.md#public-repositories).

A record written here that the remote has not taken (a refused push, no network) stays through every fetch and goes out
with the next `spruce push` that succeeds; `spruce status` and `spruce doctor` say how many wait. When a record was changed
here and on the remote, both versions are kept, neither is sent, and `spruce records` shows how to decide.

## Reviewing and landing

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
a line number, and [GitHub PRs](github.md#github-pull-requests) of a task take part with `spruce pr sync`.

- **A thread stays on its lines.** Each read looks up where they are now: through insertions and deletions around them,
  renames, and moves of the block with its text. Lines that changed or are gone, or could be in two places, make the thread
  `outdated`: it shows the commit, the lines and the text it was made on, and can be answered as before.
- **`--request-fix` blocks the landing** (`changes_requested` in the [merge policy](#merge-policy)) until that thread is
  resolved. A push, `spruce ready`, an approval, a reply, or lines that are gone do not end it. Every other thread never
  blocks. Anybody who can review can resolve; who did is kept.
- `spruce status` lists the threads nobody resolved, with their ids and where they are, so an agent finds them.
- Threads are kept in `review.toml` with the rest of the review, and travel with it: a remote that is
  [public or unknown](privacy.md#public-repositories) does not get them. A spruce before this version drops them from the record when it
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
  ([docs/ci.md](ci.md#results-of-checks)); spruce runs nothing by itself, and what GitHub shows on a PR does not count.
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
commit on `main`, for everyone who can read it; [public copies](privacy.md#public-repositories) of the task's record name neither
the agent nor its sponsor.) verify judges each landing by the [policy as it was right before it](#how-the-policy-changes), so a
permission taken back later does not make old landings wrong, and one given later does not make them right.

**What the agent does.** The installed instructions (Claude Code, Codex, Gemini CLI, Cursor and the others) have it read
`landing` in `spruce --json status` at every task, so one `--global` installation serves projects with different rules:

- `manual`: it checks its work, runs `spruce finish` and stops;
- `agent`: it reads the review, commits, pulls main, runs the project's checks, `spruce finish --desc-file`, lands the
  checked commit, and says so only when `main` has it. After a failed check, a conflict or a requested change it fixes
  that and checks everything again; when an approval or a decision is missing, or a check cannot run where it works, it
  stops with the task open.

**spruce runs no checks for a landing**: the agent runs what the project says, and answers for it with its sponsor. To have
it on record, name the checks in [`merge.required_checks`](ci.md#required-checks): then nothing lands without a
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
count any more, how many are missing, who may give them, and `spruce review <task> --approve`. In `--json` that is
`path_owners` ([docs/json.md](json.md#path-owners)). A stack is checked whole, each branch on `main` as the ones below it
will leave it, before the first one lands; `spruce status` of a stacked branch also goes by rules that only an open
branch below it brings, pulled or not.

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
with plain git, a program that did not ask, or a clone of a remote that gets [no reviews](privacy.md#public-repositories)), and
never by what is approved later. Landings from before the file are fine.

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
Landings from before main's first `people.toml` are judged by the local file. Where there is none, nobody judges people
and other programs, but a landing with `spruce merge --agent` is `unknown_lander`, the one that brings the file included:
an agent has to be registered on main before it lands. So when a project moves its list from the local file to main, verify
in other clones reports what agents landed until then: accept those landings in `.spruce/verify.toml`.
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
something that does, for example `git commit-tree -S` and `spruce branch merged` (above).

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
  at that commit yourself. An agent cannot be the one to land it: nobody had registered it (`unknown_lander`), and its list
  does not count.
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

## Protecting main

spruce enforces its rules in the client. GitHub or GitLab do not know them: whoever can push `main` can skip
`spruce merge` with a plain `git push`. There is no server mode; three things together cover it:

1. **Only people can update `main`.** Agents get credentials that push branches and `refs/spruce/*`, but not `main`. (To
   [let an agent land](#landings-by-agents), its credentials must be able to push `main`: put it on the bypass list
   below, and know that spruce's rules then hold for it by agreement and in verify, not on the server.)
2. **`spruce verify` in CI** checks the rest: every commit on `main` is a landing with matching metadata, landed by a
   person from `.spruce/people.toml` or by an agent main allowed, protected files approved by their
   [owners](#path-owners-spruceowners), and marks moved only forward. A GitHub Action and a GitLab CI job:
   [docs/ci.md](ci.md).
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
journal stay (the journal has [a rule of its own](privacy.md#journals-go-away-by-themselves)). Worktrees another program
made (CM's, say) and the main worktree are never touched.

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
tracks files there (`journal.snapshot_ignore` changes the list), and everything the [path classes](configuration.md#path-classes) leave out.
git's fsmonitor keeps `status` and journal snapshots cheap. Journal state is per worktree, so hooks of parallel agents
do not race; branch metadata is updated with compare-and-swap pushes and retried.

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

## The viewer

`spruce serve` starts a web viewer (plain HTML and CSS, no JavaScript, no dependencies) at
`http://127.0.0.1:7420/` (the next free port if that one is taken). Pages are rendered from git on every request, and
the remote is fetched every 30 s (`--fetch-interval`, `0` = never). One viewer runs per repository;
`spruce serve status` / `spruce serve stop` manage it.

Links that stay valid, for tools to point at: `/branch/<name>`, `/journal/<session>`, `/journal/<session>/<n>`,
`/why/<path>?line=<n>`, `/commit/<sha>`, `/mark/<name>`, `/branch/<name>?thread=<id>` (older `/session/…` and `/why?path=…` links still work). The `--json` output of
`status`, `branch list`, `journal`, `log`, `why` and `serve` is documented field by field in
[docs/json.md](json.md); fields are only ever added.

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

### The viewer on a phone

The same pages on a phone, or in a browser on another computer, without a port that is open to the network, a proxy or a
certificate. The viewer connects to a [blindrelay](https://github.com/bobuk/blindrelay) service; the phone opens the web page of
that service and is paired with a code. Everything between the two is encrypted from end to end: **the service passes on what
it cannot read**. It is off until you turn it on.

1. Write the address of the service into [your personal settings](configuration.md#your-personal-settings). It is yours or that
   of someone you trust with the page the phone loads; it has to give out the shell of blindrelay built with the prefix
   `spruce1` ([how](https://github.com/bobuk/blindrelay#your-words-and-your-prefix)), on a host name of its own.
2. Turn the access on, choose the repositories and start their viewers:

   ```sh
   spruce serve relay enable
   spruce serve relay add ~/src/app ~/src/site
   cd ~/src/app && spruce serve
   ```

3. Make a code, open the address of the service on the phone, and give it the code:

   ```sh
   spruce serve relay pair                 # the device may read
   spruce serve relay pair --allow act     # … and act as you
   ```

The page **Phone** («Доступ с телефона») in the menu of the viewer does all of this too. It is there for who sits at this
computer: not for visitors from the network, logged in or not, and not for the phone.

- **One connection for all repositories.** The phone starts with their list; every page names its repository and has the link
  **Repositories** back to the list. A repository is there while its viewer runs. What you did not select, or removed, is
  not there, through old links either.
- **A device reads, unless its code was made with `--allow act`.** Then it comments, requests changes, approves, merges,
  closes, reopens and forks, and the records name you: give such a code to your own phone only. Nobody acts in a repository
  while a viewer of it, in whichever worktree, runs with `--read-only`. `--public-read` gives a device nothing.
- **A code is a key.** It works once and for 10 minutes, and whoever has it first is let in. It is shown to you and never put
  into an address. Do not send it through a chat, and do not make one from the session of an agent.
- **A phone is lost**: `spruce serve relay devices` shows the paired ones, `spruce serve relay revoke ID` ends its open pages
  and lets it in no more. The others stay.
- **Off again**: `spruce serve relay disable` closes the connection and kills the codes nobody used. After the next `enable` the
  paired devices are back, each with what it was allowed; the revoked ones are not.
- **No service, no loss**: at this computer the viewer works as always. `spruce serve relay status` and the page **Phone** say
  how the connection is and what is wrong.

What the service learns, and where the keys are: [Journals and privacy](privacy.md#the-viewer-on-a-phone).

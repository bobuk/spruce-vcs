# Troubleshooting

<!-- The marked blocks are run and compared by crates/spruce-vcs/tests/quickstart/recovery.rs. -->

Start with `spruce doctor`. It changes and sends nothing, and says of each thing whether it is `ok`, a `warning` or a
`blocker`, why, and what to run ([all its checks](commands.md#checking-everything-spruce-doctor)). It looks at what the work
depends on, not at the work itself: of a conflict or a wrong change it knows nothing, and `spruce status` is where to look.

| You see | Go to |
|---|---|
| `committed with markers`, `conflicts with main`, exit code 5 | [A merge conflict](#a-merge-conflict) |
| `failed to write commit object`, a question for a passphrase | [A locked signing key](#a-locked-signing-key) |
| `Could not resolve hostname`, exit code 6 | [No network](#no-network) |
| `No space left on device`, `a journal step waits to be written` | [A full disk](#a-full-disk) |
| A task landed and was wrong | [Undoing a landing](#undoing-a-landing) |
| An agent went the wrong way, in a task that is still open | [Stepping back in a task](#stepping-back-in-a-task) |

## Four ways to undo

They differ in what they put back, and in what can be lost. **When in doubt, run `spruce commit` first**: what is
committed can be found again.

| Command | Puts back | Later work | What can be lost |
|---|---|---|---|
| `spruce revert TASK` | one landed task, through a new task `revert-TASK` that lands like any other | stays | nothing. Uncommitted changes get into the new task's commit: commit or remove them before |
| `spruce undo --step N` | what step N of an agent changed, in the files here | stays; where it touched the same lines, conflict markers | nothing: the files as they were are a step in the journal |
| `spruce restore --step N` | **all files** as they were after step N | **goes too**, also files made later and your own edits | nothing that the journal keeps: the files as they were become a step first. Files it never keeps (`.env`, keys and other [`local` paths](configuration.md#path-classes)) are **deleted for good when git does not ignore them** |
| `spruce op undo` | the last spruce command: its branches and tasks | must not be there: refused when a branch moved since | undoing a `commit` takes the files of that commit out of the folder too, and undoing a `start` deletes the branch, here and on the server. `spruce op undo` once more brings both back |

- `spruce op undo` of a **landing** does not wait for you: it lands the opposite change on the server's `main` at once and
  opens the task again. Use `spruce revert` when somebody should look first.
- The GitHub pull request of a landing that is undone stays closed. spruce corrects [its own
  comment](github.md#after-the-landing) there; whether to open the pull request again is up to you.
- `spruce restore PATH`, without `--step`, throws away the uncommitted changes of that file. Nothing keeps them.

## A merge conflict

**You see** this from `spruce pull`, which still ends with 0. The merge is committed, with both versions in the file:

<!-- recovery: conflict symptom -->
```text
merged main with 1 conflicted file(s), committed with markers: greeting.txt
```

`spruce finish` then refuses with exit code 5, and so does `spruce merge` of a task that was not pulled first:

<!-- recovery: conflict symptom-merge -->
```text
error: ... conflicts with main
  conflict: greeting.txt
```

**Doctor** has nothing to say about a conflict: the repository is healthy. When code files conflict often, see whether
spruce's merge driver is installed:

<!-- recovery: conflict doctor -->
```text
ok       driver.code [repository] installed
```

**Recover.** In the folder of the task:

<!-- recovery: conflict look -->
```sh
spruce pull
spruce status
spruce conflict explain
```

The last one tells which task each side comes from and what it was for. (`spruce conflict status` says `no conflicts` here:
it is for merges that git has not finished.) Edit the file, so that it does what both sides want, and remove the lines with
`<<<<<<<`, `=======` and `>>>>>>>`. Then:

<!-- recovery: conflict fix -->
```sh
spruce resolve greeting.txt
spruce finish
```

To give up instead, leave the task as it is: nothing of it is on `main`.

**Check** that no conflict is left and that the task can land:

<!-- recovery: conflict check -->
```sh
spruce status
spruce merge --dry-run
```

<!-- recovery: conflict result -->
```text
... ready
... merges cleanly ...
```

## A locked signing key

When git signs your commits (`commit.gpgsign`) and the key has a passphrase, spruce has nobody to ask for it.

**You see** the end of `spruce commit` or of an agent's turn, exit code 1:

<!-- recovery: key symptom -->
```text
fatal: failed to write commit object
```

**Doctor** says so without signing anything:

<!-- recovery: key doctor -->
```text
warning  signing [repository] locked
    $ ssh-add ...
```

**Recover.** Nothing is lost: the changes are in your files. Unlock the key as doctor says, in the terminal where you work
or where the agent runs, and repeat the command. For an ssh key:

<!-- recovery: key fix -->
```sh
ssh-add ~/.ssh/id_ed25519
spruce commit
```

It asks for the passphrase once, and the key stays unlocked until `ssh-agent` ends. For a GnuPG key, sign anything once, for
example `echo | gpg --clearsign`. `--no-verify`, which the message mentions, is about hooks and does not help here. Do not
turn signing off for this: a server that demands signed commits would refuse the branch.

**Check**:

<!-- recovery: key check -->
```sh
spruce doctor
git cat-file commit HEAD
```

<!-- recovery: key result -->
```text
ok       signing [repository] ready
gpgsig -----BEGIN SSH SIGNATURE-----
```

(The commit a landing makes on `main` is not signed, whether the key is unlocked or not. When `.spruce/people.toml` has your
`signing_key`, `spruce verify` therefore reports what you land with `spruce merge` (`signature_missing`):
[Signed landings](teamwork.md#signed-landings) says what to land with instead.)

## No network

**You see** exit code 6 from `spruce push`, `finish` or `merge`, with the words of git or ssh:

<!-- recovery: network symptom -->
```text
error: ssh: Could not resolve hostname ...
fatal: Could not read from remote repository.
```

**Doctor** tells apart whether the server is not reached (`offline`, `timeout`), does not let you in (`not_authorized`), or
has no such repository (`missing`). It ends with 6 too when that is all that is wrong:

<!-- recovery: network doctor -->
```text
blocker  remote.project [repository] offline
    $ git ls-remote origin HEAD
```

**Recover.** Go on working. `spruce commit`, `status`, `diff` and the journal need no network, and `spruce start` makes a
task that is published later:

<!-- recovery: network offline -->
```sh
spruce commit
spruce status
```

Nothing is half done: a landing is one push, it arrived or it did not. When the server is back, repeat the command that
failed:

<!-- recovery: network fix -->
```sh
git ls-remote origin HEAD
spruce finish
```

For `not_authorized` log in again (`ssh-add`, `gh auth login`) and do the same.

**Check**:

<!-- recovery: network check -->
```sh
spruce doctor
spruce status
```

<!-- recovery: network result -->
```text
ok       remote.project [repository] reachable
... ready
```

`status` no longer says `unpushed`.

## A full disk

**You see** git's `No space left on device`, or, while an agent works on, this warning:

<!-- recovery: disk symptom -->
```text
... a journal step waits to be written (no space left on the disk; ...): the next spruce command does it
```

**Doctor** says which disk, and how many steps wait:

<!-- recovery: disk doctor -->
```text
blocker  disk.git [repository] full
    $ df -h ...
blocker  disk.journal [repository] full
warning  journal.queue [repository] waiting
    ... 1 pending, 0 skipped
```

**Recover.** Stop the agents first, so that nothing more is written. Do not delete anything in `.git`: the steps that wait
are there too. See what spruce could remove; these only list it:

<!-- recovery: disk look -->
```sh
spruce worktree prune --dry-run
spruce journal prune --dry-run
spruce journal stats
```

`spruce worktree prune` without `--dry-run` removes folders of landed and closed tasks, most of it build output, and keeps
those with work that is not saved. `spruce journal prune` deletes the journals of finished work for good; the history and
the tokens stay ([what stays](privacy.md#journals-go-away-by-themselves)), and git gives the room back with its next
`git gc`. `journal.prune_max_bytes` holds them to a size from then on. Or make room elsewhere. Then repeat the command that failed, and let any spruce command write what waits:

<!-- recovery: disk fix -->
```sh
spruce commit
spruce journal
```

**Check**:

<!-- recovery: disk check -->
```sh
spruce doctor
```

<!-- recovery: disk result -->
```text
ok       disk.git [repository] enough
ok       journal.queue [repository] empty: no step waits to be written
```

`skipped` steps there are those that could not be kept even in the queue: they are lost, the code is not.

## Undoing a landing

**You see** on `main` a task that should not be there. `spruce log` names it in brackets:

<!-- recovery: landing symptom -->
```text
... [shout] ...
```

**Doctor** finds nothing: a wrong change is no fault of the repository. It helps when the undoing cannot be published
(`remote.project`):

<!-- recovery: landing doctor -->
```text
ok       remote.project [repository] reachable
```

**Recover.** `main` is never rewound. The opposite change lands as a task of its own, checked and approved like any other.
Begin without uncommitted changes, they would get into it:

<!-- recovery: landing fix -->
```sh
git status --short
spruce revert shout
spruce diff --branch
```

`spruce revert` lands nothing yet. When later work touched the same lines it ends with 5 and the conflict is in the files:
`spruce conflict status` lists them; edit them and run `spruce commit`. Run the project's checks, then:

<!-- recovery: landing land -->
```sh
spruce finish
spruce merge revert-shout
```

To drop it instead: `spruce close revert-shout`.

**Check** that the file on `main` is right and that both landings are in order:

<!-- recovery: landing check -->
```sh
spruce cat main:greeting.txt
spruce log -n 2
spruce verify
```

<!-- recovery: landing result -->
```text
hello
... [revert-shout] ...
... [shout] ...
... no violations
```

## Stepping back in a task

**You see** that an agent did something wrong some steps ago, in a task that has not landed. `spruce journal` lists the steps;
those that changed files have a dot:

<!-- recovery: step symptom -->
```text
   1 ... write greeting
   2 ... shout
   3 ... write farewell
```

**Doctor** tells whether the journal has every step. With `skipped` or missing steps you may not get to each point:

<!-- recovery: step doctor -->
```text
ok       journal.mode [repository] normal
ok       journal.queue [repository] empty
```

**Recover.** Stop the agent first. To take back only what one step did, and keep what came after it:

<!-- recovery: step undo -->
```sh
spruce journal diff 2
spruce undo --step 2 --dry-run
spruce undo --step 2
```

To go back to a point and drop everything after it, your own edits too:

<!-- recovery: step restore -->
```sh
spruce commit
spruce restore --step 1
```

Before that, copy away a `.env` or key file that git does not ignore: it is deleted, and the journal has no copy. Both
commands print the one that takes them back, such as `spruce restore --step 5   # undo`. Neither changes `main` or
anything on the server.

**Check** the files, then keep the result:

<!-- recovery: step check -->
```sh
spruce diff
spruce commit
spruce status
```

<!-- recovery: step result -->
```text
checkpoint ...
```

## Still stuck

`.git/spruce/hook.log` has what hooks could not tell the agent. `spruce op log` shows what every command did to the branches.
Report a problem at <https://github.com/bobuk/spruce-vcs/issues>, with the output of `spruce doctor`: it has no contents of
files, keys or logins, but names of paths and servers, so read it before you post it.

# Commands

Every command of `spruce`, its exit codes and its JSON output, and spruce as a library. New here? Start with the
[five minutes](../README.md#five-minutes). The words used here (task, checkpoint, journal, landing) are explained in
[Core concepts](teamwork.md#core-concepts). `spruce <command> --help` has every option.

## Other ways to install

The short way is in the [README](../README.md#install). Each of these gives the same `spruce`; it needs git 2.38 or newer
(`git merge-tree --write-tree`).

- **Homebrew**, on macOS or Linux, with shell completions: `brew install bobuk-io/tap/spruce`. If Homebrew asks you to trust
  the formula, run `brew trust --formula bobuk-io/tap/spruce` and install again.
- **An archive** of a [release](https://github.com/bobuk/spruce-vcs/releases), for Linux and macOS on x86_64 and arm64:
  unpack it and put `spruce` into a folder of your `PATH`.
- **Cargo**, with Rust 1.88 or newer: `cargo install spruce-vcs`. (The name `spruce` is taken on crates.io; the command is
  `spruce`.)
- **A checkout**, with shell completions: `./install.sh` builds a release binary and puts it into
  `${PREFIX:-$HOME/.local}/bin`, completions for bash, zsh and fish under `$PREFIX/share`. `--no-completions` leaves those out.

`spruce --version` tells the version and the commit it was built from.

## Shell completions

`install.sh` installs them for you; to do it by hand:

```sh
spruce completions bash > ~/.local/share/bash-completion/completions/spruce
spruce completions zsh  > ~/.zfunc/_spruce        # with fpath=(~/.zfunc $fpath) before compinit
spruce completions fish > ~/.config/fish/completions/spruce.fish
```

`elvish` and `powershell` are supported too.

## Command reference

Every command accepts `--json`.

### Setup

| Command | What it does |
|---|---|
| `spruce init [PATH] [--remote URL \| --create-remote PATH] [--local-main] [--no-lock-driver]`, also `spruce setup` | Set up spruce in a directory (runs `git init` if needed) and add the refspecs of journals. Says who can read the remote and what it will get ([Public repositories](privacy.md#public-repositories)). If the remote has no `main`, seed it: an empty repository gets a default `.spruce/config.toml` and an initial commit. Ends detached at `main`. `--create-remote` creates a bare repository and uses it as the remote. `--local-main` keeps `main` as a local branch (`main = "local"`): no remote is needed, merges move the local branch with compare-and-swap, fetch never moves it; with a remote, task branches and their metadata still go there, main does not. Also sets up the [lock-file merge driver](configuration.md#lock-files-merge-without-conflicts) unless `--no-lock-driver`: `.gitattributes` lines (in the initial commit of a new repository, else left for you to commit) and git config. |
| `spruce clone URL [DEST] [--path DIR]...` | Clone a spruce repository and leave it detached at `main`; configures the lock-file merge driver when `.gitattributes` asks for it. With `--path`, a partial clone (`--filter=blob:none`) with a sparse checkout of those directories (see [Sparse worktrees](teamwork.md#sparse-worktrees)). |
| `spruce merge-driver install [--no-attributes]` | Set up the lock-file and structural merge drivers in this repository: git config, and `.gitattributes` lines for every known lock file and source file type (commit them; or, with `--no-attributes`, put the lines in `<git dir>/info/attributes`: see [No spruce files in the tree](configuration.md#no-spruce-files-in-the-tree)). In a bare repository only the git config (see [Merging through `git merge-tree`](configuration.md#merging-through-git-merge-tree-programs-such-as-the-cm-train)). |
| `spruce merge-driver code O A B PATH` | The structural merge driver, run by git (`%O %A %B %P`) for source files: a line merge first, and where that conflicts a merge by declarations (see [Code merges by declarations](configuration.md#code-merges-by-declarations)); exit 1 on a conflict. |
| `spruce merge-driver lock O A B PATH` | The driver itself, run by git (`%O %A %B %P`): regenerates lock file PATH from the merged manifest; exit 1 on a conflict. |
| `spruce agent install <claude\|codex\|antigravity\|pi\|cursor\|gemini> [--global \| --local] [--absolute]` | Install journal hooks and the spruce skill for an agent. Claude Code: `.claude/settings.json` (default), `.claude/settings.local.json` (`--local`) or `$CLAUDE_CONFIG_DIR` / `~/.claude` (`--global`). Codex, Antigravity, Pi and Cursor: see [What is recorded of each agent](privacy.md#what-is-recorded-of-each-agent); Gemini CLI: `.gemini/` or `~/.gemini`. Global hooks act only in spruce repositories. Existing config is merged and backed up; installing twice changes nothing. The output says what is left to do before the agent runs the hooks (`activation`). `--absolute` makes hooks call this binary by absolute path. |
| `spruce agent uninstall <claude\|codex\|antigravity\|pi\|cursor\|gemini> [--global \| --local]` | Remove spruce hooks and the skill. |
| `spruce completions <bash\|zsh\|fish\|elvish\|powershell>` | Print a shell completion script. |
| `spruce safe check [--history]` | Look for secrets, unknown binary files and oversized files in what a commit would take now, or in everything the refs reach and the journals hold. See [Safe mode](privacy.md#safe-mode). |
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
| `publications` | What the project's remote has of journals, records and marks already. Full ones that others may read are a warning, with the commands that take them away ([Public repositories](privacy.md#public-repositories)) |
| `journal.mode`, `.queue`, `.transcripts`, `.unsent` | The settings in effect; steps that wait to be written, finished steps the journal lacks (`spruce journal resync --all` adds them), and sessions not sent yet: three separate counts |
| `journal.space` | What the journals take, by `spruce journal stats`, and what the last prune did. A warning over `journal.prune_max_bytes`, and when a `journal.prune_*` setting is not valid ([Journals go away by themselves](privacy.md#journals-go-away-by-themselves)) |
| `signing` | Whether the key git signs with is ready, locked or missing. Nothing is signed |
| `fsmonitor`, `paths.secrets`, `repository.metadata` | git's fsmonitor daemons whose repository is gone (macOS); tracked files whose [path class](configuration.md#path-classes) is `local`; records not on the remote |

It reads only. No agent is started, no ref changes, no step is imported or sent, and nobody is asked for a password. Slow
questions run at the same time, 3 seconds each and 10 in all; what does not answer by then is stopped and reported.
Contents of files, keys, logins and what tools print are never shown.

`spruce doctor --fix` repairs three things: instructions an older spruce installed and nobody changed, hooks missing
beside other hooks of spruce's, and merge drivers the attributes ask for that git's config lacks. Each file is copied
first, and the report has the command that puts the copy back. What git tracks, links, files changed by hand and files
that cannot be read stay as they are and are listed with the reason. **It stops no process**: a leaked fsmonitor daemon
comes with the command that stops that one.

Exit codes: 0 with nothing worse than warnings, 6 when everything in the way is the network or a login, 1 otherwise. The
report is complete in each case. For `--json` see [docs/json.md](json.md#spruce-doctor).

Other commands keep your own instructions of agents (`--global`) current by themselves: a copy an older spruce installed
and nobody changed is replaced. A project's copy, a link and a file git tracks stay; of those they remind you, at most once
a day for each installation: one line on stderr (not of Antigravity's, which `spruce doctor` does not check). Neither
happens with `--json`, in hooks or in merge drivers.

### Working on a task

| Command | What it does |
|---|---|
| `spruce start [SUMMARY...] [--name NAME] [--worktree [--dir DIR] [--path DIR... \| --full]]` | Start a branch from the head of `main` and push it; `--worktree` puts it in a new worktree, which checks out the sparse paths of this one (`--path`: these directories, `--full`: every file). |
| `spruce status` | Where you are (branch, description, ready, ahead/behind, changes, sparse paths), review comments asking for changes, other open branches that touch the same files (and whether they conflict), and what to do next. |
| `spruce commit [PATHS...] [--push] [--no-verify]` | Checkpoint all changes (or only PATHS); no staging, no message. `--no-verify` skips the pre-commit hook. |
| `spruce desc [TEXT...] [--file F] [--append]` | Show or set the branch description (the future commit message on main). |
| `spruce diff [--branch] [--stat] [-- GIT-DIFF-ARGS]` | Uncommitted changes; with `--branch` everything the branch contributes relative to `main`. |
| `spruce push [-f]` | Publish the branch and its metadata. |
| `spruce push --dry-run` | Send nothing and show who would get what: each address (and whether the public can read it), branches and commits, records, journals and the size. Of the journals it says whether they have prompt texts, replies of the agent, output of commands and snapshots of files, read from the very commits that would go, not from the settings. What a public place (or one nobody can tell about) gets for the first time is set apart; where it gets anonymous copies ([Public repositories](privacy.md#public-repositories)), those are what is shown. `finish --dry-run` and `merge --dry-run` show the same; `--json` has it as `would_send` ([docs/json.md](json.md)). Hooks do not run. |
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
| `spruce conflict status` | List the conflicted paths of a merge or revert that is still in progress in git. What `spruce pull` committed with markers is listed by `spruce status` and `spruce conflict explain`. |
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
| `spruce review [BRANCH] [--thread ID]` | The review of a branch: comments, verdicts and [threads on lines](teamwork.md#threads-on-lines); `--thread` shows one thread. |
| `spruce review [BRANCH] -m TEXT [--request-changes \| --approve]` | Comment on a branch; `--request-changes` marks it "changes requested" and un-readies it: it cannot land until a later `--approve`, or a push and a new `spruce ready`. The viewer's branch page does the same with buttons. |
| `spruce review [BRANCH] --at PATH:LINE[-LAST] [--side new\|old] [--request-fix] -m TEXT` | Start a [thread on lines](teamwork.md#threads-on-lines) of the branch's diff. With `--request-fix` the branch cannot land until the thread is resolved. |
| `spruce review [BRANCH] --reply ID -m TEXT`, `--resolve ID [-m TEXT]`, `--reopen ID [-m TEXT]` | Answer in a thread, resolve it, open it again. |
| `spruce branch show [NAME]` | One branch: metadata, description, diffstat against `main` and its event log. |
| `spruce merge BRANCH --dry-run [--offline]` | Check that the branch may land (the same [merge policy](teamwork.md#merge-policy)) and merges cleanly into `main`, and show the stat and who would get what (as `push --dry-run`); `--offline` skips the fetch and says nothing of what would be sent. |
| `spruce merge [BRANCH]` | Squash-merge into `main` with one atomic push; closes the branch. Refuses what the [merge policy](teamwork.md#merge-policy) does not allow (exit 9) and branches without a description. Then merges the new `main` into clean worktrees of other open branches when that merges cleanly (`worktree.auto_pull`). The task's GitHub pull request gets one comment with the landing commit and is closed ([After the landing](github.md#after-the-landing)); what earlier landings still owe theirs is tried again. |
| `spruce merge [BRANCH] --override REASON [--stack \| --dry-run]` | Land although the merge policy does not allow it; the reason (one line) and what was bypassed stay in the task's record. |
| `spruce merge [BRANCH] --agent EMAIL [--head COMMIT \| --stack] [--dry-run]` | Land as the agent registered with exactly this address, when main allows it: see [Landings by agents](teamwork.md#landings-by-agents). `--head` is the commit the checks passed at: another one on the branch is `head_moved` (exit 5). No `--override`. |
| `spruce close NAMES... [--reason TEXT]` | Close branches without merging. |
| `spruce branch reopen NAME` | Reopen a closed branch. |
| `spruce branch adopt NAME [--base REV] [--desc TEXT \| --desc-file F] [--external-id ID] [--push]` | Track a branch another program made: writes only its spruce metadata (base, description, `external_id`, an `adopt` event). No worktree, nothing checked out, nothing pushed unless `--push` (with main on the remote, unpublished metadata is dropped by the next fetch). |
| `spruce branch revisions [NAME]` | Revisions of a task (like patchsets): every `finish` / `ready` at a new head records revision N (head, its base on main, time, a hash of the description). The last reviewed one is marked. |
| `spruce branch interdiff [NAME] [--from A] [--to B] [--stat]` | What changed between two revisions (a number, `reviewed`, `head` or a commit). Default: the head of the last review (changes requested / approved), else the previous revision → the current head. When main moved in between, A's own changes are first replayed onto B's base, so main's changes don't show. The viewer's branch page lists revisions and "changes since the last review". |
| `spruce branch wait [NAME] [--for EVENTS] [--timeout SECS] [--interval SECS] [--from STATE]` | Block until something happens to a branch (default: the current one), then print it. Events, comma-separated: `merged`, `closed` (the branch is in that state, also when it already was), `review` (a new comment, change request or approval; a thread on lines that is new, answered, resolved or reopened), `ready` (the ready flag changed), `pushed` (the branch head moved), `main` (main moved), `all`; default `merged,closed,review`. Every `--interval` seconds (default 5) one `git ls-remote` asks for the branch, its metadata and main; it fetches only when one of them changed. The comparison is with what this clone saw before the call, or with `--from STATE`: the `state` an earlier wait printed, so nothing that happened between two waits is missed. Exit 3 (`timeout`) after `--timeout` seconds: retry with the `--from` it recommends. For agents after `spruce finish`. Library: `spruce_vcs_core::branch_wait`. |
| `spruce branch trailers NAME [--by "Name <email>"]` | Print the trailers a landing commit made by another program should end with: `Spruce-Branch`, `Spruce-Head`, `Spruce-Author`, `Spruce-Merged-By`. Library: `spruce_vcs_core::trailers(&BranchMeta)`. |
| `spruce branch merged NAME --commit SHA [--by "Name <email>"]` | Record that another program landed the branch on main as `SHA`: status `merged`, `merged_as`, `merged_by` (default: you). The commit must be on main. |
| `spruce revert TARGET [--name NAME]` | Undo a merged task (branch name) or a commit on `main` through a new branch: checked, finished and landed like any other task, by a person or by an agent that may. Its landing corrects what spruce said on the task's [pull request](github.md#after-the-landing). |
| `spruce serve [--port 7420] [--bind 127.0.0.1] [--open] [--fetch-interval 30] [--read-only] [--public-read] [--public-url URL]` | Start the web viewer for this repository (one per repository; prints the URL if it already runs). `--port 0` takes any free port; with `--json` the URL, port and pid are printed as one JSON line as soon as it listens. `--read-only` serves pages only: no review, merge or close actions, no background fetch. `--public-url https://host[:port]` (default: none) names the HTTPS reverse proxy through which one can log in from the network, `--public-read` (default: off) lets the network read without a login ([the viewer from the network](teamwork.md#the-viewer-from-the-network)). The theme follows the system; the button at the top right switches auto → light → dark and is remembered in a cookie. |
| `spruce serve status` | Whether a viewer is running for this repository. |
| `spruce serve stop` | Stop it. |
| `spruce serve relay [status]` | [The viewer on a phone](teamwork.md#the-viewer-on-a-phone), through a blindrelay service that cannot read it. Whether access is on, the connection (`off`, `no_viewer`, `connecting`, `connected`, `failed` with the reason), the selected repositories, and how many devices are paired. These commands are about you, not about one repository; the viewer has the same under **Phone**. |
| `spruce serve relay enable` | Turn it on (default: off). It opens no port. The service is `[relay] service` in [your personal settings](configuration.md#your-personal-settings). |
| `spruce serve relay disable` | Turn it off: the connection is closed when the command returns, and codes that were not used are dead. Paired devices are kept for the next time, revoked ones stay revoked. |
| `spruce serve relay add [PATH...]` | Let paired devices open these repositories (default: this one). A device sees one only while its viewer runs. |
| `spruce serve relay remove [PATH\|ID...]` | Close them to all devices (default: this one). Old links stop working, also after another `add`. |
| `spruce serve relay pair [--allow read\|act] [--qr]` | A code for one device, as text and, on a terminal, as a QR code; `--qr` draws it elsewhere too. It works once, for 10 minutes. `--allow read` (default): the device reads. `--allow act`: it also comments, requests changes, approves, merges, closes, reopens and forks, as you. |
| `spruce serve relay devices` | The paired devices, what each may do, and which are revoked. |
| `spruce serve relay revoke ID` | Take the access of one device away. Its open pages stop at once, it cannot connect again without a new code, and the others go on. |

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
| `spruce op undo [N] [--force]` | Put back every ref operation N moved (default: the newest one not undone yet). A landing on the remote's main is refused (exit 9) when `merge.required_approvals` is above 0, `merge.required_checks` names any, or it changed files with [owners](teamwork.md#path-owners-spruceowners): `spruce revert` it. Refused (exit 5) when one of them moved since; `--force` puts local refs back anyway. A branch checked out in a worktree moves with it (`git reset --keep`; the worktree must be clean). Main on the remote is never rewound: undoing a merge lands a revert as its own task (`undo-op-N`), reopens the branch and corrects what spruce said on its [pull request](github.md#after-the-landing), so `spruce verify` stays clean; with a local main, main is simply moved back. An undo is an operation too: undo it to redo. |
| `spruce log [-n N]` | Commits on main, newest first (default 20): the task branch each lands, and who landed it (`Spruce-Merged-By`, else the committer). |
| `spruce verify` | Check main since the first spruce landing: every commit is a spruce landing (trailers) whose branch metadata says merged as that commit, landed by a person or an external agent from `.spruce/people.toml` on main (else `<git dir>/spruce/people.toml`), or by an agent through [`spruce merge --agent`](teamwork.md#landings-by-agents) when main right before it allowed that; other landings by agents, landings by unknown identities and by external agents that act for no listed person are violations, so are landings that lack the [signature](teamwork.md#signed-landings) of a lander with a `signing_key`, and so are changes of protected files without their [owners](teamwork.md#path-owners-spruceowners). Also checks every mark: a `move` to a commit that does not descend from the previous target (`move_not_forward`), a `rollback` that does not go back (`rollback_not_back`), another event that changed the target (`silent_move`), `refs/marks/<m>` not equal to the target in `mark.toml` (`ref_mismatch`, `ref_missing`: moved with plain git), a target not on main (`target_off_main`), and `refs/marks/<m>` without metadata (`no_meta`). Violations of landings accepted in [`.spruce/verify.toml`](teamwork.md#accepted-exceptions-spruceverifytoml) on main are reported (`ok~`) but not counted. Each landing is judged by the policy [as it was right before it](teamwork.md#how-the-policy-changes). Exit 1 on violations (the JSON lists every landing with its lander's role and signature, and every mark), 2 when the policy is malformed, 8 when main's history or policy is not here whole. Run it in CI: [docs/ci.md](ci.md). |
| `spruce why PATH:LINE [--rev REV]` | Which task, agent step and prompt produced a line (also `spruce why PATH --line N`). |
| `spruce why PATH [--rev REV]` | Every task (and its prompts) behind a file. |
| `spruce explain PATH` | The [path class](configuration.md#path-classes) of PATH (relative to the current directory; a trailing `/` names a folder that is not there): `cache`, `local`, `hidden` or `source`, the rule that decided it (on PATH or on one of its folders) and where the rule comes from (`.spruce/config.toml` and its line, the personal config, an old key, built-in); whether git tracks or ignores it, whether a new worktree gets it and whether snapshots keep it. A rule that does not parse is an error (`bad_path_rule`). |
| `spruce journal [-n N] [--session ID]` | Steps of the latest session of this branch (same as `spruce journal list`). |
| `spruce journal list [-n N] [--session ID]` | Steps of a session. |
| `spruce journal sessions [--journal-source ID]` | All recorded sessions with their branch and first prompt; of every source, or of one. |
| `spruce journal sources` | The places journals are kept (`journal.mode`): which one takes new sessions, what is not sent yet and why. A session of one of them is `--session <source>:<id>`, or `--session <id> --journal-source <source>`, in every command that takes a session. |
| `spruce journal show N [--session ID]` | One step in full. |
| `spruce journal diff N [--session ID] [--stat]` | What step N changed in the working tree. |
| `spruce journal resync [--session ID \| --all] [--transcript FILE]` | Add the steps the journal lacks from the agent's own history and recount token usage: Claude Code, Codex, Antigravity and Pi. The format is recognized by the file's content. `--transcript` names the file when the journal does not know it or it was moved. A history that is gone, of another session or in a format spruce does not read is explained (with `--all` for each session it skips) and changes nothing. Restored steps have no snapshot. |
| `spruce journal prune [--older-than 30d] [--dry-run] [--remote] [--journal-source ID]` | Remove journals of finished work (every branch merged or closed, idle longer than the limit); `--remote` also deletes them on the remote. Sessions marked kept (`journal record --keep`) are never removed. When a file of a pruned journal cannot be deleted (`local`, `remote`), it fails with `prune_incomplete` and names what is left; the next prune finishes the work. A session with a step that still waits in the queue stays, and so does one whose copy on the server lacks steps this clone has. What `usage`, `why` and `log` need stays ([Journals go away by themselves](privacy.md#journals-go-away-by-themselves)). |
| `spruce journal prune --auto [--dry-run]` | What the background does, now: by the `journal.prune_*` settings, for the active source. `--dry-run` shows each session with the decision and its reason, the bytes, and what stays over the limit; it deletes nothing and does not move the schedule. |
| `spruce journal export --session ID... \| --prefix TEXT [--have FILE\|-] [--journal-source ID]` | Write sessions as one stream to stdout, whatever source they are in; `--have`: only what the receiver lacks. See [Bringing journals to another computer](privacy.md#bringing-journals-to-another-computer). |
| `spruce journal have --session ID... \| --prefix TEXT [--journal-source ID]` | Write what this clone has, for `export --have` in the other one: the last step of each of these sessions, and the ids of the contents of the whole store. |
| `spruce journal import [--journal-source ID]` | Store the sessions of a stream from stdin. |
| `spruce journal stats` | Number of sessions and events, and the size of journal objects. |
| `spruce search WORDS... ["a phrase"] [--type prompt\|message\|tool\|pr\|all] [--branch B] [--session ID] [-n N] [--deep]` | Full-text search of the journal and of PR discussions kept by `spruce pr sync` (case-insensitive, any language), newest first; `--deep` searches tool outputs too. |
| `spruce usage [--branch B] [--session ID] [--since 7d]` | Tokens and estimated cost of agent work by model, branch and session. `?` is unknown: the agent does not report it. A cost without a price is `unpriced`. `+` after a number: at least that much, a part is unknown. `0` was measured. |
| `spruce journal record --type T [--session ID] [--agent NAME] [--summary S] [--data JSON\|-] [--no-snapshot] [--keep]` | Record an event — for agents without built-in hooks. `--keep` marks the session kept: `journal prune` never deletes it, and every later step carries the mark (for programs whose journal is their history, not a trace of finished work). |
| `spruce journal record [--session ID] STEP\|-` | Record one step given as JSON (a file, or `-` for stdin): `{"session", "kind", "summary", "agent", "data": {…}, "worktree", "exclude": [...], "tree", "branch", "time", "keep"}`. `tree` or `worktree`, not both: `worktree` (relative to the current directory) is snapshotted without the `exclude` paths; `tree` (a tree, a commit or a ref such as `refs/cm/history/t/3`) is the snapshot itself, the worktree is not read, the branch is only `branch` (else none), and a commit's first parent is the snapshot's parent; an unknown tree is `unknown_tree` (exit 2). Without either no snapshot is taken. Several writers may record into one session at once. |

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
| `spruce check record NAME --outcome success\|failure [--task TASK] [--commit REV] [--completed-at TIME] [--link URL] [--output TEXT \| --output-file FILE]` | Record the result of a check that ran elsewhere, for the current task and `HEAD` unless told otherwise. The last result of a name at a commit counts; `status`, `branch list`, `branch show` and the viewer show what counts, what is missing or stale, and the history. The output stays in this clone. See [docs/ci.md](ci.md#results-of-checks). |
| `spruce worktree prepare [PATH] [--rule R]...` | Make a worktree ready to build and test again by its language's rule ([Worktrees and parallel agents](teamwork.md#worktrees-and-parallel-agents)); `--rule` (uv, pip, node, bundler, go, cargo) replaces the configured or detected ones. Never fails: each step reports what it did. |
| `spruce agent hook <claude\|codex\|antigravity\|pi\|cursor\|gemini>` | Hook entry point (reads the agent's hook JSON on stdin); installed by `spruce agent install`. |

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
| 5 | Conflict — see `spruce status` (unresolved conflicts) or `spruce conflict status`; what to do: [Troubleshooting](troubleshooting.md#a-merge-conflict) |
| 6 | Network or authentication failure talking to the remote |
| 7 | Merge prediction not certified (reserved) |
| 8 | Integrity check inconclusive: `spruce verify` lacks a part of the history or of the policy, safe mode could not inspect something |
| 9 | The [merge policy](teamwork.md#merge-policy) does not allow the landing |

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
| Task branches | `branch_list`, `branch(name)`, `branch_adopt(Adopt)` (with `parent`: stacked), `branch_ready(name, head, description)`, `branch_merge(name, &MergeOpts)` (land it: a given head, `expect_main`/`expect_tree`, `local_only` with no network, `auto_pull`, more `trailers`, `override_reason`, `commit_as`: author and committer of the commit on main alone; typed `Merged` / `MergeError`), `branch_merge_as_agent(name, agent, &MergeOpts)` (the same as a registered [agent](teamwork.md#landings-by-agents); gives `MergedByAgent`: the `Merged` and its `AgentLanding`), `agent_landing(name)` (which agent landed a task and for whom, from its record), `landing_mode(name)` (who lands here and what is in an agent's way, as `landing` of `spruce status`), `merge_blockers(name, head)` (what the [merge policy](teamwork.md#merge-policy), path owners and required checks included, has against landing it: ask before moving main yourself), `record_check(&NewCheck)` and `checks(name)` (results of [checks](ci.md#from-a-program)), `branch_merged(name, merged_as, merged_by)` |
| Journal | `journal_record(Step)`, `journal_sessions`, `journal(session)`, `journal_diff(session, step)`, `restore_step(session, step)`, `journal_push`, `journal_policy` (what a push would send now, and who decided), `last_publication` and `take_publication_notices` (who can read what was sent), `journal_sources`, `journal_source(session)`, `journal_sessions_in(source)`, `take_journal_warnings`, `journal_export(&Select, have, &mut writer)`, `journal_import(&mut reader, &ImportOpts)`, `journal_have(&Select, into, &mut writer)` (`spruce_vcs_core::journal_stream`: one content at a time in memory) |
| History | `why(path, line, rev)`, `log(limit)` (landings on main with their trailers), `verify` (landings checked against `people.toml`, and marks); `spruce_vcs_core::landing::verify_signed(&repo)` also says whose signature each has |
| Marks | `marks`, `mark(name)`, `mark_events(name)`, `mark_create(name, at, paths)`, `mark_move(name, to)`, `mark_rollback(name, to, reason)`, `mark_pause(name, reason)`, `mark_resume`, `mark_log(name, text)`, `mark_delete` (recorded in the operation log; `spruce_vcs_core::marks` has the same without it, plus `verify`) |
| Worktrees | `prepare_worktree(dir, rules)` (dependencies cloned or installed per language) |
| Reading files | `spruce_vcs_core::remote_read`: `Source::Repo(&repo)` or `Source::Remote(Remote::open(cache_root, url, git_env)?)`, then `resolve(rev)`, `ls(rev, path, recursive)`, `cat(rev, path)`; `remote_url` turns a `--remote` argument into a URL |

`spruce_vcs_core::ops::*` are the CLI's commands (they return data plus a human summary); `spruce_vcs_core::trailers(&BranchMeta)`
gives the trailers a landing commit made by another program should carry. Long-lived readers can use
`spruce_vcs_core::journal::events(&repo, session)` and `journal::all_events(&repo)`: shared, cached in the process and
in `.git/spruce/journal-cache/`, and re-read only where a journal grew (this is what the viewer uses).

```sh
cargo add spruce-vcs-core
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

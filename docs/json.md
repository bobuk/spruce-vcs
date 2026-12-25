# spruce `--json` output

`spruce --json <command>` prints one JSON object on stdout. This page documents the output of the commands that
programs build on: `status`, `branch list`, `push --dry-run`, `review`, `journal`, `log`, `verify`, `mark`, `why`, `pr`, `ls`, `cat`, `safe check`, `doctor`, and `serve`. Their fields are an interface: new
fields may be added, existing ones are not renamed, removed or given another type. Read fields by name and ignore
those you do not know. `crates/spruce-vcs/tests/json_shapes.rs` checks the shapes against
`crates/spruce-vcs/tests/snapshots/json-shapes.json` and checks that this page names every field.

Conventions:
- Times are RFC 3339 strings (`2026-12-14T10:00:00+02:00` or `…Z`).
- Commits are full hex object ids.
- A field documented as "or null" is present with `null` when there is no value.
- Arrays may be empty.

## Every command

| Field | Type | Meaning |
|---|---|---|
| `ok` | bool | `true` on success. |
| `recommended_next_commands` | array of string | Commands that usually come next (shell syntax, `<…>` placeholders). |

Commands that only show what is on the remote (`status`, `branch list`, `branch show`, `branch revisions`, `branch
interdiff`, `log`, `locks`, `mark list`, `mark show`, `pr show`, `pr list`, and `review` without a verdict) also have:

| Field | Type | Meaning |
|---|---|---|
| `fetched_secs_ago` | number or null | Seconds since the last good fetch, whose state this is (`status`: of the task's record). 0: just now. They do not fetch again within `git.fetch_fresh_secs` (5) of the last one; a larger number: the remote could not be reached. `null`: never fetched by this version, or there is no remote. |

On failure `ok` is `false`, the exit code is 1–9 ([what each means](commands.md#json-output-and-exit-codes)) and the object has `error`:

| Field | Type | Meaning |
|---|---|---|
| `error.code` | number | The exit code. |
| `error.kind` | string | A stable identifier of the failure, e.g. `unknown_session`, `dirty`, `violations`. |
| `error.message` | string | For people. |

Some errors add fields next to `error` (for example `conflict_paths` on a conflict, `clashes_with` on
`name_clash`: the existing branch a new name cannot sit next to, as `cm` and `cm/x`). What safe mode refuses
(`error.kind` `safe_blocked` or `safe_not_inspected`) has [`safe`](#spruce-safe-check---history): `status`, `findings`
and `failures`.

A command that sent something to the project's remote, or found out what it would send, also has `publication`; so has
`spruce init` (`spruce setup`) with a remote:

| Field | Type | Meaning |
|---|---|---|
| `publication.remote` | string | The remote's name. |
| `publication.push_urls` | array of string | Where a push really goes, without passwords. |
| `publication.repository` | string or null | `owner/name` on github.com that `gh` was asked about. |
| `publication.visibility` | string | `private`, `public` or `unknown` (handled as public). |
| `publication.reason` | string or null | Why it is unknown. |
| `publication.journal` | object | The policy in force: `push` (`all`, `metadata`, `none`; `null` when another value is set, and then no journal is sent), `source` (`options`, `personal`, `project` or `default`: by the visibility) and `generated_setting` (the project's config has the `push = "all"` an older `spruce init` wrote, which does not count). |
| `publication.records` | string | How tasks and marks go there: `full`, `anonymous`, or `local` (not at all). |
| `publication.notice` | string or null | The same for a person, in one line; `null` for a private one. |

## `spruce status`

On a task branch:

| Field | Type | Meaning |
|---|---|---|
| `branch` | string or null | The current task branch; `null` when detached (then only `branch`, `head`, `at_main`, `changes`, `landing`, `sparse` and `records` are given). |
| `head` | string or null | HEAD commit. |
| `at_main` | bool | Detached only: HEAD is the head of main. |
| `published` | bool | The branch is on the remote (or main is local and there is nothing to publish). |
| `status` | string or null | `open`, `merged` or `closed`, from the branch metadata. |
| `ready` | bool | Marked ready to merge at this very head (`spruce finish`). A change request can be open all the same. |
| `ahead` | number | Commits not pushed yet. |
| `behind_remote` | number | Commits on the remote copy of the branch that are not here. |
| `behind_main` | number | Commits on main since the branch's merge base. |
| `description` | string | The branch description (the future squash commit message). |
| `merge_in_progress` | bool | A `spruce pull` stopped on conflicts. |
| `conflicts` | array of string | Conflicted paths of a merge in progress (older spruce; a pull now commits conflicts). |
| `locks` | object | `held`: locks this branch holds (`path`, `branch`, `owner`, `time`, `reason`); `blocking`: files it changes (committed or not) that another branch holds, each `path` and `lock`. |
| `parent` | object or null | Stacked branches: the parent's `name` and `status` (`open`: follows it; otherwise `spruce pull` restacks onto main). |
| `unresolved_conflicts` | array of object | Files a pull left conflicted (committed with markers), as recorded in the branch metadata: `path`, `base`, `ours`, `theirs` (blob ids, empty when that side has no file), `markers` (bool: the file has conflict markers; otherwise resolve it by name), `with` (what was merged in). |
| `changes` | array of string | Uncommitted paths. |
| `changes_requested` | array of object | The change request open at the published head (an approval or a push ends it; `spruce ready` and comments do not) and what was said after it: `time`, `author`, `verdict`, `head`, `text`. Then the [threads](#a-thread) that wait for a requested fix, the same with `thread` (string: the id; `head` is the commit reviewed): these end only when they are resolved. |
| `review_threads` | array of object | The [threads on lines](#a-thread) nobody resolved, blocking or not. |
| `path_owners` | object or null | What the owners of the protected files have to say to landing the branch now, also before it is ready; for a stacked branch, after the open ones below it: see [path owners](#path-owners). `null`: main has no `.spruce/owners`, and no open branch below brings it. |
| `checks` | object | The [results of checks](#results-of-checks) at the commit you are on, what is missing, and the history. |
| `landing` | object | Who lands in this project, and what is in an agent's way: see [who lands](#who-lands). |
| `overlaps` | array of object | Other open branches touching the same files: `branch`, `files`, `conflict` (bool: they would conflict), `conflict_files`. |
| `sparse` | object or null | The worktree's sparse checkout: `cone` (bool: directories; `false`: hand-written patterns) and `paths`; `null` when it has every file. |
| `records` | object | Where task records are kept: `mode` (`remote` or `local`) and, when local, `reason`: `config` (`records = "local"`), `remote_emptied` (a fetch found that the remote lost them, and kept the ones here), `not_published` (local before, `records` is `"remote"` now), `options` (the program asked for it); `null` with `remote`. And how many of them the remote does not have as they are here, as of the last fetch: `pending` (number: accepted for the remote, sent with the next push), `conflicts` (number: changed here and on the remote, sent only after a decision with `spruce records`), `held` (number: only in this clone on purpose, or since before spruce noted what was sent; no push of something else takes them along), and `conflicted` (array of object: one for each conflict, with `ref` (string), `here` and `remote` (string or null: the commit of each version, `null` where it was deleted)). Each record counts once, in one of the three: a task with its reviews and `pr.toml`, a mark together with the commit it points to, the lock table as a whole; a deletion that waits counts too. With `mode` `local` all are 0 and `conflicted` is empty. |

### Results of checks

`checks` of `status`, `branch list` and `branch show` ([docs/ci.md](ci.md#results-of-checks)). In `status` the commit is HEAD
while it has commits that are not pushed, else the published head; elsewhere the published head.

| Field | Type | Meaning |
|---|---|---|
| `checks.head` | string | The commit they are looked at for. |
| `checks.required` | array of string | The names a landing needs (`merge.required_checks`); empty when the task is not open. |
| `checks.current` | array of object | The last result of each name at `head`, by name. |
| `checks.missing` | array of string | Required names without a result at `head`. |
| `checks.failed` | array of string | Required names whose last result at `head` is a failure. |
| `checks.stale` | array of object | The last result of each name that has some, but none at `head`. |
| `checks.history` | array of object | Every result, newest first. Not in `branch list`. |
| `checks.error` | string or null | Why the record cannot be read: then no result counts. |

A result:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | `c-` and hexadecimal digits. |
| `task` | string | The task. |
| `commit` | string | The full id of the commit that was checked. |
| `name` | string | The name of the check. |
| `outcome` | string | `success` or `failure`. |
| `time` | string | When it ended (RFC 3339, UTC). |
| `actor` | string | Who recorded it, by their own word. |
| `link` | string or null | Where more can be read, without credentials. |
| `output` | string | What the check printed, redacted. Only in the clone that recorded it, when it was given; not in `branch list`. |

### Who lands

`landing` of `status` (also detached), `init` and `agent run`. It is about [landings by agents](teamwork.md#landings-by-agents)
and says what main allows, as this clone last fetched it; a landing asks again. People may land in both modes.

| Field | Type | Meaning |
|---|---|---|
| `landing.mode` | string | `agent`: main has `merge.agent = true`, registered agents land too. `manual`: people do; an agent stops at `spruce finish`. |
| `landing.setting` | bool or null | `merge.agent` in `.spruce/config.toml` on main; `null`: not set, or neither `true` nor `false`. `true` with `mode` `manual`: the personal config of this clone says `false`. |
| `landing.eligible` | bool | At least one registered agent could land this task now. Detached: a task that is ready. |
| `landing.reason` | string or null | The `kind` of the first of `blockers`. |
| `landing.message` | string or null | Its message, for people. |
| `landing.agents` | array of object | The entries of `.spruce/people.toml` on main (or the local file) with `role = "agent"`. |
| `landing.agents[].name` | string | Its name. |
| `landing.agents[].email` | string | What `spruce merge --agent` takes. |
| `landing.agents[].sponsor` | string or null | The person it acts for, `Name <email>`. |
| `landing.agents[].eligible` | bool | It has a sponsor. Whether the project lets agents land is `mode`. |
| `landing.agents[].message` | string or null | Why it is not. |
| `landing.blockers` | array of object | Everything in the way of a landing by an agent. |
| `landing.blockers[].kind` | string | A kind of [the merge policy](#what-the-merge-policy-refuses), or the `error.kind` the landing would end with: `dirty`, `unpushed`, `unpublished`, `parent_open`, `unresolved_conflicts`, `already_merged`, `closed`; `no_main` when main has no commit yet. |
| `landing.blockers[].message` | string | For people. |
| `landing.blockers[].next` | array of string | What removes it. |

## `spruce branch list [--all] [--ready]`

| Field | Type | Meaning |
|---|---|---|
| `branches` | array of object | One per branch, newest first. |
| `branches[].name` | string | Branch name. |
| `branches[].status` | string | `open`, `merged` or `closed`. |
| `branches[].ready` | bool | Marked ready at its published head. That alone does not let it land: see [the merge policy](#what-the-merge-policy-refuses). |
| `branches[].author` | string | Who started it. |
| `branches[].created` | string | When. |
| `branches[].head` | string | Last known head. |
| `branches[].merged_as` | string or null | The commit on main that landed it. |
| `branches[].merged_by` | string or null | Who landed it (`Name <email>`). |
| `branches[].closed_reason` | string or null | Why it was closed without merging. |
| `branches[].external_id` | string or null | Id given by the program that made the branch (`spruce branch adopt --external-id`). |
| `branches[].description` | string | Description. |
| `branches[].overlaps` | array of object | As in `status`. |
| `branches[].checks` | object | The [results of checks](#results-of-checks) at its published head, without `history` and outputs. |
| `branches[].conflicts` | array of object | Unresolved conflicts, as `unresolved_conflicts` in `status`. |
| `branches[].revisions` | number | How many revisions the task has (`spruce branch revisions`). |
| `branches[].forked_from` | object or null | Started from a journal step (`spruce start --from-step`): `session`, `step`. |
| `branches[].structural` | array of string | Files its landing merged by declarations (structural merge driver). |
| `branches[].policy_override` | object or null | Its landing was let past the merge policy (`spruce merge --override`): `reason` (string) and `bypassed` (array of string: `not_ready`, `changes_requested`, `missing_approvals`, `missing_checks`, `failed_checks`). Also in `branch show`, after the branch is gone too. |
| `branches[].landed_review` | string or null | Its landing changed protected files (`.spruce/owners`): the commit of its metadata whose reviews counted, as in the landing's `Spruce-Review`. |
| `branches[].agent_landing` | object or null | An agent landed it with `spruce merge --agent`: `method` (string: `agent`), `agent` and `sponsor` (string: `Name <email>`, as `.spruce/people.toml` had them). `null` for landings by people and other programs, and in older records. |
| `branches[].split_from` | string or null | The task it was split off (`spruce split`). |
| `branches[].parent` | string or null | The branch it is stacked on (`spruce start --on`), until restacked onto main. |
| `online` | bool | Whether the remote was reachable, now or within `git.fetch_fresh_secs` (otherwise the list is from the last fetch). |

## `spruce branch show [NAME]`

One branch: the fields of `branches[]` above but `overlaps`, `checks` with the history and the outputs this clone has, and:

| Field | Type | Meaning |
|---|---|---|
| `events` | array of object | What was recorded of it, oldest first: `time`, `who`, `event`. |
| `stat` | string | `git diff --shortstat` of the whole branch. |

## `spruce review [BRANCH]`

| Field | Type | Meaning |
|---|---|---|
| `branch` | string | The branch. |
| `status` | string | `open`, `merged` or `closed`. |
| `changes_requested` | bool | Something is requested and not done: the same answer as in `status`, `pr list` and the merge policy. |
| `open` | array of object | What is requested, as `changes_requested` of `spruce status`. |
| `comments` | array of object | The general review, oldest first: `time`, `author`, `verdict` (`comment`, `request_changes`, `approve`), `head` (the commit reviewed), `text`. |
| `threads` | array of object | The [threads on lines](#a-thread), resolved ones too. |

A verdict or a general comment (`--comment`, `--request-changes`, `--approve`) answers with `branch`, `status`, `verdict`,
`changes_requested`, and `comments` (number). `--at`, `--reply`, `--resolve`, `--reopen` and `--thread` answer with `branch`,
`status`, `changes_requested`, and `thread` (object): the thread as it is now. For example:

```sh
spruce --json review --reply <id> --comment "Done in parse()"
spruce --json review --resolve <id>
```

Errors (exit 2): `cross_file_range`, `cross_side_range`, `invalid_range` (no such lines), `unknown_path` (that side does not
have the file), `binary_file`, `no_diff`, `empty_comment`, `unknown_thread`, `not_open` (a fix requested of a branch that is merged
or closed).

### A thread

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Stable, the same in every clone: `t-…`, or `gh-<comment id>` for one that came from GitHub. |
| `state` | string | `open` or `resolved`. |
| `request_fix` | bool | It requests a fix. |
| `blocking` | bool | It keeps the branch from landing: it requests a fix, nobody resolved it, and the branch is open. |
| `outdated` | bool | Its lines are gone, changed, or could be in more than one place. |
| `author`, `time`, `text` | string | The first message. |
| `original` | object | What it was made on, for good: `commit` (the commit reviewed), `base` (what its diff was against; empty when this clone does not know), `path`, `side` (`new`, or `old`: as it was before the branch), `start_line`, `end_line` (inclusive, from 1), `snippet` (these lines), `before` and `after` (array of string: up to three lines around them). |
| `current` | object or null | Where the lines are now: `commit`, `path`, `side`, `start_line`, `end_line`. `null` when `outdated`. |
| `replies` | array of object | `id`, `author`, `time`, `text`, and `github` (object or null): `comment_id`, `url`, `unsent`, as below. |
| `resolved` | object or null | Who resolved it and when: `author`, `time`. |
| `github` | object or null | The thread on the task's pull request, as of the last sync: `thread_id` (GraphQL) and `comment_id` (of its first message), `url`, `resolved` (bool), each `null` when not known; `unsent` (string or null: why it is not there) and `resolution_unsent` (string or null: why its resolution there is another one). `null`: the task has no pull request. |

## `spruce journal`

A session is `ID`, a beginning of it, or `SOURCE:ID`; `--journal-source SOURCE` says the same. In output a session
that several sources have is always `SOURCE:ID`.

`spruce journal sources`:

| Field | Type | Meaning |
|---|---|---|
| `sources` | array of object | The places journals are kept; the project's own first. |
| `sources[].id` | string | `normal`, `local` or `remote-<12 hex>` (a hash of the destination): the same as long as the journals are there. |
| `sources[].mode` | string | `normal`, `local` or `remote`. |
| `sources[].active` | bool | New sessions are recorded here. None is active while the configuration is not valid. |
| `sources[].destination` | string or null | The journal repository of a `remote` source, one spelling for all its addresses (`github.com/me/journal`). |
| `sources[].sessions` | number | Sessions it has here. |
| `sources[].pending` | number or null | Active `remote` source: sessions with steps its repository does not have yet, as far as this clone knows. |
| `sources[].sync_error` | string or null | Why the last exchange with the journal repository failed, without secrets. |
| `sources[].pending_steps` | number | Steps accepted for this source that are not in its journals yet: the next successful command writes them. Not `pending`, which is about sending. |
| `sources[].skipped_steps` | number | Steps that could not be kept (`unrecorded` of `spruce journal list` has what is known of them). |
| `mode` | string | `journal.mode` as configured. |
| `error` | string or null | Why nothing is recorded now. |

`spruce journal list [--session S]` (also plain `spruce journal`):

| Field | Type | Meaning |
|---|---|---|
| `session` | string | Session id. |
| `source` | string | The journal source it is in. |
| `events` | array of object | Steps, oldest first. |
| `events[].seq` | number | Step number in the session, from 1. |
| `events[].time` | string | When. |
| `events[].type` | string | `session.start`, `prompt`, `tool`, `message`, `stop`, `usage`, … |
| `events[].summary` | string | One line. |
| `events[].branch` | string or null | Task branch at the time. |
| `events[].changed` | bool | The working tree changed in this step. |
| `events[].snapshot` | string | The working-tree snapshot commit, when one was taken (absent otherwise). |
| `events[].keep` | bool | The session was marked kept by this step or an earlier one. |
| `keep` | bool | The session is kept: `journal prune` never deletes it. |
| `unrecorded` | array of object | The steps that are not in the journals, for each source (all sessions of it), also when there are none. |
| `unrecorded[].source` | string | The journal source. |
| `unrecorded[].pending` | number | Steps that wait: they are safe on disk, and the next successful command writes them. |
| `unrecorded[].skipped` | number | Steps that were not kept, without the ones recorded later. |
| `unrecorded[].skipped_from`, `unrecorded[].skipped_to` | string or null | The time of the first and of the last of them. |
| `unrecorded[].losses` | array of object | What is known of single ones, oldest first, at most 64; `skipped` counts the others too. |
| `unrecorded[].losses[].id` | string | The id of the step. |
| `unrecorded[].losses[].session`, `unrecorded[].losses[].time`, `unrecorded[].losses[].type` | string | The session, time and type of the step; never its contents. |
| `unrecorded[].losses[].reason` | string | Why, in general words (`no space left on the disk`). |
| `unrecorded[].losses[].recovered` | bool | The step was given again with the same id and is in the journal now. |

Without a session to show it is `no_journal`, but not when a step waits or was skipped: then `session` and `source` are
null and `events` is empty. `spruce doctor` has the same `unrecorded`.

`spruce journal sessions`:

| Field | Type | Meaning |
|---|---|---|
| `sessions` | array of object | Sessions, most recent first. |
| `sessions[].session` | string | Session id. |
| `sessions[].source` | string | The journal source it is in. |
| `sessions[].branch` | string | Branch of its last step. |
| `sessions[].steps` | number | Number of steps. |
| `sessions[].last` | string | Time of the last step. |
| `sessions[].agent` | string | Agent that wrote it (`claude-code`, …). |
| `sessions[].keep` | bool | Kept: `journal prune` never deletes it (`journal record --keep`). |

`spruce journal show [--session S] N`:

| Field | Type | Meaning |
|---|---|---|
| `commit` | string | The journal commit of the step (source `local`: the id of its event). |
| `source` | string | The journal source the session is in. |
| `event` | object | The step. |
| `event.format` | number | Event format version (1). |
| `event.seq`, `event.time`, `event.type`, `event.summary`, `event.branch` | | As in `list`. |
| `event.session` | string | Session id. |
| `event.agent` | string | Agent. |
| `event.data` | object | Free-form, per event type (a tool step has `tool`, `input`, `output`, `id`; a prompt `text`). |
| `event.snapshot` | string | Snapshot commit, when taken. |
| `event.tree` | string | Snapshot tree, when taken. |
| `event.changed` | bool | The working tree changed. |
| `event.id` | string | The stable id of the step: given by the caller, or made when it was accepted. Absent in steps of older versions. |

`spruce journal diff N` reports `source`, `diff`, and `from` and `to` (the snapshots) when there are two.
`spruce restore --step N` reports `session`, `source`, `step`, `snapshot`, `paths`, and `undo_step` in `undo_session`: the
tree as it was (null when that step could not be written at once: a warning says so). `undo_session` is `session`, or a new one when that is not in the active source; `spruce undo` has
`source` and `undo_session` too. `spruce journal prune` has `source`: what was pruned, and in `pruned[].pending` how many
steps of the session waited to be written (always 0: a session with such a step stays, and `kept[].pending` counts them);
all its fields are [below](#spruce-journal-prune). Its
error `prune_incomplete` has `left[]` next to `error`: `path` and `reason` of each file or folder that is still on disk
(the first 1000). `spruce journal stats` counts
every source; `sources[]` has `id`, `active`, `sessions`, `events`, `size_bytes`, `prunable` of each. `spruce journal
resync` is described below. Hits of `spruce
search` have `source` (null for a PR).

`spruce journal resync [--session S] [--transcript FILE]`:

| Field | Type | Meaning |
|---|---|---|
| `session` | string | Session id. |
| `source` | string | The journal source it is in. |
| `agent` | string or null | The agent that wrote it. |
| `transcript` | string | The history file that was read. |
| `added` | number | Events added: steps and token counts. |
| `journal` | object or null | What the push of the journals did. |

With `--all`: `added` and `journal` as above, and `sessions`, an array of `session`, `source`, `agent`, `added`,
`skipped` (bool) and, when skipped, `reason` and `message` (strings). The reasons, which are the errors (exit 2) without
`--all`: `no_transcript` (no history file is known or it is gone), `unsupported_transcript` (spruce does not read this
agent's format), `wrong_transcript` (the file is of another session or agent), and only with `--all` `other_source` (a session of a journal
source that is not active).

### `spruce journal prune`

| Field | Type | Meaning |
|---|---|---|
| `source` | string | The journal source. |
| `dry_run`, `remote` | bool | What was asked. |
| `older_than` | string | The age limit. |
| `pruned`, `kept` | array of object | The sessions that go (or would go), and those that stay. |
| `….session`, `….branches`, `….last` | | Session id, its tasks, the time of its last event. |
| `….events`, `….pending` | number | Its steps, and those that wait in the queue. |
| `….on_remote` | bool | The server has a copy, as far as this clone knows. |
| `….reason` | string or null | `kept`: why, for people. |
| `….kind` | string or null | `kept`: why, for programs: `keep`, `open`, `unknown` (a task without a record, or one the server knows more of), `no_task`, `pending`, `unreadable`, `unsent` (the server lacks steps this clone has), `recent`, `metadata_only` (only public copies go to the server, or it has nothing else), `not_on_server` (the server does not have all of it, or journals are not sent there: `push = "none"`, `records = "local"`), `server_unavailable`, `permission` (`journal.prune_local` is not set), `changed` (it changed meanwhile), `summary_failed`, `failed`. |
| `….because` | string or null | `pruned`: `age` or `size`. |
| `….idle_since` | string or null | What the age is counted from: the last event or the end of its last task, whichever is later. |
| `state_files_removed` | number | Other files of these sessions that were deleted. |
| `still_on_remote` | number | Pruned sessions the server still has. |

`--auto` adds:

| Field | Type | Meaning |
|---|---|---|
| `auto` | bool | True. |
| `busy` | bool | Only when another prune of this clone runs: nothing was done. |
| `settings` | object | `prune_after_secs`, `prune_max_bytes`, `prune_remote_after_secs`, `prune_remote_max_bytes` (0: no limit), `prune_local` (bool). |
| `pruned[]`, `kept[]` | | Also `where` (`here`, `server`: a session can be in the list for each), `bytes` (what its deletion gives back, an estimate; null when nothing was measured) and `outcome` (`pruned`, `would_prune`, `kept`). |
| `here`, `server` | object | For each side: `enabled` (bool: a limit is set and it may delete), `limit_bytes` (number or null), `size_bytes` (as `journal stats` counts), `estimated_bytes` (what goes), `size_after_bytes`, `unavoidable_excess_bytes` (what stays over the limit), `server_checked` (bool or null: the server was asked and answered; null: there was no need), `error` (`code`, `message`; or null). The sizes are absent when nothing was measured. |

Errors: `bad_journal_prune` (exit 2: a `journal.prune_*` setting is not valid; nothing is deleted), `summary_failed`
(exit 1: a summary could not be written, its journal stayed), `locked` (another prune runs), and `prune_incomplete`.

Each prune is a line of JSON in `.git/spruce/journal-prune.log`: `date`, `mode` (`auto`, `manual`), `source`, `sessions`
(`session`, `where`, `events`, `bytes`, `reason`), `kept` (how many of each kind), `bytes`, and `outcome` (`done`,
`partial`: something had changed meanwhile, `incomplete`: files are left, or `failed: <code>`).

`spruce doctor` has `journal_space`: `size_bytes`, `metadata_size_bytes`, `summary_bytes`, `sources[]` (`id`, `active`,
`size_bytes`), `settings` as above (null when not valid, with the reason in `settings_error`), and `last_prune`, the last
line of the log, or null.

### `spruce journal import`

`spruce journal import [--journal-source S] < STREAM`:

| Field | Type | Meaning |
|---|---|---|
| `sessions` | array of object | The sessions of the stream, in its order. |
| `sessions[].session` | string | Session id. |
| `sessions[].from` | string | The source it comes from. |
| `sessions[].source` | string | The source it is in here. |
| `sessions[].state` | string | `imported` (steps were added), `up_to_date`, `diverged` (the session here has other steps and keeps them; `added` can be over 0: they were seen after steps had been added, someone else wrote meanwhile), `gap` (the steps before the ones sent are not here: export again with a new `have`), `missing_base` (a snapshot's project commit is not here; the steps before it are stored). |
| `sessions[].added` | number | Steps added now. |
| `sessions[].step` | number | Its last step here; 0: none. |
| `sessions[].without_snapshot` | number | Steps that came without their snapshot: the sender cannot read it whole. |
| `bytes` | number | Bytes read. |

The exit code is 0 also when a session diverged, has a gap or a missing base. Errors: `journal_stream_cut`,
`journal_stream` (broken, or not a stream), `journal_stream_limit`, `newer_format` (all exit 8), `object_format`,
`unknown_source` (exit 2), `safe_blocked`. They carry `sessions` and `bytes` too, next to `error`: what was stored before.

`spruce journal export` writes the stream to stdout. What was sent goes to stderr, with `--json` as this document (an error
too):

| Field | Type | Meaning |
|---|---|---|
| `sessions[].session`, `sessions[].source` | string | The session and where it is here. |
| `sessions[].after` | number | The receiver has the steps up to this one (0 without `--have`). |
| `sessions[].step` | number | Its last step here (0: not known, see `unreadable`). |
| `sessions[].sent` | number | Steps sent. |
| `sessions[].differs` | bool | The receiver's session is not a beginning of this one (diverged, or further along): no step was sent. |
| `sessions[].without_snapshot` | number | Steps sent without their snapshot: it cannot be read whole, or holds what a receiver would not take. |
| `sessions[].unreadable` | string or null | Why the session was not sent, or not to its end: a step cannot be read, or is one a receiver would not take. The steps before it were sent (`sent`). |
| `contents` | number | Files and folders of snapshots sent. |
| `bytes` | number | Bytes written. |

The exit code is 0 also when a session is `unreadable`, `differs` or lacks snapshots: the others were sent. Errors:
`unknown_session`, `ambiguous_session`, `terminal` (exit 2), `journal_have` (the list cannot be read, exit 2 or 8).
`spruce journal have` writes its list to stdout, with and without `--json`: the last step of each session asked for, and the
ids of the contents of the whole store, not of these sessions only. The formats of the list and of the stream
have a version (1); a newer one is refused (`newer_format`). The stream is described in `spruce_vcs_core::journal_stream`.

`spruce push` (and `spruce commit --push`) report the journal exchange in `journal`: `pushed`, `mode` (the push policy),
`source` (null when the configuration is not valid), and when it failed `error` and `pending` (`true`: the steps are kept
and go with the next exchange). It does not fail the command; the same text is a warning on stderr. (Journals that safe
mode refuses do fail it, before anything is committed or pushed.) `spruce commit` has `journal` only when a commit was made
and pushed: not without `--push`, and not with `committed: false`. `spruce init` and `spruce clone` have `warnings` (array
of string) when journals could not be fetched.

`spruce journal record [--session S] STEP|-` reads one step as JSON and reports:

| Field | Type | Meaning |
|---|---|---|
| `outcome` | string | `recorded`; `queued`: the step is safe on disk and the next successful command writes it, as it is; `skipped`: the disk took neither the step nor its place in the queue. The exit code is 0 for each: a full disk does not stop an agent. |
| `event` | object or null | The step (as in `list`), when it is recorded. |
| `source` | string | The journal source it belongs to. |
| `id` | string | Its id. |
| `reason` | string | `queued`, `skipped`: why, in general words. |
| `noted` | bool | `skipped`: the loss is counted in `unrecorded`; `false`: not even that could be written. |

The step's fields (all but `session` and `kind` may be left out):

| Field | Type | Meaning |
|---|---|---|
| `session` | string | Session id (`--session` or `SPRUCE_SESSION` override it). |
| `kind` (or `type`) | string | Event type. |
| `summary` | string | One line. |
| `agent` | string | Who did it; default `external`. |
| `data` | object | Free-form metadata. |
| `worktree` | string | Snapshot this worktree (relative to the current directory). |
| `exclude` | array of string | Paths of `worktree` left out of its snapshot. |
| `tree` | string | Snapshot this ready tree instead: a tree id, a commit id or a ref (anything `<name>^{tree}` resolves). The worktree is not read. A commit's snapshot has the commit's first parent as its parent (step 1 diffs against it); a bare tree's has none. Not with `worktree` or `exclude`. |
| `branch` | string | Branch of the step; default: the branch checked out in `worktree`. With `tree`, only this field: without it the branch is `null`. |
| `time` | string | RFC 3339 time; default: now. |
| `keep` | bool | Mark the session kept. |

Errors: `no_session`, `no_kind`, `bad_data`, `tree_and_worktree`, `tree_and_exclude` (exit 2, usage);
`unknown_tree` (exit 2: `tree` names nothing, or a blob); `session_source` (the session began in another source: start a
new one), `journal_mode` (unknown `journal.mode`), `journal_remote` (no or no valid `journal.remote`),
`journal_remote_is_project`, `journal_remote_substituted` (all exit 2). The journal is unchanged after an error, and
nothing is written elsewhere. Commands that read a session: `ambiguous_session` (several match; `sessions` next to
`error` lists them when one id is in several sources), `unknown_source`, `no_snapshot`, `missing_snapshot` (exit 8: the
snapshot is not in this clone).

## `spruce usage [--branch B] [--session S] [--since T]`

| Field | Type | Meaning |
|---|---|---|
| `filter` | object | What was asked: `branch`, `session`, `since` (string or null). |
| `cost_is_estimate` | bool | Always `true`: list prices, or those of `[pricing]`. |
| `total` | object | All of it: a group (below), with an empty `scope`. |
| `by_model`, `by_branch`, `by_session` | array of object | Groups with `model`, `branch` or `session`. |
| `unpriced_models` | array of string | Models without a price: their tokens are not in any `cost_usd`. |
| `unmeasured_sessions` | array of string | Sessions with agent work and no token count at all. |

A group:

| Field | Type | Meaning |
|---|---|---|
| `input`, `output`, `cache_write`, `cache_write_1h`, `cache_read` | number or null | Tokens. `0` was measured; `null`: no request in the group reports this counter. |
| `requests` | number | Model requests counted. |
| `total_tokens` | number | The sum of the counters that are known. |
| `tokens_status` | string | `complete`; `partial`: at least `total_tokens`, some counters or sessions are missing; `unknown`: nothing was measured. |
| `cost_usd` | number | Cost of what has both counters and a price. |
| `cost_status` | string | `complete`; `partial`: at least `cost_usd`; `unknown`: `cost_usd` says nothing, also when it is 0. |
| `unpriced_tokens` | number | Tokens of models without a price (absent when there are none). |
| `missing_counters` | array of string | Counters that some request in the group lacks: `input`, `output`, `cache_write`, `cache_read` (absent when there are none). |
| `unmeasured_sessions` | number | Sessions of the group without a token count (absent when there are none). |

## `spruce log [-n N]`

| Field | Type | Meaning |
|---|---|---|
| `main` | string | Name of main (`origin/main`, or `main` when local). |
| `commits` | array of object | First-parent commits of main, newest first. |
| `commits[].commit` | string | Commit. |
| `commits[].title` | string | First line of the message. |
| `commits[].time` | string | Author time. |
| `commits[].branch` | string or null | Task branch it lands (`Spruce-Branch`); `null` for a commit that is not a spruce landing. |
| `commits[].head` | string or null | Branch head that was landed (`Spruce-Head`). |
| `commits[].author` | string or null | Who started the branch (`Spruce-Author`). |
| `commits[].merged_by` | string | Who landed it: `Spruce-Merged-By`, else the committer. |
| `commits[].merged_by_source` | string | `trailer` or `committer`. |
| `commits[].journals` | array of string | Journal sessions of the task (`Spruce-Journal`). |
| `commits[].landed_via` | string or null | `agent`: landed by `spruce merge --agent` (`Spruce-Landed-Via`); `null` for every other landing. |
| `commits[].sponsor` | string or null | The person the agent landed it for (`Spruce-Sponsor`), as the landing says; `spruce verify` checks it. |
| `commits[].review` | string or null | The commit of the branch's metadata whose reviews path owners were counted by (`Spruce-Review`); `null` when the landing names none. |
| `commits[].pr` | object or null | The GitHub PR of the task that landed it (or attached to the commit with `spruce pr attach`): the `pr` object of [`spruce pr`](#spruce-pr). |

## `spruce verify`

Exit 0 without violations; with violations exit 1, `ok` is `false`, `error.kind` is `violations`, and the fields
below are next to `error`.

| Field | Type | Meaning |
|---|---|---|
| `violations` | number | Violations of landings and marks together, not counting accepted ones. |
| `accepted` | number | Violations of landings accepted in `.spruce/verify.toml` on main: listed, not counted. |
| `warnings` | array of object | Stale entries of `.spruce/verify.toml`: `kind` (`accept_not_checked`: the commit is not a checked commit of main; `accept_nothing`: it has no violations; `accept_unused_kind`: it has no violation of a kind the entry lists), and policy files of main that are not in force (`policy_not_trusted`: the commit changed the file and did not pass, so landings are judged by the version before it), `commit`, `message`. Not violations. |
| `people` | bool | A people file is in force at the head of main: `.spruce/people.toml` of main, or `<git common dir>/spruce/people.toml` when main has none (otherwise landers are not checked, but see `unknown_lander` below). |
| `people_file` | string or null | That file: `.spruce/people.toml` (main's), or the absolute path of the local one; null: neither. |
| `verify_file` | string or null | The accepted-exceptions file in force: `.spruce/verify.toml` (main's), or the absolute path of the local one (`<git common dir>/spruce/verify.toml`); null: neither. |
| `before_spruce` | number | Older commits of main, from before the first spruce landing: not checked. |
| `boundary` | string or null | The commit right below the first spruce landing: the policy it had is trusted as it was. null: no landing is checked, or nothing is below it. |
| `landings` | array of object | Every checked commit of main: the fields of `log`'s `commits[]`, plus `role` (string or null: the lander's role in `people.toml`), `on_behalf_of` (string or null), `violations` (array of `kind`, `message`, `accepted`: bool, and `paths`, array of string, in the kinds about protected files) and `accepted` (string or null: the reason from `.spruce/verify.toml` when some of its violations are accepted), `record_pending` (bool: with a local main, a landing not on the remote's main yet whose record here is missing or still open, as a fetch left it; not a violation). |
| `landings[].violations[].kind` | string | `no_trailers` (not a spruce landing), `no_meta`, `meta_not_merged`, `meta_other_commit`, `agent_landed`, `unknown_lander`, `no_sponsor` (see below); and about files that `.spruce/owners` of the commit before protects, named in `paths`: `owner_approvals_missing` (the reviews the landing names lack approvals), `owner_evidence_missing` (it names none, or none of its branch, or the record here is a public copy, which has no reviews), `owner_rules_invalid` (it landed while the rules could not be used); about signatures: `signature_missing`, `signature_wrong_key`, `signature_invalid`, `signature_unavailable`, `signature_revoked` (below); `policy_malformed` (it brought a `people.toml` or `verify.toml` that cannot be used, repaired since, or landed while the one of `boundary` could not be). |
| `landings[].signature` | object | Who signed the commit: the fields below. |
| `landings[].signature.status` | string | `verified`, `missing`, `wrong_key`, `invalid`, `unavailable`, `revoked` or `not_authenticated` (table below). |
| `landings[].signature.required` | bool | The lander has a `signing_key` in the policy. |
| `landings[].signature.authenticated` | bool | The lander's own signature was verified: `true` with `verified` only. |
| `landings[].signature.participant` | string or null | The entry of the people file the landing is judged as, `Name <email>`; null: none. |
| `landings[].signature.format` | string or null | `ssh`, `openpgp` or `x509` (not supported), when the signature was looked at: that is, when a `signing_key` or `[github]` asks for it. |
| `landings[].signature.fingerprint` | string or null | The full fingerprint of the key of a valid signature. |
| `landings[].signature.signer` | string or null | `personal`: the lander's own key; `github`: a key of `[github] signing_keys`; null: no signature, or by none of these. |
| `landings[].signature.message` | string | The same for people. |
| `landings[].judged_by` | string or null | Where the people file in force right before the landing is from: the commit of main that brought it (or `boundary`), `local` (the local file, as it is today: it has no history), or null: there was none. |
| `landings[].policy_change` | object or null | What the landing changed of the policy: `files` (array of string: `.spruce/people.toml`, `.spruce/verify.toml`, and `.spruce/config.toml` when `merge.agent` changed) and `trusted` (bool: it passed, so later landings are judged by the change). null: nothing. |
| `marks` | array of object | Every mark, and every `refs/marks/*` without metadata, by name. |
| `marks[].name` | string | The mark. |
| `marks[].target` | string | The target in its `mark.toml` (for `no_meta`: what `refs/marks/<name>` points to). |
| `marks[].violations` | array of object | `kind`, `message` and `accepted` (always `false`: marks are not accepted). Kinds: `move_not_forward` (a `move` to a commit that does not descend from the previous target), `rollback_not_back` (a `rollback` that does not go back), `silent_move` (another event changed the target), `ref_mismatch` / `ref_missing` (`refs/marks/<name>` is not the target: moved with plain git), `target_off_main`, `no_meta` (`refs/marks/<name>` without `refs/spruce/marks/<name>`). |

Who may land: every landing is judged by the policy in force right before it (`judged_by`), which is `.spruce/people.toml`,
`.spruce/verify.toml` and `merge.agent` as the landings before it that passed left them, not by the files read now.
`agent_landed`: a landing by an `agent` that is not `landed_via` `agent`, or one that is while the policy did not allow it;
`unknown_lander`: the lander, or that agent, was not listed; `no_sponsor`: no listed person answered for it, or `sponsor`
is another one. Where `judged_by` is null there was no list: landings by people and other programs are then not checked, but
one that is `landed_via` `agent` is `unknown_lander` as soon as main has a `.spruce/people.toml`, brought by that very
landing or by a later one. The file read now allows nothing from before it.
See [How the policy changes](teamwork.md#how-the-policy-changes).

`signature.status` and the violation it is when the lander has a `signing_key` (`required`):

| `signature.status` | Violation | Meaning |
|---|---|---|
| `verified` | | A valid signature with the lander's own key. |
| `missing` | `signature_missing` | The commit is not signed. |
| `wrong_key` | `signature_wrong_key` | A valid signature with another key, which `fingerprint` names. |
| `invalid` | `signature_invalid` | The signature does not match the commit, or cannot be parsed. |
| `unavailable` | `signature_unavailable` | It cannot be verified here: no public key, or no `ssh-keygen` or `gpg`. |
| `revoked` | `signature_revoked` | `signing_key = "revoked"`: no signature counts. |
| `not_authenticated` | | No `signing_key` to ask for (`required` is `false`), or nobody listed: the name is what the commit says. Never a violation by itself. |

Exit codes: 0 no violations; 1 violations; and with an `error.kind` in place of the fields above: 2 for a policy file that is
malformed now (`bad_people`, `bad_verify_toml`), 8 for a main or a policy that is not here whole (`incomplete_history`: a
shallow clone; `policy_unreadable`: an object is missing).

## `spruce mark`

A mark as every `spruce mark` command gives it (`mark`, or `marks[]` in `list`):

| Field | Type | Meaning |
|---|---|---|
| `mark.name` | string | The mark. |
| `mark.target` | string | The commit on main it points to (`refs/marks/<name>`). |
| `mark.title` | string | First line of the target's message. |
| `mark.behind` | number | First-parent commits of main after the target (0: at the head of main). |
| `mark.paused` | bool | Paused: `move` is refused until `resume`. |
| `mark.paused_reason` | string or null | Why. |
| `mark.paths` | array of string | Paths the mark cares about (`create --paths`); empty: everything. |
| `mark.created` | string | When it was created. |
| `mark.author` | string | Who created it (`Name <email>`). |

`mark list` (also plain `spruce mark`, `spruce marks`): `marks`, an array of the above, sorted by name.
`mark create`: `mark`. `mark delete`: `deleted` (the name) and `target` (where it pointed).

`mark move`, `rollback`, `pause`, `resume` and `log`:

| Field | Type | Meaning |
|---|---|---|
| `mark` | object | The mark after the change. |
| `from` | string | Its target before. |
| `to` | string | Its target after. |
| `changed` | bool | Something was written (`false`: a move to the target it already has, a pause of a paused mark, a resume of a running one). |
| `text` | string | `log` only: the entry. |

`mark show NAME`: `mark` and its events:

| Field | Type | Meaning |
|---|---|---|
| `events` | array of object | Newest first, down to its creation. |
| `events[].commit` | string | The event's commit in `refs/spruce/marks/<name>`. |
| `events[].time` | string | When. |
| `events[].author` | string | Who (`Name <email>`). |
| `events[].kind` | string | `create`, `move`, `rollback`, `pause`, `resume`, `log` or `check`. |
| `events[].message` | string | The commit message: `create <sha>`, `move <old>..<new>`, `rollback <old>..<new>[: reason]`, `pause[: reason]`, `resume`, `log: <text>`, `check: pass <sha>`, `check: fail <sha>`. |
| `events[].target` | string | The target after the event. |
| `events[].paused` | bool | Paused after the event. |
| `events[].text` | string or null | The log entry, the reason of a rollback or pause, or a check's result (`pass <sha>`, `fail <sha>`). |

Errors: `bad_mark_name`, `mark_exists`, `unknown_mark`, `unknown_commit`, `not_on_main`, `no_main`, `no_text` (exit 2);
`not_forward`, `not_backward` (with `target` and `requested`), `mark_paused` (exit 5); `busy` (exit 3, with `mark`
and `elapsed_ms`): the mark kept changing on the remote for 30 s of retries.

### `spruce mark follow`

With `--json`, stdout is JSON lines: one per event, then the result (with `--once`) or the error that stopped it, each
on one line. The commands' own output goes to stderr. Every event has `event` and `mark`:

| `event` | Fields | When |
|---|---|---|
| `check` | `commit`, `previous` | `--check` starts on the candidate (`commit`); `previous` is the mark's target. |
| `check_pass`, `check_fail` | `commit`, `code` | It ended (`code`: its exit code, -1 when killed by a signal). |
| `move` | `from`, `to`, `ran` | The mark moved; `ran: false` when `main` changed none of its paths (nothing runs). |
| `run` | `commit`, `previous` | `--run` starts. |
| `run_ok`, `run_fail` | `commit`, `code` | It ended. |
| `rollback` | `from`, `to`, `reason` | After a failed deploy: the mark was paused and rolled back. |
| `step` | `for` (`check` / `run`), `commit`, `step` | A command printed `::step NAME`; logged in the mark. |
| `up_to_date`, `paused`, `held` | `target`, `commit`, `reason` | Without `--once`, when the state changes: the mark is at `main`; it is paused (`reason`); the head of `main` (`commit`) failed its check before. |
| `error` | `code`, `kind`, `message` | Without `--once`: an iteration failed (offline, a race); it goes on. |

The result of `--once` (on failures, next to `error`):

| Field | Type | Meaning |
|---|---|---|
| `outcome` | string | `deployed`, `moved` or `up_to_date` (`ok: true`, exit 0); failures: `check_failed` / `held` (`check_failed`, exit 1), `paused` (`mark_paused`, exit 5), `run_failed` (exit 5). |
| `mark` | object | The mark afterwards. |
| `from` | string | Its target before. |
| `commit` | string or null | The candidate (the head of `main`), when there was one. |
| `code` | number or null | Exit code of the command that failed. |
| `recorded_before` | bool | `check_failed` only: the check failed in an earlier run (nothing ran now). |

### `spruce mark watch`

`mark` (the mark now), `before` (`target`, `paused`: what it was compared with) and `changed` (`target`, `paused`, or
both). On timeout: `timeout` (exit 3) with `mark`. An unknown mark is `unknown_mark` (exit 2).

## `spruce lock` / `spruce unlock` / `spruce locks`

| Field | Type | Meaning |
|---|---|---|
| `locked` | array of string | `lock`: the paths the branch now holds. |
| `added` | array of string | `lock`: those newly locked by this call. |
| `released` | array of object | `unlock`: the locks removed. |
| `locks` | array of object | `locks`: every lock: `path`, `branch`, `owner`, `time`, `reason`. |
| `required` | array of string | `locks`: the `[locks] required` globs. |

A refused checkpoint, `finish`, `ready` or `merge` exits 5 with `error.kind` `locked` (data: `path`, `lock`) or
`lock_required` (data: `path`).

## `spruce records` (`publish`, `discard`)

`lock`, `locks` and `review` add `records` (as in `status`) when records are local. `doctor` always has it, with the
same fields, types and counting rules: `mode`, `reason`, `pending`, `conflicts`, `held`, `conflicted`.

`spruce records`: `records` (as in `status`) and `count` (number: records in this clone).

| Field | Type | Meaning |
|---|---|---|
| `publish` | array of object | `publish`: the records that go (or would go) to the remote: `ref`, `state` (`only_here`, `newer_here`, `newer_on_remote`, `diverged`), `status` and `title` (of a task, else empty). |
| `commits` | number | Commits the remote gets with them. |
| `diverged` | array of object | Records changed on both sides, still to be decided (`--diverged ours\|theirs`); as in `publish`. |
| `remote` | string or null | The remote's URL, without a password. |
| `published` | bool | It was done (`--yes`); records go to the remote from then on. |
| `discard`, `discarded` | array of object, bool | `discard`: the same for records deleted or replaced here. |

While records are shared, `publish` and `discard` are about the ones in conflict and the ones held; those that wait go
with the next push.

Errors: `records_local` (exit 2: `records = "local"` is set), `records_diverged` (exit 5: `--yes` without
`--diverged`), `busy` (exit 3: a record changed meanwhile; nothing is lost, run it again).
Any command that would push a record in conflict: `record_conflict` (exit 5; data: `ref`, `here`, `remote` as in
`conflicted`).

## `spruce split NAME --paths P...`

| Field | Type | Meaning |
|---|---|---|
| `branch` | string | The task split. |
| `new` | string | The new task. |
| `moved` | array of string | Files whose changes moved to the new task. |
| `kept` | array of string | Files the task still changes. |
| `base` | string | The base both share. |
| `head` | string | The task's new checkpoint (without the moved changes). |
| `new_head` | string | The new task's head. |

## Structural merges in `spruce merge` and `spruce pull`

Both report `structural` (array of string): the files the code merge driver merged by declarations because a line
merge conflicted (empty when none).

## `spruce push --dry-run`, `spruce finish --dry-run`

They fetch, send nothing and leave the clone's refs, objects and files as they are (but for `.git/spruce/anonymous.key`,
made when public copies would go and the clone has none yet). A push that would be refused is refused here with the same
error. `spruce merge NAME --dry-run` has `would_send` too.

| Field | Type | Meaning |
|---|---|---|
| `dry_run` | bool | `true`. |
| `branch` | string | The task. |
| `head` | string | The commit that would go. |
| `uncommitted_changes` | bool | `push`: there are changes that would not go. |
| `would_commit` | bool | `finish`: the uncommitted changes would be committed first; `head` is that commit, whose id differs in the real run (the time). |
| `description` | string | `finish`: the description it would have. |
| `would_send` | object | See below. |

`would_send`:

| Field | Type | Meaning |
|---|---|---|
| `destinations` | array of object | Each place that gets something; empty: nothing would be sent. |
| `destinations[].role` | string | `project`, `journal` (the journal repository of `journal.mode = "remote"`) or `pr` (the fork a PR comes from). |
| `destinations[].remote` | string or null | The git remote's name, when it has one. |
| `destinations[].push_urls` | array of string | Where the push goes, without passwords. |
| `destinations[].visibility` | string | `public`, `private` or `unknown`: as `gh` says of a repository on github.com. Take `unknown` for public. |
| `destinations[].repository` | string or null | `owner/name` on github.com. |
| `destinations[].reason` | string or null | Why it is `unknown`. |
| `destinations[].branches` | array of object | `ref`, `name`, `change` (`create`, `update`, `replace`: does not go on from what is there, `delete`), `from` and `to` (string or null: the commit there now, and the new one), `first` (bool: it is not there yet), `commits` (array of `id`, `summary`; newest first, at most 200; a checkpoint's summary is empty) and `commit_count` (number: all of them). |
| `destinations[].records` | array of object | Records of spruce, also earlier ones that wait: `ref`, `name`, `change`, `from`, `to` and `first` as above, `kind` (`task`, `mark`, `mark_target`: the commit a mark points to, `locks`), `files` (array of string) and `copy_of` (string or null: an anonymous copy goes, and this is the record's name here; `name` and `ref` are the ones there). |
| `destinations[].journals` | object or null | `kind` (`full` or `metadata`: which copy goes), `sessions`, `contains` (of all sessions) and `refused` (array of string: sessions the place would not take, because it has steps that are not here). |
| `destinations[].journals.sessions` | array of object | `session` (its name here; of `metadata` only an identifier goes, the one in `ref`), `ref`, `from`, `to`, `first` and `contains` of each. |
| `destinations[].bytes` | object | `code_and_records`, `journals`, `total` (number or null): the size on this machine of the objects the place is not known to have; the transfer is about that. |
| `destinations[].first_public` | object or null | What becomes readable there for the first time: `refs` (array of string) and `new_kinds` (array of string: `branches`, `tasks`, `marks`, `locks`, `journals_full`, `journals_metadata` of which the place had nothing). `null`: the place is private. |
| `journals_stay` | string or null | Why no journals go. |
| `journals_error` | string or null | The push would go on without the journals, and say this. |
| `notes` | array of string | For people: what else to know. |

`contains` is read from the steps that would go, whatever the settings are:

| Field | Type | Meaning |
|---|---|---|
| `prompts`, `replies`, `output`, `snapshots` | bool | There are texts of prompts, replies of the agent, output of commands, snapshots of files. |
| `counts` | object | Numbers of steps (`steps`) and of those with `prompts`, `replies`, `thinking`, `commands` (commands and tool input), `output`, `snapshots`, `other_text` (steps of other types with text); and of files: `transcripts` (a whole talk: `prompts`, `replies` and `output` are true with one), `attachments`. |

## `spruce merge NAME [--agent EMAIL [--head COMMIT]]`

| Field | Type | Meaning |
|---|---|---|
| `merged` | string | The branch landed. |
| `commit` | string | Its squash commit on main. |
| `tree` | string | The squash commit's tree. |
| `main_before` | string | Main it was merged into (the squash commit's parent). |
| `head` | string | The branch head that was landed. |
| `was_ready` | bool | It was marked ready at `head` (false only with an override). |
| `stat` | string | `git diff --shortstat` of main and the merged tree. |
| `journals` | array of string | Journal sessions named in the commit (`Spruce-Journal`). |
| `auto_pull` | object | `updated`, `skipped`: the other worktrees main was brought into. One in `updated` that was not pushed has a `note`; with it `reason` (`safe_blocked`, `safe_not_inspected`) when safe mode refused the push. |
| `structural` | array of string | See above. |
| `policy_override` | object or null | `--override` let it past the merge policy: `reason` and `bypassed`, as in `branch list`; `null` when nothing was in its way, also with `--override`. |
| `path_owners` | object or null | The protected files it changed on main and who approved them: see [path owners](#path-owners). `null`: main had no `.spruce/owners`. |
| `agent_landing` | object or null | With `--agent`: `method` (string: `agent`), `agent` and `sponsor` (string: `Name <email>`, as `.spruce/people.toml` had them). `null` without. |
| `pr_completion` | array of object | What became of the GitHub pull requests of landings: of this one, and of earlier ones that still waited. Empty: there was nothing to do. |
| `pr_completion[].branch` | string | The task. |
| `pr_completion[].pr` | string | `owner/name#n`. |
| `pr_completion[].url` | string | The pull request. |
| `pr_completion[].commit` | string | The landing commit on main. |
| `pr_completion[].state` | string | `closed` (spruce commented and closed it), `already_closed` (closed or merged before: no comment), `pending` (GitHub or the remote did not take all of it: tried again), `left` (not what was landed any more: left as it is), `off` (`pr.close_after_merge = false`) or `cancelled` (the landing was reverted). |
| `pr_completion[].comment` | string or null | The URL of spruce's comment about this landing. |
| `pr_completion[].branch_deleted` | bool | The source branch was deleted (`pr.delete_branch_after_merge`). |
| `pr_completion[].why` | string or null | Why it is `pending` or `left`, or why the source branch stays although it may be deleted. |
| `pr_completion[].retry` | string or null | With `pending` and `left`: the command that tries again. |

With `--dry-run` (nothing is written): `mergeable` (true), `certified` (bool: not `--offline`), `ready`, `tree` (the
merged tree), `stat`, `main` (the main it was merged with), `head` (the head it would land), `structural`,
`policy_override` (what a landing with this `--override` would record), `path_owners` and `agent_landing` (as above),
`would_send` (what the landing would send, as in
[`spruce push --dry-run`](#spruce-push---dry-run-spruce-finish---dry-run)) and `would_refuse` (null, or `kind` and
`message` of what the landing would still be refused for: no description, uncommitted or unpushed changes; `would_send` is
null then). With `--offline` both are null.
A refused merge has `error.kind` `main_moved` (data: `main`, the main now; `tree` and `expected_main` /
`expected_tree` when the library caller set them), `conflict` (data: `conflict_paths`, `certified`, `main`) or
`parent_open` (data: `parent`), among others. One of a branch that has landed is `already_merged` (exit 2; data:
`merged_as`, `merged_by`).

With `--agent` also: `agent_override` (exit 2: `--override` is not for agents), `bad_trailer` (exit 2, library: a trailer of
the caller's that starts with `Spruce-`), and `head_moved` (exit 5; data: `head`, the branch's head now, and
`expected_head`, the one of `--head`): check the new head, then `spruce finish` and land that. When the push did not
get an answer spruce fetches to see whether it arrived; if it cannot tell, the error is that of the push (`network`,
`remote_rejected`, ...) and `recommended_next_commands` has `spruce branch show NAME`: look before another try.

### What the merge policy refuses

Every landing, a `--dry-run`, a `--stack` and the viewer's button too, ends with exit 9 and `error.kind` `merge_policy`
when the branch lacks something at exactly the commit that would land. Nothing is changed then. The object has:

| Field | Type | Meaning |
|---|---|---|
| `blockers` | array of object | Every condition that is not met; with `--stack`, those of every branch of the stack. |
| `blockers[].kind` | string | `not_ready` (not marked ready at this commit), `changes_requested` (the last verdict there is a change request, or a thread waits for a requested fix), `missing_approvals` (fewer than `merge.required_approvals` authors approve it), `missing_checks` (checks of `merge.required_checks` have no result at this commit), `failed_checks` (their last result there is a failure), `missing_owner_approvals` (owners of protected files have not approved what lands) or `invalid_owner_rules` (`.spruce/owners` on main, or the one the branch brings, cannot be used). `--override` lets all past but these last two. And of a landing with `--agent`: `agent_landing_off` (`merge.agent` is not `true` on main, or `false` in the personal config), `agent_not_registered` (no entry with that address and `role = "agent"`, or the people file cannot be read) or `no_sponsor` (its `on_behalf_of` is missing or names no listed person). |
| `blockers[].branch` | string | The branch. |
| `blockers[].head` | string | The commit that would land. |
| `blockers[].ready_head` | string or null | The commit it was marked ready at. |
| `blockers[].approvals` | number | Authors whose last verdict at `head` is an approval; with `--agent` without those that do not count for it: the agent, the task's author, the git identity here. |
| `blockers[].required_approvals` | number | How many it takes. |
| `blockers[].message` | string | For people. |
| `blockers[].next` | array of string | What removes this blocker; `recommended_next_commands` has those of all. |
| `blockers[].threads` | array of string | Only in `changes_requested`, when there are any: the ids of the threads whose requested fix is not resolved; with `--agent` also those that the agent, the task's author, the git identity here or someone unknown resolved with nothing committed since the fix was requested. |
| `blockers[].checks` | array of string | Only in `missing_checks` and `failed_checks`: the names of the checks. |
| `blockers[].path_owners` | object | Only in the two kinds about path owners: see below. |

A reason of `--override` that is empty or has several lines is `bad_override` (exit 2). A `merge.required_approvals` that
is no whole number, or below 0, a `merge.required_checks` that is no list of names, and a `merge.agent` that is neither
`true` nor `false`, are `bad_merge_policy` (exit 2), from every command.

### Path owners

`path_owners` of `status`, of a landing and its `--dry-run`, and of the blockers, when main has `.spruce/owners` (for a
stacked branch: main as the open ones below will leave it):

| Field | Type | Meaning |
|---|---|---|
| `path_owners.satisfied` | bool | Nothing is missing. |
| `path_owners.error` | string or null | Why the owners cannot be asked: rules that cannot be used (`<file>:<line>: ...`), or a conflict with main. |
| `path_owners.paths` | array of object | Every protected file the landing changes on main, those with all their approvals too. A rename is two: one `deleted`, one `added`. |
| `path_owners.paths[].path` | string | The file. |
| `path_owners.paths[].change` | string | `added`, `modified`, `mode_changed`, `type_changed` or `deleted`. |
| `path_owners.paths[].rule` | string | The line that protects it: `.spruce/owners:4` or `.github/CODEOWNERS:2`. |
| `path_owners.paths[].pattern` | string | The pattern of that line. |
| `path_owners.paths[].owners` | array of string | Everyone whose approval counts, as the line names them. |
| `path_owners.paths[].required_approvals` | number | How many different owners must approve. |
| `path_owners.paths[].approved_by` | array of string | Owners who approve what lands: `Name <email>` or `github:@login`. |
| `path_owners.paths[].stale` | array of object | Approvals of owners that do not count for this file: `author`, `head` (the commit reviewed) and `reason`: `changed_since` (another version of the file lands), `not_in_review` (that commit did not change the file) or `unverifiable` (the commit or its base is not in this clone). |
| `path_owners.paths[].remaining` | number | Approvals still missing. |
| `path_owners.paths[].possible_approvers` | array of string | While some are missing: owners any of whom may give one; not all of them have to. |
| `path_owners.paths[].satisfied` | bool | None is missing for this file. |
| `path_owners.approve_with` | string | What an owner runs. |

## `spruce merge --stack NAME`

| Field | Type | Meaning |
|---|---|---|
| `merged` | array of string | The branches landed, bottom of the stack first. |
| `landings` | array of object | `branch`, `commit` (its landing commit), `policy_override`, `path_owners` and `agent_landing` (as above) for each. |
| `pr_completion` | array of object | As above, for the pull requests of all of them. |

With `--agent` everything that can be known is asked of the whole stack first, each branch against main as the ones below
it leave it, and one refusal moves nothing. An error after some have landed has `landings` with those.

`spruce start` reports `branch`, `base`, `head` (the first checkpoint when started from a journal step, else
`base`), `parent` (`--on`: the branch it is stacked on) and `forked_from` (`--from-step`: `session`, `step`).

## `spruce branch wait [NAME]`

| Field | Type | Meaning |
|---|---|---|
| `name` | string | The branch. |
| `event` | string | The first of `events`. |
| `events` | array of string | What happened, in this order: `merged`, `closed`, `review`, `ready`, `pushed`, `main` (only those waited for). |
| `comments` | array of object | `review`: the new review comments (`time`, `author`, `verdict`, `head`, `text`, as in `spruce review`); otherwise empty. |
| `threads` | array of object | `review`: the [threads on lines](#a-thread) that are new or were answered, resolved or reopened, as they are now; otherwise empty. |
| `state` | string | The state now (`META.HEAD.MAIN`, full commit ids, `-` for a missing one): pass it as `--from` to the next wait. |
| `before` | string | The state it was compared with. |
| `branch` | object | The branch now, as in `spruce branch list` (`status`, `ready`, `head`, `merged_as`, `closed_reason`, …). |
| `main` | string or null | The head of `main` now. |

`recommended_next_commands`: `spruce review NAME` after a review, `spruce pull` after `pushed` or `main` (on the
branch itself), `spruce status` after `merged`, `spruce branch show NAME` after `closed` or `ready`; while the branch is
open, last, the wait to run next (`spruce branch wait NAME --from STATE`). On timeout: `timeout` (exit 3) with `name`,
`waited_for`, `state`, `before`, `branch`, `main`, and that same next wait. Errors: `unknown_branch`, `bad_event`,
`bad_state` (exit 2).

## `spruce branch revisions [NAME]` and `spruce branch interdiff`

`branch revisions`:

| Field | Type | Meaning |
|---|---|---|
| `branch` | string | The task. |
| `revisions` | array of object | Oldest first: `n`, `head`, `base` (merge base with main then), `time`, `desc` (hash of the description). |
| `reviewed_head` | string or null | Head of the last review verdict. |

`branch interdiff`:

| Field | Type | Meaning |
|---|---|---|
| `branch` | string | The task. |
| `from`, `to` | object | `n` (revision number or null), `head`, `base`. |
| `rebased` | bool | `from` was replayed onto `to`'s base (main moved in between). |
| `approximate` | bool | Replaying conflicted: the comparison is approximate around those files. |
| `stat` | string | `git diff --shortstat` line. |
| `files` | array of string | Changed paths. |
| `diff` | string | The diff. |

## `spruce op log [-n N]`

Operations of this clone that moved refs, newest first (`spruce op show N` gives `op`: one of them).

| Field | Type | Meaning |
|---|---|---|
| `ops` | array of object | Operations, newest first (default 20). |
| `ops[].seq` | number | Its number: 1, 2, 3, … in the order they ran. |
| `ops[].op` | string | `start`, `commit`, `push`, `pull`, `finish`, `ready`, `merge`, `close`, `reopen`, `adopt`, `merged`, `review`, `desc`, `switch`, `revert`, `undo`, `mark create`, `mark move`, `mark rollback`, `mark pause`, `mark resume`, `mark log`, `mark delete`, … |
| `ops[].args` | array of string | Its command line (library calls: the method and its main arguments; the viewer: `(viewer)` and the action). |
| `ops[].actor` | string | `Name <email>` of whoever ran it. |
| `ops[].time` | string | When it ran. |
| `ops[].branch` | string or null | Branch checked out then. |
| `ops[].refs` | array of object | Refs it moved. |
| `ops[].refs[].ref` | string | Ref name (`refs/heads/x`, `refs/spruce/branches/x`, `refs/marks/x`, …). |
| `ops[].refs[].scope` | string | `local` (this repository) or `remote` (the ref on the remote). |
| `ops[].refs[].before` | string or null | Commit before; `null`: the ref did not exist. |
| `ops[].refs[].after` | string or null | Commit after; `null`: the operation deleted it. |
| `ops[].format` | number | Format of the entry. |
| `ops[].undoes` | number or null | This operation undid operation N. |
| `ops[].undone_by` | number or null | Operation N undid this one. |

## `spruce op undo [N]`

| Field | Type | Meaning |
|---|---|---|
| `undid` | number | The operation that was undone. |
| `op` | string | What it was, as `ops[].op`. |
| `notes` | array of string | What was done about it, for people. |
| `pr_completion` | array of object | As in [`spruce merge`](#spruce-merge-name---agent-email---head-commit), when it undid a landing. |

## `spruce why PATH` and `spruce why PATH:LINE`

For a file:

| Field | Type | Meaning |
|---|---|---|
| `path` | string | The file. |
| `tasks` | array of object | Tasks that changed it, newest first. |
| `tasks[].commit` | string | Landing commit. |
| `tasks[].title` | string | Its title. |
| `tasks[].branch` | string | Task branch. |
| `tasks[].branch_from` | string or null | How the branch was found; the values are the same as `branch_from` for a line. |
| `tasks[].merge_commit` | string or null | Full sha of the merge commit that landed it on main, or null. |
| `tasks[].time` | string | When it landed. |
| `tasks[].prompts` | array of object | Prompts of the task's journal: `session`, `source`, `seq`, `time`, `text`. |
| `tasks[].pruned_sessions` | array of object | Sessions of the task whose journal was pruned: `session`, `source`, `pruned` (when), `events` (how many it had). Their prompts are not in `prompts`. |
| `tasks[].pr` | object or null | The task's GitHub PR (the `pr` object of [`spruce pr`](#spruce-pr)). |
| `prs` | array of object | The PRs of those tasks, each once. |

For a line:

| Field | Type | Meaning |
|---|---|---|
| `path` | string | The file. |
| `line` | number | The line. |
| `text` | string | Its text. |
| `commit` | string | Commit that last changed it. |
| `title` | string | That commit's title. |
| `branch` | string | Its task branch. |
| `branch_from` | string or null | How `branch` was found: `commit` (the commit's own `Spruce-Branch` trailer, as a `spruce merge` squash writes it), `merge` (the trailers of the merge commit that brought the commit onto main: `git merge --no-ff`, a Merge button, a merge train), `metadata` (branch metadata: the branch recorded as landed by that merge or commit, or a branch whose base..head holds the commit), `current_branch` (the current branch: an uncommitted line, or a checkpoint no branch holds). Null when there is no branch. |
| `merge_commit` | string or null | Full sha of the merge commit on main's first-parent chain that brought the commit in, or null when the commit sits on that chain itself (a squash landing or a direct commit). |
| `step` | object | The journal step that wrote the line: `session`, `source`, `seq`, `time`, `type`, `summary`, `details_removed` (bool: its journal was pruned, only what is said here is left), and `prompt` (`seq`, `time`, `text`: the prompt it answered; null when the details were removed). |
| `pruned_sessions` | array of object | As `tasks[].pruned_sessions`, of the line's task. |
| `pr` | object or null | The task's GitHub PR (the `pr` object of [`spruce pr`](#spruce-pr)). |
| `pr_comments` | array of object | The PR's line comments on this line (by the PR's diff numbering, then or now): the `line_comment` entries of `pr.toml` (`id`, `author`, `time`, `body`, `path`, `line`, `original_line`, `side`, `commit`, `reply_to`, `url`, ...). |

## `spruce explain PATH`

The [path class](configuration.md#path-classes) of a path and the rule behind it.

| Field | Type | Meaning |
|---|---|---|
| `path` | string | The path relative to the worktree root. |
| `is_dir` | bool | A folder (on disk, or named with a trailing `/`). |
| `class` | string | `cache`, `local`, `hidden` or `source`. |
| `at` | string | Where the rule matched: the path itself or one of its folders. |
| `rule` | object or null | The deciding rule: `class`, `pattern` (a glob or `secret`), `origin` (`kind`: `built_in`, `config` with `file` and `line`, `old_key` with `key`). Null when no rule matches (`source`). |
| `tracked` | bool | git tracks it (then it is source for copying, whatever the class). |
| `ignored` | bool | git ignores it. |
| `copied` | bool | A new worktree gets it from the main one (`cache` or `local`, ignored, untracked). |
| `snapshotted` | bool | Journal snapshots keep it (when git does not ignore it). |

## `spruce pr`

The `pr` object (in the task's `branch.toml` too): `host` (`github.com` or an Enterprise host), `repo`
(`owner/name`), `number`, `url`, `author` (GitHub login), and when known `head_repo` (`owner/name` of the PR's
branch), `head_branch`, `remote` (where `spruce push` also pushes the task's code: a remote name, or the fork's
URL after `pr open` to a fork).

| Command | Fields |
|---|---|
| `pr adopt N` | `branch`, `head`, `pr`. |
| `pr open [TASK]` | `branch`, `pr`. |
| `pr sync [TASK]` | `branch`, `synced`: `branch`, `pr`, `state` (`open`, `draft`, `merged`, `closed`), and counts of what was new: `comments`, `reviews`, `line_comments`, `events`, `checks`, `commits`, `files` (attachments downloaded), `files_skipped` (kept as links only), `verdicts` (reviews turned into spruce review comments), `review_decision` (`APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED` or null), `head` (the PR's head commit); `threads` (number: threads on lines that came from the PR), `sent` (number: messages and resolutions sent to it), `unsent` (array of object: what the PR does not have: `thread`, `message` (the id of the message, or `resolution`), `reason`), and `changes_requested` (bool: as in `spruce review`); `pr_completion` (array of object: for a task that landed, as in [`spruce merge`](#spruce-merge-name---agent-email---head-commit)). |
| `pr reply [TASK]` | `branch`, `url` (the new comment), `to` (number or null). |
| `pr attach COMMIT N` | `branch`, `commit`, `pr`. |
| `pr list` | `tasks`: `branch`, `pr`, `state` (or `not synced`), `changes_requested` (bool), `comments` (number), `synced` (time or null). |
| `pr show [TASK\|COMMIT]` | `branch`, `pr`, `state`, `title`, `timeline`, `discussion`, `extracted`, `changes_requested` (bool), `threads` (as in [`spruce review`](#a-thread)). |

`timeline` is every item in time order, each with `type`: `body`, `comment`, `review` (`state`: `approved`,
`changes_requested`, `commented`, `dismissed`), `line_comment` (`path`, `line`, `start_line` (number or null: of a range), `side`, `commit`, `reply_to`),
`event` (`event`: `labeled`, `assigned`, `review_requested`, `closed`, `merged`, ...; `detail`) or `check` (`name`,
`status`, `conclusion`, `commit`); and `id`, `time`, `author`, `text`, `url` where they apply (comments, reviews
and line comments in `discussion` also have `author_type`: GitHub's `User`, `Bot`, ...). `discussion` is
`pr.toml` as it is: `title`, `state`, `base`, `head_branch`, `head_sha`, `head_repo`, `review_decision`, `created`, `synced`, `body`
and the lists `comment`, `review`, `line_comment`, `event`, `check`, `commit` (`sha`, `name`, `email`, `login`,
`user_id`, `title`), `author_id` (GitHub's number of who opened it, when known), `file` (`url` without its query, `from`, `fetched`, `path` of the blob in the meta commit,
`sha256`, `size`, `reason` when not fetched: `too_big`, `over_task_cap`, or what the download said), `thread` (which thread of
the review is which there: `id`, `comment`, `node`, `resolved`, `unsent`, `resolution_unsent`, and `message` with the replies). `extracted`
(with `--files DIR`, else null): `url`, `file` of each attachment written.

`spruce search` hits in PR discussions have `type` `pr`, an empty `session`, `step` = the GitHub id (0 for the PR's
own text), `field` (`body`, `comment`, `review`, `line_comment`), and `pr` (`owner/name#n`), `author`, `url`.
`spruce push` has `records_sent` (array of string): refs of the records that waited here and that the remote took after
this push.

`spruce push` gains `pr_push`: null, or `remote`, `pushed`, `error` when the task's PR branch lives on another
remote.

## `spruce sparse` (`list`, `set`, `add`, `disable`)

| Field | Type | Meaning |
|---|---|---|
| `sparse` | bool | The worktree has a sparse checkout (after the command). |
| `cone` | bool | It is in cone mode (directories). |
| `paths` | array of string | The directories checked out, relative to the root (sorted); empty when not sparse. |
| `missing` | array of string | `set`, `add`, `disable`: named directories the tree does not have (yet). |

Errors: `dirty_outside` (exit 4: `set` would leave uncommitted changes outside the new paths, listed in `paths`),
`not_a_directory` (exit 2: a file was named), `not_sparse` (exit 2: `add` in a worktree that has every file),
`not_cone` (exit 2: `add` over hand-written patterns), `bad_path` (exit 2: absolute, `..` or the root).

`spruce clone --path` adds `sparse` (as in `status`), `partial` (bool: a partial clone; `false` when the remote does
not serve filters or the URL is a local path) and `missing`. `spruce start --worktree`, `worktree add` and `agent
run` add `sparse` (as in `status`) for the new worktree.

## `spruce ls [--remote URL|NAME] [-r] [REV] [PATH]`

| Field | Type | Meaning |
|---|---|---|
| `remote` | string or null | The URL read with `--remote` (local paths as `file://` URLs); `null` for this repository. |
| `rev` | string | The revision as given (default `main`). |
| `ref` | string or null | The full ref it named (`refs/heads/main`, `refs/remotes/origin/main`, `refs/marks/prod`); `null` for a commit id. |
| `commit` | string | The commit read. |
| `path` | string | The directory (or file) listed, from the root; `""` for the root. |
| `recursive` | bool | `-r`: every file below `path`. |
| `entries` | array of object | In git's tree order. |
| `entries[].mode` | string | `100644`, `100755`, `120000` (symlink), `040000` (directory), `160000` (submodule). |
| `entries[].type` | string | `blob`, `tree` or `commit` (a submodule). |
| `entries[].id` | string | The object. |
| `entries[].size` | number or null | Bytes of a blob; `null` for a directory or submodule. |
| `entries[].path` | string | From the root of the repository. |

Errors: `unknown_ref` and `unknown_path` (exit 2), `network` (exit 6), `cache_locked` (exit 3: another spruce held
the remote's cache too long).

## `spruce cat [--remote URL|NAME] REV:PATH`

Without `--json` the file's bytes go to stdout as they are. With `--json`:

| Field | Type | Meaning |
|---|---|---|
| `remote`, `rev`, `ref`, `commit` | | As in `spruce ls`. |
| `path` | string | The file, from the root. |
| `mode` | string | Its mode (`100644`, `100755`, `120000`). |
| `id` | string | Its blob. |
| `size` | number | Bytes. |
| `binary` | bool | Not valid UTF-8, or has a NUL byte. |
| `encoding` | string | `utf-8`, or `base64` for a binary file. |
| `content` | string | The text, or its bytes in base64 (RFC 4648, padded). |

Errors as `spruce ls`, and `is_directory` / `is_submodule` (exit 2).

## `spruce run [--rev R] [--take R:PATH]... [--keep] -- CMD`

One line after CMD's own output (CMD writes to the same stdout); the exit code is CMD's, not 0.

| Field | Type | Meaning |
|---|---|---|
| `rev` | string | The commit the worktree was made at. |
| `rev_name` | string | The revision as given (`HEAD` by default). |
| `takes` | array of object | `--take` in order: `rev` (as given), `commit`, `path` (from the root). |
| `dir` | string | The worktree (gone unless `kept`). |
| `exit` | number | CMD's exit code; 128 + N when signal N ended it; 127 when it could not start. |
| `seconds` | number | From the start of `spruce run` to the end of CMD. |
| `kept` | bool | `--keep`: the worktree is still there. |
| `command` | array of string | CMD and its arguments. |
| `journal` | object | Where the run was recorded: `source`, `session`, `step`; or null each, with `error`: why it was not (the exit code is still CMD's; with safe mode on, a run that is not recorded is an error of `spruce run`). |
| `check` | object | Only with `--check`: the [result](#results-of-checks) that was recorded, and `shared` as in [`spruce check record`](#spruce-check-record-name). |

The journal event `run` carries the same object, without `journal`, as its `data`. Errors before CMD starts (nothing is left behind):
`unknown_commit` (exit 2: a revision that names no commit), `bad_take` (exit 2: not `REV:PATH`, or PATH is not in
REV), and with `--check` `check_with_take`, `bad_check_name` and `unknown_branch` (exit 2).

When the result of `--check` could not be stored, the document is an error, with `run`: the object above without `journal`.
The exit code is CMD's when that is not 0, else the error's.

## `spruce check record NAME`

| Field | Type | Meaning |
|---|---|---|
| `check` | object | The [result](#results-of-checks) as it was stored, and: |
| `check.shared` | bool | It went to the remote, for everyone who can read it. `false`: only this clone has it (records are local, there is no remote, or it is not known to be private). |

Errors, exit 2 each, and nothing is recorded: `unknown_branch`, `unknown_commit`, `bad_check_name`, `bad_link`, `bad_time`.

## `spruce safe check [--history]`

One object, `safe`. The exit code is 0 for `clean`, 1 for `findings`, 8 for `inspection_failed`; then `ok` is `false`
and there is an `error` too, as for every failure.

| Field | Type | Meaning |
|---|---|---|
| `safe.status` | string | `clean`, `findings`, or `inspection_failed`: something could not be looked at (there may be findings too). |
| `safe.findings` | array of object | What the rules forbid. No field holds the value found; a name that has one in it is `[hidden]`. |
| `safe.findings[].path` | string | The file, from the root; or, without it: |
| `safe.findings[].record` | string | The record or message: `commit-message`, `branch.toml#description`, `event.json#data.input.command`, ... |
| `safe.findings[].line` | number | The line; absent when the rule is about the name, the size or the format. |
| `safe.findings[].rule` | string | The id of the rule, as `[[safe_exceptions]]` names it. |
| `safe.findings[].revision` | string | `--history`: the commit or tag that has it. |
| `safe.findings[].source` | string | The journal source that has it (`spruce journal sources`), when it is not in the project's git database. `revision` is then a commit of that source's database, or `<session>:<step>` for `local`. |
| `safe.findings[].remediation` | string | What to do. |
| `safe.failures` | array of object | What could not be looked at: `what`, `reason`, and `revision`, `source` as above. |
| `safe.source_exemptions` | array of object | Files whose names only the project's own rule lets through ([docs/privacy.md](privacy.md#an-env-file-that-holds-no-secrets)), each once. They are no findings and do not change `status`; what is wrong with their content is in `findings`. `[]`: none. |
| `safe.source_exemptions[].path` | string | The file, from the root; masked like the path of a finding. |
| `safe.source_exemptions[].rule` | string | The rule as `paths.rules` has it: `source /release.env`; masked like the path. |
| `safe.source_exemptions[].config` | string | The config file that has the rule, from the root: `.spruce/config.toml`. |
| `safe.history` | bool | `--history`. |
| `safe.refs` | number | `--history`: refs looked at, `HEAD` and the sessions of the source `local` with them. |
| `safe.bytes_inspected`, `safe.contents_inspected` | number | What the detectors read. |
| `safe.checks_reused` | number | Contents known to be clean from earlier checks. |

An operation safe mode refuses has the same `safe` next to its `error`, with `status`, `findings` and `failures` only.

## `spruce serve`

With `--json`, as soon as it listens, `spruce serve` prints one line on stdout and keeps serving:

| Field | Type | Meaning |
|---|---|---|
| `url` | string | Base URL, e.g. `http://127.0.0.1:7420/`. |
| `port` | number | The port; with `--port 0` the one the system chose. |
| `pid` | number | Server process (`spruce serve stop` stops it). |
| `read_only` | bool | `--read-only`: no review actions, no background fetch. |
| `already_running` | bool | Present and `true` when a server for this repository was already running (then nothing new is started). |

The one-time login code of a viewer with `--public-url` is not in it, nor in `spruce serve status`: it goes to stderr, once.

Stable links into the viewer:

| Link | Shows |
|---|---|
| `/branch/<name>` | A task branch: description, review, checkpoints, journal. |
| `/branch/<name>?thread=<id>` | The same, with the part of the diff a thread on lines is in. |
| `/journal/<session>` | A journal session. |
| `/journal/<session>/<n>` | Step `n` of a session. |
| `/why/<path>?line=<n>` | Where a file (or one of its lines) came from. |
| `/commit/<sha>` | A commit. |

Older links keep working: `/session/<id>`, `/session/<id>/<n>`, `/why?path=<path>&line=<n>`.

## `spruce serve relay`

None of these has a key or, except `pair`, a code in it.

| Command | Fields |
|---|---|
| `status` | `enabled` (bool); `connection`: `off`, `no_viewer`, `connecting`, `connected` or `failed`; `problem`: the reason in words, or null; `service`: the address, or null when none can be used; `repositories`: `id`, `name`, `path`, `viewer` (one runs), `read_only` (one was started so; null when none runs); `devices`: how many are paired. |
| `enable`, `disable` | `enabled`. |
| `add` | `added`: `id`, `name`, `path` of each repository. |
| `remove` | `removed`: the same. |
| `pair` | `code` (**a secret**), `expires` (RFC 3339), `permission`: `read` or `act`. |
| `devices` | `devices`: `id`, `name` and `kind` (the device's own words), `permission`, `paired` (when), `revoked`. |
| `revoke` | `revoked`: the device, with the same fields. |

Kinds of errors: `relay_off`, `relay_no_service`, `relay_bad_service`, `relay_bad_settings`, `relay_unsafe_storage`,
`unknown_repository`, `unknown_device`.

## `spruce doctor`

One object, whole also when the exit code is not 0: `ok` is `false` then, and `error` has `code` 1 with `kind`
`doctor_blocked`, or 6 with `doctor_network` when every blocker is the network or a login. Warnings leave `ok` `true`. The
text says the same.

| Field | Type | Meaning |
|---|---|---|
| `fsmonitor_daemons` | array of object | macOS: git's fsmonitor daemons of this user: `pid`, `ipc` and `cwd` (paths or null), `leaked` (bool: the repository is gone). |
| `leaked` | number | How many of them are leaked. |
| `fixed` | bool | `--fix` was given. No process is stopped by it: the command for each leaked daemon is in `commands` of the check `fsmonitor`. |
| `tracked_secrets` | array of object | Tracked paths whose class is `local`: `path`, `rule`. |
| `records` | object | As in `status`. |
| `unrecorded` | array of object | As in `journal`: the steps that wait in the queue or were skipped. |
| `journal` | object or null | See below. `null` outside a repository set up with spruce. |
| `journal_space` | object | What the journals take and how they are pruned: see [`spruce journal prune`](#spruce-journal-prune). |
| `publications` | object | What the project's remote has of journals, records and marks; see below. |
| `checks` | array of object | See below, always in the same order. `id` and `scope` together name one. |
| `totals` | object | How many checks there are: |
| `totals.ok`, `totals.warning`, `totals.blocker` | number | Checks with this `severity`. |
| `totals.incomplete`, `totals.not_applicable` | number | Checks with this `status`; the incomplete ones are among the warnings. |
| `repairs` | array of object | What `--fix` did; empty without it. |

`tracked_secrets`, `records`, `unrecorded`, `journal_space` and `publications` are absent when they were not found out:
outside a repository (the last two: one set up with spruce), or when time ran out. `recommended_next_commands` has the `commands` of all checks,
each once.

A check (`checks[]`):

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Stable: `git.version`, `spruce.binary`, `spruce.path`, `repository`, `disk.worktree`, `disk.git`, `disk.journal`, `access.worktree`, `access.git`, `access.spruce`, `access.journal`, `access.temp`, `attributes`, `driver.lock`, `driver.code`, `fsmonitor`, `paths.secrets`, `repository.metadata`, `agent.<name>` (`claude`, `codex`, `gemini`, `cursor`) and, for an agent that is here, `agent.<name>.hooks`, `.command`, `.instructions`, `.duplicate`; `remote.project`, `visibility.project`, `remote.journal`, `visibility.journal`, `signing`, `publications`, `journal.mode`, `journal.delivery`, `journal.content`, `journal.queue`, `journal.transcripts`, `journal.unsent`, `journal.space`. |
| `scope` | string | `machine`, `global` (this user), `project`, `local` (Claude Code's own settings of one person in a project) or `repository`. |
| `severity` | string or null | `ok`, `warning`, `blocker`; `null` when it does not apply. |
| `status` | string | `checked`; `incomplete`: not found out, always a warning; `not_applicable`. |
| `outcome` | string | The answer in one word, e.g. `complete`, `partial`, `old`, `changed`, `malformed`, `duplicate`, `unavailable`, `missing`, `offline`, `timeout`, `not_authorized`, `missing_or_denied`, `locked`, `unknown`; of `publications`: `exposed` (a public remote has full ones), `may_be_exposed` (who can read the remote is not known), `anonymous`, `private`, `none`, `unreachable`, `unread`. New words may come. |
| `reason` | string | One line or more for people. Never the contents of a file, a key or what a tool printed. |
| `agent` | string or null | The agent it is about. |
| `path` | string or null | The file, folder or program it is about. |
| `cause` | string or null | `network` or `auth` for a remote that cannot be used because of that. |
| `commands` | array of string | What to run next, for a POSIX shell. |

A repair (`repairs[]`): `check`, `scope` and `agent` of the check, `path` (string or null), `reason`, and

| Field | Type | Meaning |
|---|---|---|
| `outcome` | string | `repaired`: done and looked at again; `skipped`: left as it is, `reason` says why; `failed`. |
| `backup` | string or null | The copy of the file as it was. |
| `restore` | string or null | The command that puts it back. |

`journal`:

| Field | Type | Meaning |
|---|---|---|
| `enabled` | bool | `journal.enabled`. |
| `mode` | string or null | `normal`, `local`, `remote`; `null` when the configured place cannot be used (check `journal.mode`). |
| `push` | string or null | What a push sends: `all`, `metadata`, `none`. Without a setting that follows from who can read the project's remote. `null`: another value is set (then nothing is sent), or that was not found out. |
| `storage` | string or null | The folder on this machine that holds the steps. |
| `destination` | string or null | Where pushes take them, without a login; `null`: nowhere. |
| `sent` | bool | By these settings steps leave this clone. |
| `visibility` | string or null | Of the destination: `public`, `private`, `path` (not at a host), `unknown`; `null` when nothing is sent. |
| `unrecorded_steps` | number or null | Finished steps the agents' own histories have and the journal lacks: what `spruce journal resync --all` would add. |
| `affected_sessions`, `affected_subagents` | number or null | Sessions with such steps or with subagents whose work is not counted, and those subagents. |
| `unchecked_sessions` | number or null | Sessions whose history could not be compared. |
| `unsent_sessions` | number or null | Sessions with steps in the journal here that were not sent yet; `null` when none are sent. |

A number is `null` when it was not found out.

`publications`: the refs as the server lists them now, whatever this clone remembers of them. Nothing is ever deleted.

| Field | Type | Meaning |
|---|---|---|
| `destination` | object or null | As [`publication`](#every-command); `null` without a remote. |
| `servers` | array of object | One for each push URL: |
| `servers[].url` | string | Without a login. |
| `servers[].state` | string | `published`, `no_publications` (code only), `empty` (no refs at all) or `unreachable`. |
| `servers[].error` | string or null | Why it is `unreachable`, in one word: an outcome of `remote.project`. |
| `servers[].counts` | object or null | Refs of each kind: `journals_full`, `journals_legacy_metadata` (up to 0.9.2: may hold prompts and commands), `journals_metadata`, `tasks_full`, `tasks_anonymous`, `marks_full`, `marks_anonymous` (a mark has two refs), `summaries_full`, `summaries_anonymous` (what is left of [journals pruned there](privacy.md#journals-go-away-by-themselves)), `locks`, `other`. `null` when it is `unreachable`. |
| `servers[].refs` | array of object | `ref`, `kind` (a key of `counts`) and `checked` (`false`: its content was not looked at, for time ran out or it could not be read, so it is taken for the worse). |
| `servers[].cleanup` | array of string | Commands that delete the full and the old ones on the server; not those that were not looked at. The `reason` of the check has the first of them; `commands` and `recommended_next_commands` have none. |
| `servers[].only_there` | array of string | Refs `cleanup` deletes that were not found in this clone as the server has them (remote-tracking refs do not count): there may be no other full copy. |
| `servers[].fetch_first` | array of string | Commands that bring those here, for before `cleanup`. |
| `warning` | string or null | What deleting them does not do; `null` when there is nothing to delete. |

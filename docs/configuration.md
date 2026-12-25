# Configuration

Every setting of spruce, how paths are classed, and how lock files and code are merged. Nothing here has to be set: the
defaults work. What the journal settings mean for who can read what is in [Journals and privacy](privacy.md).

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
# snapshot_ignore = ["..."] # folders never snapshotted unless committed. Not set: __pycache__, .venv, node_modules,
                            # target, dist, vendor and other build and cache folders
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
prune_after = "30d"         # journals of finished tasks go away after this long, and what `usage` and `why` need stays; 0 = no
prune_max_bytes = 0         # soft limit for the journals here: those idle for longest go first; 0 = no
prune_local = false         # mode = "local" has no other copy: let the two limits delete there too
prune_remote_after = 0      # the same two limits for the journals on the server; 0 = no
prune_remote_max_bytes = 0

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

[pr]
close_after_merge = true    # after a landing, comment on the task's GitHub pull request and close it
delete_branch_after_merge = false  # then also delete the pull request's source branch, when it is in the same repository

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
| `safe` | `false` | [Safe mode](privacy.md#safe-mode). On when either file says `true`, or with `--safe`. `[safe_rules]` and `[[safe_exceptions]]` are described there. |
| `records` | `"remote"` | Where task records (tasks with reviews and `pr.toml`, marks, locks) are kept: `remote` (shared through the project's remote) or `local` (only this clone; code is pushed as before). See [Nothing of spruce leaves my computer](privacy.md#nothing-of-spruce-leaves-my-computer). |
| `checkpoint.message` | `""` | Message of checkpoint commits. |
| `journal.enabled` | `true` | Record agent steps at all. |
| `journal.mode` | `"normal"` | Where journals are kept: `normal` (this repository's git objects), `local` (ordinary files, never sent) or `remote` (a repository of their own). See [Where journals are kept](privacy.md#where-journals-are-kept). |
| `journal.remote` | none | With `mode = "remote"`: the journal repository, an absolute path, SSH or HTTPS address. Read from the personal config only. |
| `journal.push` | by who can read the remote | `all`: push journals with the branch; `metadata`: push a copy that says which steps there were and when, with no text and no names; `none`: do not push them (with `mode = "normal"` they still are git objects of this clone). Not set: `all` when the remote is a private repository on github.com, `metadata` when it is public or unknown; with `mode = "remote"`, `all`. See [Public repositories](privacy.md#public-repositories). |
| `journal.fetch` | `"all"` | `all`: fetch the journals others pushed; `none`: never. |
| `journal.snapshots` | `true` | Working-tree snapshot after each writing step. |
| `journal.snapshot_ignore` | `["__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".venv", "node_modules", "dist", ".next", "target", "vendor"]` | Folders that snapshots leave out unless they hold committed files. |
| `journal.record_messages` | `true` | Store agent replies. |
| `journal.record_thinking` | `false` | Store reasoning blocks. |
| `journal.record_tool_output` | `true` | Store tool results. |
| `journal.max_output_bytes` | `16384` | Truncate tool output to this size. |
| `journal.redact` | `true` | Mask tokens, keys, private key blocks, JWTs and password assignments in events and transcripts. |
| `journal.redact_patterns` | `[]` | Extra regexes to mask; a `(?P<secret>...)` group masks only that part. |
| `journal.attach_transcript` | `true` | Attach the full transcript when the session ends. |
| `journal.prune_after` | `"30d"` | A journal of finished tasks goes this long after its last event or the end of its last task, whichever is later (a duration: `12h`, `30d`, `2w`). See [Journals go away by themselves](privacy.md#journals-go-away-by-themselves). `0`: no such limit. |
| `journal.prune_max_bytes` | `0` | Soft limit in bytes for the journals of the active source in this clone, counted as `spruce journal stats` does: over it, those idle for longest go first. `0`: no limit. |
| `journal.prune_local` | `false` | Let the two limits delete in `mode = "local"` too, where the journal has no other copy. |
| `journal.prune_remote_after` | `0` | As `prune_after`, for the journals on the server of the active source, for everyone who uses it. `0`: never. |
| `journal.prune_remote_max_bytes` | `0` | As `prune_max_bytes`, for the server. `0`: no limit. |
| `journal.auto_start` | `true` | Start a task branch when an agent changes files outside of one. |
| `journal.checkpoint_on_stop` | `true` | Checkpoint and push at the end of every agent turn. |
| `journal.warn_conflicts` | `true` | Right after an agent edits a file, tell it when another open task's version of that file would conflict with its own. |
| `worktree.dir` | `"../{repo}-{branch}"` | Worktree location template (`{repo}` = main worktree directory name, `{branch}` with `/` → `~`, which no branch name can contain: `cm/t1` → `cm~t1`). |
| `worktree.copy` | `[]` | More ignored directories cloned copy-on-write into new worktrees; `target`, `node_modules` and the like are anyway ([Path classes](#path-classes)). Tracked paths are never copied. Old: read as the path rules `cache /<name>`, after `paths.rules`. |
| `paths.rules` | `[]` | [Path classes](#path-classes): `"<class> <pattern>"` rules, the first match wins, before the old keys and the built-in rules. A class is `cache`, `local`, `hidden` or `source`; a pattern a `.gitignore` glob or `secret`. |
| `worktree.fsmonitor` | `"auto"` | Enable git's built-in `core.fsmonitor` (macOS, Windows) and `core.untrackedCache` in new worktrees unless already set: `auto` only for repositories with 20 000 tracked files or more (the index entry count), `true` always, `false` never. Removing a worktree (`worktree remove`, `worktree prune`) stops its daemon. |
| `git.timeout_secs` | `20` | A git command that may wait on the fsmonitor daemon (`status`, `diff`, `ls-files`, `add`, `commit`, `checkout`, `switch`, `merge`, `reset`, `stash`, `worktree`, ...) and runs longer while `core.fsmonitor` is on is taken for a stuck daemon: spruce kills it, stops the daemon (`git fsmonitor--daemon stop`, then SIGTERM on macOS when it still holds its socket), and runs the command again with `-c core.fsmonitor=false` when that is safe (reads always; `add`/`commit` when the index and HEAD did not change; others only when they left no trace, else the error `git_timeout`), with a warning on stderr. Network commands (`fetch`, `push`, `pull`, `clone`, `ls-remote`) always run without fsmonitor and have no deadline. `0`: no deadline. |
| `git.fetch_fresh_secs` | `5` | Commands that only show what is on the remote (`status`, `log`, `branch list`, `branch show`, `review`, `locks`, `mark list`, ...) do not fetch again within this many seconds of the last good fetch; `fetched_secs_ago` in their `--json` says how old it is. `pull`, `merge` (also `--dry-run`), `finish`, `verify`, `branch wait` and everything that changes something always fetch. `0`: always fetch. |
| `worktree.auto_pull` | `true` | After `spruce merge`, merge the new `main` into clean worktrees of other open branches when it merges cleanly (never leaves a conflict), and push them if they were in sync with the remote. A worktree busy at that moment gets it at the end of its agent's turn, between the turn's checkpoint and its push (with `journal.checkpoint_on_stop`); the agent's next prompt is told what came in, or, when main would conflict, where (once per state of `main`). |
| `worktree.prune_after` | `"24h"` | Remove a worktree spruce made this long after its task was merged or closed (a duration: `30m`, `24h`, `7d`), when it is clean, holds no commit that is neither on a remote nor in the task, and no file outside the paths of class `cache` or `hidden` (see [Path classes](#path-classes): `target/`, `node_modules/`, `worktree.copy`, ...) changed after the task ended. Looked for at most once an hour by `status`, `start`, `commit` and `serve`, in the background. `"0"`: never. |
| `merge.structural` | `"builtin"` | How `spruce merge-driver code` merges source files a line merge cannot: `builtin` (by declarations), `mergiraf` (the external tool, when installed; else builtin), `off` (line merge only). |
| `merge.required_approvals` | `0` | How many different reviewers must approve the very commit a landing takes ([merge policy](teamwork.md#merge-policy)). A whole number, 0 or more, else `bad_merge_policy` (exit 2). The highest of the project's, `main`'s and the personal config counts. |
| `merge.required_checks` | `[]` | Names of the checks whose last recorded result at the very commit a landing takes must be a success ([docs/ci.md](ci.md#required-checks)). A list of names, else `bad_merge_policy` (exit 2). Those of the project's, `main`'s and the personal config add up. |
| `merge.agent` | not set | `true`: agents registered in `.spruce/people.toml` [may land](teamwork.md#landings-by-agents) with `spruce merge --agent`. `false` or not set: people land. `spruce init` writes `true` into the config of a new project. Only the config on `main` can allow it; a personal `false` forbids it in this clone. Neither `true` nor `false`: `bad_merge_policy` (exit 2). |
| `pr.close_after_merge` | `true` | After `spruce merge` put a task on the remote's `main`, comment on its GitHub pull request with the landing commit and close it ([After the landing](github.md#after-the-landing)). `false`: neither, also not for landings that still wait for it; a comment that is there is still corrected when its landing is reverted. |
| `pr.delete_branch_after_merge` | `false` | After that, delete the pull request's source branch: only in the pull request's own repository, never in a fork, and only while it is at the head that landed. Without `close_after_merge` nothing is deleted. |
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

## Your personal settings

One setting is about you and this computer, not about a repository: the service for
[the viewer on a phone](teamwork.md#the-viewer-on-a-phone). It is in a file of its own, `~/.config/spruce/config.toml`
(`$XDG_CONFIG_HOME/spruce/config.toml` where that is set):

```toml
[relay]
service = "relay.example.com"   # HOST or HOST:PORT of a blindrelay service, over TLS. Not set: there is none
```

`ws://` is taken for a service on this very computer only (`ws://127.0.0.1:7373`). **`[relay]` in `.spruce/config.toml` or
`.git/spruce/config.toml` does nothing**: a repository can neither turn the access on nor send it to another address.
Turning it on is no setting: `spruce serve relay enable` or the page **Phone** of the viewer does it.

## No spruce files in the tree

A repository can keep every spruce file out of its tree: the personal config (`<git common dir>/spruce/config.toml`)
holds the settings `.spruce/config.toml` would (but `merge.agent = true`: only main can allow landings by agents), `people.toml` and `verify.toml` are read from the same folder when
main has none ([Who may land](teamwork.md#who-may-land-sprucepeopletoml)), and the merge drivers work from `<git common dir>/info/attributes`: put there the lines
`spruce merge-driver install` would add to `.gitattributes` and run `spruce merge-driver install --no-attributes`
for the git config. git reads `info/attributes` in every merge in that repository (`spruce merge`, `pull`, `git
merge`); a clone does not get it, so a new clone needs the same two steps. `[journal] push = "none"` in the
personal config keeps the journals from being pushed; `mode = "local"` keeps them out of git altogether
([Where journals are kept](privacy.md#where-journals-are-kept)).

## Path classes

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
  "source /config/dev.env",    # first match wins: this one is not a secret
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

In [safe mode](privacy.md#safe-mode) `source /config/dev.env`, the exact path of one file from the root, also lets the
**name** of that file through, which `path/secret-file` refuses otherwise. Its content is still looked at. Everything else
does not:

| In `paths.rules` of | Rule | Safe mode |
|---|---|---|
| `.spruce/config.toml` | `source /config/dev.env` | takes `config/dev.env`, no other file |
| `.spruce/config.toml` | `source config/dev.env`, `source *.env`, `source config/`, `source secret` | goes on refusing it |
| `.spruce/config.toml` | `source /.env`, `source /config/server.key` | goes on refusing them: only an ordinary `*.env` name can be let through |
| the personal config alone | `source /config/dev.env` | goes on refusing it |

`--history` goes by the rules of now, for old commits too. spruce cannot prove who wrote a rule; the diff and the history of
`.spruce/config.toml` show when it came. The details are in
[An `.env` file that holds no secrets](privacy.md#an-env-file-that-holds-no-secrets).

## Lock files merge without conflicts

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

## Code merges by declarations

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
declaration. Directives, `#include`s and C++ using declarations among them, keep the order each side gives them: when one
side sorts the `#include`s and the other adds one between them, or both add the same two in opposite orders, the line merge
stands. Different `#include`s that the two sides add at one place are both kept, ours first. A changed condition, a directive that opens or closes in the middle of a declaration, or an addition whose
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
[docs/langs2-report.md](langs2-report.md) has every candidate with the reason.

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
[docs/langs1-report.md](langs1-report.md) (Java to PHP) and [docs/langs2-report.md](langs2-report.md) (Scala to R,
with the languages that were looked at and left out). How to add one: [docs/adding-a-language.md](adding-a-language.md).

A merge train merges the same three versions of a file several times (a gate, a check, the Batch itself). The driver
keeps each result in `<common git dir>/spruce/merge-cache/` (at most 256 entries; the oldest go first), keyed by the
three versions, the path, both spruce config files, and the `spruce` and `git` binaries; the same inputs again get
the same result back without parsing anything. A `mergiraf` result is not kept. Deleting the folder is always safe.

## Merging through `git merge-tree` (programs such as the CM train)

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

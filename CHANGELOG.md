# Changelog

## 0.13.0

- **A program that lands can say whose commit it is.** `MergeOpts.commit_as: Option<Identity>` is the author and committer of
  the squash commit on main, for `Repo::branch_merge` and `branch_merge_as_agent`, with a push or `local_only`. `None`: the
  identity the repository was opened with, as before.
  - Only that commit changes. The record under `refs/spruce/branches/*`, `merged_by`, the trailers and git's config stay with
    who lands, and `spruce log` and `spruce verify` name them as before: they go by `Spruce-Merged-By`.
  - A name git refuses, or an empty email, is the error `bad_identity` before anything is written; safe mode looks at both.
    `Identity.signing_key` is not used there: a landing is not signed.
  - The command line has no flag for it, and `spruce merge --stack` lands by its own identity.
  - **CM**: to land in the name of the owner of the clone, pass `commit_as: Some(Identity { name, email, signing_key: None })`
    to `branch_merge` and keep opening the repository as CM. A `MergeOpts` that writes out every field needs
    `commit_as: None`; one that ends with `..MergeOpts::default()` builds as it is. `Options`, `Identity` and `Adopt` did not
    change, and nothing was renamed or removed.
- `spruce pr attach` of a commit that has `Spruce-Merged-By` records that as who landed it, not the committer.

## 0.12.0

- **Safe mode takes an `.env` file that the project names exactly.** `"source /release.env"` in `[paths] rules` of
  `.spruce/config.toml` lets the name of this one file through, with no hash to keep current
  ([how](docs/privacy.md#an-env-file-that-holds-no-secrets)). Its content, format and size are looked at as before.
  - Patterns, folders, a path without the `/` at the start and a rule in the personal config alone let nothing through. `.env`,
    `.env.*`, keys, credential files and `.aws/`, `.ssh/`, `.gnupg/` stay refused. A refusal of an ordinary `*.env` file says
    which rule would let it through.
  - `spruce safe check` and `--history` list the files let through; JSON gains `safe.source_exemptions` (`path`, `rule`,
    `config`), the library `safe::Audit::source_exemptions` and `safe::SourceExemption`.
  - A project that has such a rule already, for snapshots, gets this with the update: look at `[paths] rules`.
  - **CM**: nothing to change for the calls it makes. `config::Config` has a new public field `project_path_rules` and
    `safe::Audit` a new `source_exemptions`: only code that writes out every field of one of them has to add it.
- **Antigravity's instructions stay current by themselves too.** An ordinary command now also replaces the copy of
  `spruce agent install antigravity --global` that an older spruce installed and nobody changed.

## 0.11.0

- **The instructions of agents stay current by themselves.** An ordinary command (not with `--json`, in hooks or in merge
  drivers) replaces your own copy (`spruce agent install … --global`) that an older spruce installed and nobody changed. A
  project's copy, a link, a file git tracks and one changed by hand stay; the reminder once a day is now about those.
- **The viewer on a phone, without an open port.** `spruce serve relay` and the page **Phone** («Доступ с телефона») of the local
  viewer give paired devices the same pages through a [blindrelay](https://github.com/bobuk/blindrelay) service, encrypted from
  end to end. Off by default ([how](docs/teamwork.md#the-viewer-on-a-phone)).
  - `enable`, `disable`, `status`; `add` and `remove` select repositories; `pair` makes a code that works once, with its QR code;
    `devices`, `revoke`. A device reads unless its code was made with `--allow act`, and nobody acts where the viewer is `--read-only`.
  - The service is set in `~/.config/spruce/config.toml` (`[relay] service`), new and yours alone. There is no default, and what a
    repository says about it is not read. Keys and devices are in `~/.local/state/spruce/relay`.
  - The viewer is easier to use with a finger on a narrow screen: long lines and paths stay in their blocks, the search has a line of
    its own, buttons and fields are larger.
  - Journals mask pairing codes (`spruce1:…`).
  - **CM**: nothing changes. `spruce-vcs-core` has no new item and no new dependency; the network is in `spruce-vcs-web`, where
    `ServeOpts.pricing` is now a function of the repository (`fn(&Repo) -> Pricing`).
- **A pull request is closed after its task landed.** `spruce merge` (also `--stack`, `--agent` and the viewer's button) puts
  one comment with the landing commit on the task's GitHub pull request and closes it, once the landing is on the remote's
  `main`. Only an open pull request that is still what was landed; anything else stays as it is, with a warning.
  - What is due is kept in the clone before the push. When GitHub does not answer the landing stands, a warning names
    `spruce pr sync TASK`, and the next `spruce merge` tries again too; there is one comment however often it is tried.
  - When a `spruce revert` of the task lands, or `spruce op undo` undoes the landing, spruce's comment says so, and what still
    waited is not closed. The reverted task now has `reverted` in its record after a landed `spruce revert` too, also one that
    another program landed and recorded with `branch_merged`; the task of a revert has a new file `revert.toml` in its record.
  - New settings: `pr.close_after_merge` (default `true`) and `pr.delete_branch_after_merge` (default `false`).
  - **The source branch of a pull request stays on the remote** when its task lands. A task opened with `spruce pr open` from the
    project's own repository lost its branch before. The copy that `spruce pr adopt` makes (`pr-N`) goes as before, and so
    do branches of tasks without a pull request.
  - `Co-authored-by` names who opened the pull request too, also when none of its commits is theirs, and one person once.
  - JSON gains `pr_completion` in `merge`, `merge --stack`, `op undo` and `pr sync` (there in `synced`), and `author_id` in the
    `discussion` of `pr show`.
  - **CM**: nothing changes at a landing, and nothing has to. `Repo::branch_merge` completes a pull request only with
    `MergeOpts.gh` set and `local_only` off; CM's landings, `branch_merged` and `pr_trailers` write nothing to GitHub, and
    no later `pr_sync` or landing does it for them: closing the pull request stays with CM.
    - `Repo::pr_trailers` may return one more `Co-authored-by`: who opened the pull request.
    - `Repo::branch_merge` keeps the pull request's source branch on the remote: delete it yourself where you want that.
    - New public items: `config::Pr` and `Config.pr`, `pr::{Completion, CompletionState}`, `PrSynced.pr_completion`,
      `Discussion.author_id`, `Gh::{from_env, viewer, api_patch}`, `oplog::undo_with`, `ops::merge::merge_stack_completing`.
      Struct literals of `Config`, `PrSynced` and `Discussion` need `..Default::default()`.

## 0.10.0

- **Full journals stay in the clone where none are sent.** With `journal.push = "none"` a fetch deleted a full journal here
  when it was deleted on the server, for example by the cleanup `spruce doctor` gives, and left no summary; in a journal
  repository (`mode = "remote"`) `"metadata"` did so too. The background prune took a full journal that was still on the
  server for a backup with `push = "none"` or `records = "local"`, and deleted the one here. Both keep it now, and the
  prune does not ask the server then (`kind`: `not_on_server`). With `push = "all"` nothing changes. Nothing changes for CM.
- **`spruce verify`: an agent cannot register itself, nor be registered afterwards.** In a new project (`agent = true`, no
  `.spruce/people.toml` yet) a landing with `spruce merge --agent` that brought the file with its own agent in it passed, and
  its list was trusted from then on; one from before the file passed too. Both are `unknown_lander` now, unless the local
  `people.toml` of the clone lists the agent. A list that came this way is not in force (`policy_not_trusted`) until a
  landing that passes changes the file.
  - A project that let agents land by a local `people.toml` and put the list on `main` later gets `unknown_lander` for those
    landings in clones without the local file (CI): accept them in `.spruce/verify.toml`.
  - Nothing changes for CM: its train is no `--agent`, and no public item changed.
- **`spruce init` and `spruce setup` for a project that exists already say what its own config sends.** They answered by the
  config from before `main` was in the directory: a `journal.push`, `journal.mode` or `records = "local"` set on `main`
  was not in `publication`, nor the note about the `push = "all"` of an old template. The journal refspecs of
  `remote.<name>.fetch` follow the same config. Nothing changes for CM.
- **Journals of finished tasks go away by themselves, and the history stays.** `status`, `start`, `commit` and `serve`
  hand a `spruce journal prune --auto` to the background, at most once an hour per clone. It takes sessions whose tasks
  are all merged or closed, 30 days after the last event or the end of the last task.
  - In `normal` and `remote` mode only what the server has completely at that moment goes, and only the copy of this
    clone; when it does not answer, nothing goes, nor where only metadata is sent (a public or unknown remote, by
    default). `local` mode needs `journal.prune_local = true`.
  - New settings: `journal.prune_after` (default `"30d"`, `0` off), `journal.prune_max_bytes`, `journal.prune_local`,
    and for the server `journal.prune_remote_after` and `journal.prune_remote_max_bytes`, both off.
  - Before a journal goes, a summary without its contents is kept: `usage`, `log` and `branch list --all` say the same as
    before, `why` still names the task and the step and says that the details were removed. What is deleted on a server
    leaves its summaries there, in `refs/spruce/summaries/journal`, for every clone; where only metadata goes, anonymous
    ones in `refs/spruce/summaries/journal-meta`.
  - `spruce journal prune --auto --dry-run` shows the decisions, their reasons and the bytes; `spruce doctor` what the
    journals take (check `journal.space`); `.git/spruce/journal-prune.log` has each prune.
  - What was pruned on a server is not sent there again, and a fetch no longer takes a full journal away here because it
    was deleted on a server that gets only metadata.
  - By hand, `spruce journal prune` keeps the same things: a session with a step in the queue, one whose copy on the
    server lacks steps of this clone, and one whose task ended later than `--older-than` ago.
  - A prune that was killed no longer blocks the writers of a `local` or `remote` source for ten minutes.
  - JSON gains `kept[].kind`, `because`, `idle_since`, `why`: `pruned_sessions` and `step.details_removed`, `doctor`:
    `journal_space`, and in `publications` the counts `summaries_full` and `summaries_anonymous`, and `only_there` with
    `fetch_first`. New errors: `bad_journal_prune` (exit 2), `summary_failed` (exit 1).
  - `spruce doctor` says which full journals and records on a server it does not find in this clone, and how to bring them
    here, before it says how to delete them there.

  **What CM changes.** Nothing to build: `Options`, `Identity` and `Adopt` are as they were. Of `journal_store::LocalStore`
  and `journal_spool::Spool`, `remove`, `forget` and the type `Removed` are gone, and `Spool::snapshots` returns a
  `Result`; use `journal_prune::prune_source_cmd` or the new `prune_source_at`. The library prunes nothing by itself: only
  the `spruce` binary hands it to the background, and in a clone where agents run `spruce` it will. With
  `journal.push = "none"` or `"metadata"` nothing has a complete copy on the server, so nothing goes. To turn it off, set
  `journal.prune_after = 0`. Who reads journals directly from `refs/spruce/journal/*` should expect sessions to be
  missing, and take tokens from `usage::counted`, which knows the pruned ones; `trajectory` of `journal stats` has only
  sessions with a journal. Install the same version on the Machines: an older `spruce` does not read the summaries and
  counts pruned sessions as absent.
- **A README that is one walkthrough, and reference pages.** `README.md` is an introduction, the installation and five minutes
  from an empty directory to a file an agent landed on the server's `main`. The rest moved to `docs/`: `commands.md`,
  `configuration.md`, `privacy.md` (with what leaves the computer: code, task records, journals, GitHub, the agent's own
  provider), `teamwork.md`, `github.md`; `troubleshooting.md` is new. Links to sections of the old README lead to its top:
  the sections have their old names on the new pages. `SPEC.md` tells what is done and what is not planned.
  - `crates/spruce-vcs/tests/quickstart.rs` runs the commands of the README from its own text, with a made-up agent, and
    compares the pages with the program: links, commands and options, settings and their defaults, what a server gets with
    each privacy setting, and every way out of trouble. `ci/quickstart_install_test.sh` does the installation. The CI runs
    both on Linux and macOS and keeps what they said and how long they took (`quickstart-<os>`).
  - `scripts/release_next.sh` refuses to release while `README.md` or `docs/ci.md` names another release of spruce.
  - The program is as it was; nothing changes for CM.

- **`spruce verify` checks the signature of a landing.** With a `signing_key` in `.spruce/people.toml` (a full SSH or OpenPGP
  fingerprint), a landing counts as that person's, program's or agent's only when the commit on `main` is signed with that
  key; `ssh-keygen` and `gpg` verify it, offline. `docs/teamwork.md`, "Signed landings" and "How the policy changes".
  - New violations, exit 1: `signature_missing`, `signature_wrong_key`, `signature_invalid`, `signature_unavailable` (no public
    key, or no program), `signature_revoked`. Nothing falls back to the name. Without a `signing_key` admission is as before,
    and the landing is reported as `not_authenticated`.
  - `signing_key = "revoked"` takes a key away without a new one. `[github] signing_keys` names GitHub's keys: a pull request
    merged there is shown as signed by GitHub, which never stands for a personal key.
  - **Every landing is judged by the policy right before it**, not by the one of now, as landings by agents already were.
    A change of `people.toml`, `verify.toml` or `merge.agent` counts from the next landing on, and only when the one that
    brought it passed; else the last trusted policy stays (warning `policy_not_trusted`), also after an exception accepted that
    landing.
  - A shallow clone of `main` (`incomplete_history`) and a missing policy object (`policy_unreadable`) are errors, exit 8. A
    malformed version that was repaired since is the violation `policy_malformed`.
  - JSON only gains fields: `boundary`, and for each landing `signature`, `judged_by` and `policy_change` (docs/json.md).

  **What to look at after the update.** Before, `signing_key` was read and not used: one that is no full fingerprint (a key id
  such as `%GK` prints) is now `bad_people`, exit 2. A history can get new violations or lose some: somebody added to
  `people.toml` after they landed was unknown then, somebody removed since was not; and a policy file that came with plain
  git (`no_trailers`) is not in force until a landing changes it again. Accept old ones in `.spruce/verify.toml`.

  **What CM changes.** Nothing to build or to call: no public struct gained a field, nothing was renamed or removed, and
  `verify`, `verify_attributed` and `trailers` are called as before. `Violation.kind` and `Warning.kind` have the new values
  above. New next to them: `landing::verify_signed` (gives `Verified`: the `Report`, and for each landing its `Signature`), and
  the module `signature`. The train does not sign: leave CM's entry without a `signing_key`, or sign its landings first.

- **Registered agents land their verified work: `spruce merge <task> --agent <email>`.** Until now an agent stopped at
  `spruce finish` and a person merged. Where main allows it, the agent now runs the project's checks, finishes, lands
  exactly the commit it checked (`--head`), and says so once main has it. `finish`, pushes and hooks still land nothing.
  - **On by default in new projects only.** `spruce init` writes `[merge] agent = true` into the config of a new project.
    An existing project changes nothing: without the key people land, and `spruce status` says how to change that;
    `agent = false` is the same without the advice. Repeated `init` and updates touch no config.
  - **A person still has to register the agent**: in `.spruce/people.toml`, `role = "agent"`, its exact address, and
    `on_behalf_of` a person listed there, who answers for it. spruce registers nobody and picks no sponsor.
  - Only main right before the landing decides, again at each retry and for each branch of a `--stack`. A branch cannot
    allow itself, a personal config can only forbid. New blockers of `merge_policy` (exit 9): `agent_landing_off`,
    `agent_not_registered`, `no_sponsor`.
  - The merge policy, required checks and path owners hold as for people, more strictly: no `--override`
    (`agent_override`), approvals given as the agent, as the task's author or under the clone's git identity do not count,
    and a requested fix one of these resolved counts only once something was committed since it was requested.
  - `Spruce-Merged-By` and `merged_by` name the agent, also under a person's git identity; new trailers
    `Spruce-Landed-Via: agent` and `Spruce-Sponsor`, the file `agent_landing.toml` in the task's record (`agent_landing` in
    JSON). `spruce verify` judges such a landing by the rules main had right before it. Other landings by an `agent` are
    `agent_landed`, as before.
  - A landing whose push got no answer is looked up before it counts as failed, so it is not repeated.
  - `spruce status` (also `init`, `agent run`) shows who lands and what is in an agent's way: `landing` in JSON.
    `already_merged` now says `merged_as` and `merged_by`. JSON fields are only added (docs/json.md).

  **To let agents land in an existing project**, land these yourself, then reinstall the instructions (`spruce agent
  install <claude|codex|gemini|cursor>`, with `--global` where they are global, or `spruce doctor --fix`; the old ones
  say never to merge):

  ```toml
  # .spruce/config.toml
  [merge]
  agent = true
  ```

  ```toml
  # .spruce/people.toml, next to the person's own entry
  [[people]]
  name = "Claude"
  email = "claude@agents.example"
  role = "agent"
  on_behalf_of = "ann@example.com"
  ```

  **What CM changes.** Nothing to go on as it is: the train lands as `external_agent`, `trailers()`, `branch_merged` and
  `merge_blockers` work as before, and `merge.agent` does not concern it.
  - To build: nothing. This adds no field to a public struct, so literals build as they are (`BranchMeta`, `Merged`,
    `Landing`, `Options`, `Identity`, `Adopt`, `MergeOpts`; the new fields of `Blocker` and `config::Merge` are those of the
    entries below), and nothing was renamed or removed. `BlockerKind` has the new variants `AgentLandingOff`,
    `AgentNotRegistered` and `NoSponsor` (it is `non_exhaustive`).
  - New, next to them: `Repo::branch_merge_as_agent` (gives `MergedByAgent`: `Merged` and `AgentLanding`),
    `Repo::agent_landing(name)` (what a task's record says), `Repo::landing_mode`, `landing::log_attributed` and
    `landing::verify_attributed` (the landings with their `Attribution`: `landed_via`, `sponsor`).
  - `DEFAULT_CONFIG` has `agent = true`: a program that creates projects with it and does not want that changes the line.
  - The installed instructions tell an agent in a CM Run (`CM_RUN_PGID` is set) to follow CM and land nothing. A Run that
    does not set it has to say so in its prompt.
  - Older versions read the new records and keep `agent_landing.toml` when they write one again (their safe mode looks at
    such a record as at files of the project); their `verify` reports every landing by an agent. Install this version
    everywhere, CI too, before a project turns this on.

- **Results of checks are kept with the task, and a landing can require them.** `spruce run --check NAME -- CMD` runs CMD on
  a clean checkout of a commit and records how it ended; `spruce check record NAME --outcome success|failure` records what CI
  or another program ran. A result belongs to one task, one full commit id and one name; the last one counts, the others
  stay as history. `docs/ci.md` has the commands, the core API and tested examples for GitHub Actions.
  - **`merge.required_checks`** (default `[]`: nothing changes) names checks whose last result at the very commit that lands
    must be a success. Two more blockers of the merge policy, `missing_checks` and `failed_checks`, everywhere it is asked:
    `merge`, `--stack`, `--dry-run`, the viewer, the library, Python, `op undo` of a landing. `--override` lets them past and
    is recorded as before; path owners still are not. spruce runs nothing for a landing, and checks that GitHub shows on a
    pull request do not count.
  - `status`, `branch show` and the task's page show what counts, what is missing, failed or stale, and the history;
    `branch list` and the viewer's lists a summary.
  - Links, actors and outputs are redacted before anything is stored, with `journal.redact_patterns` too. An output is stored
    only when it is given (`--output`, `--output-file`), and never leaves the clone.
  - A remote that is public, or not known to be private, gets no results, as it gets no reviews: they count in the clone that
    recorded them.
  - Python: `record_check(...)` and `checks(task)`. JSON only gained fields: `checks`, `blockers[].checks`, `check`.

  **What CM changes.**
  - To build: `Blocker` has the new field `checks: Vec<String>` and `config::Merge` the new field `required_checks: Vec<String>`
    (a literal of `Merge` without `..Default::default()` needs it); `BlockerKind` has `MissingChecks` and `FailedChecks` (it is
    `non_exhaustive`). `Options`, `Identity` and `Adopt` are as they were; nothing was renamed or removed.
  - A program that moves main itself gets the new blockers from `Repo::merge_blockers` as it got the others, in projects that
    set `required_checks`. To meet them, record results with `Repo::record_check(&NewCheck { .. })`; `Repo::checks(name)` reads them.
  - A `spruce` before this version on a Machine keeps the file `checks.toml` when it writes a task's record, but does not
    ask for required checks when it lands.

- **Fewer unsafe merges by declarations in the strict languages** (Java to R). Where one of these holds, git's line merge
  now stands; before, some of them merged clean:
  - C and C++: one side adds an `#if`, `#ifdef`, `#ifndef` or `#elif`, with or without anything in it, where the other
    adds a `#define`, `#undef` or `#include` its condition or its code can depend on, also by way of other macros of the
    file; or, anywhere in the file, one side defines, undefines or removes a macro, or changes its parameters, and the other
    begins to ask for it, in a declaration or a branch that was there too.
  - C and C++: the merge would break the order one side gives its `#include`s or using declarations: one side sorts them and
    the other adds one between them, or both add the same two in opposite orders.
  - One side removes a declaration or an import that the other begins to use, gives a declaration another signature that
    the other removes or changes otherwise, or adds a name that is something else on the other side.
  - `examples/replay.rs` counts a `.h` file, and picks it for `--lang`, as the language the merge reads it as; it was C
    always. New: `--at REV`. `docs/langs1-report.md` has a verdict on every clean result of 40 histories that differs from
    the commit.

  **What CM changes.** Nothing. `Lang::of_versions` of `spruce-vcs-merge` is new; nothing was renamed or removed.

- **Scala, Dart, Elixir, Zig, Bash, Markdown, HCL (Terraform), Haskell and R merge by declarations**, as strict
  languages: git's line merge stands, byte for byte, wherever a version does not parse, a declaration is ambiguous or an
  order could matter. Markdown merges by sections, so a `CHANGELOG.md` keeps its versions and entries in their order.
  - Nine more grammars, each a default cargo feature of `spruce-vcs` and `spruce-vcs-merge`: `scala`, `dart`, `elixir`,
    `zig`, `bash`, `markdown`, `hcl`, `haskell`, `r`. The binary grows by about 14.6 MB (a third); `--no-default-features` with a list
    leaves out what is not needed.
  - `docs/langs2-report.md` has every language that was looked at, with its grammar, license and the reason: YAML, SQL, HTML,
    CSS, OCaml, Julia, Perl, PowerShell and Objective-C stay with the line merge. `docs/adding-a-language.md` says how to add
    one.
  - In all strict languages: where one side only changed the blank lines in front of a declaration and the other its text,
    both changes are taken. Two more cases stay git's: a comment on top of the file that one side has as the file's header
    and the other on its first declaration, and statements one side adds where the other adds a declaration that may
    depend on them.

  **What CM changes.**
  - `Lang` has nine new variants (`Scala`, `Dart`, `Elixir`, `Zig`, `Bash`, `Markdown`, `Hcl`, `Haskell`, `R`): a `match` over it
    without `_` needs them. `PATTERNS` and `lockmerge::CODE_FILES` have the new file patterns; nothing was renamed or removed.
  - `spruce init` and `spruce merge-driver install` write a `.gitattributes` line per new pattern into repositories. A
    Machine whose `spruce` is older merges those files as git does.
  - `spruce-vcs-core` turns on no grammar by itself, as before: a program that wants them names the features.

- **`spruce push --dry-run` shows who would get what before anything is sent**; `finish --dry-run` is new too, and
  `merge --dry-run` now says it as well. For each address: whether the public can read it (`gh` is asked about github.com),
  branches with their commits, task records, marks and locks, journals and the size. Of the journals it says whether they
  have texts of prompts, replies of the agent, output of commands and snapshots of files, read from the commits that would
  go and not from the settings. What a public place, or one nobody can tell about, gets for the first time is set apart.
  Where public copies go (below), they are what is shown: under the names they have there, with the name of the record or
  session here next to it. No ref and no object changes; the one file a dry run may leave is the clone's key of these names,
  `.git/spruce/anonymous.key`, which the first push would make. A push that would be refused is refused with the same
  error. JSON: `would_send` (docs/json.md). `merge --stack` still has no dry run.
  - Python: `push(dry_run=True)` and `finish(dry_run=True)`.

  **What CM changes.** Nothing to build: `Options`, `Identity` and `Adopt` are as they were, and nothing was renamed or
  removed. To show it before a first send, run `spruce --json push --dry-run`, or call the new `ops::work::push_preview` and
  `ops::branch::finish_preview` (`Out::data`); new module `preview`. A `merge --dry-run` that is not `--offline`
  gained `would_send` and `would_refuse`, and may wait up to 5 seconds for `gh`.

- **Comments on lines of a branch's diff, in threads.** `spruce review --at PATH:LINE[-LAST] [--side old|new] --comment …`
  starts one on added, deleted or unchanged lines; `--reply ID`, `--resolve ID`, `--reopen ID` answer, resolve and open it
  again, `--thread ID` shows it. The viewer does the same with a click on a line number, and the library with
  `Repo::review_comment`, `review_reply`, `review_resolve`, `review_reopen`, `review_thread(s)`.
  - A thread stays on its lines: through changes around them, renames and moves. Lines that are gone or could be in two
    places make it outdated: it shows the commit, the lines and the text it was made on.
  - **`--request-fix` keeps the branch from landing until the thread is resolved.** A push, `spruce ready`, an approval or a
    reply does not end it. Other threads never block. General change requests go by the rules they had. It is the same
    blocker, `changes_requested`, everywhere: the merge policy, `status`, `review`, the viewer, `pr list`, `pr show`, `pr sync`.
  - `spruce status` lists the threads nobody resolved, and `spruce branch wait` wakes on new, answered, resolved and reopened
    ones. The instructions for agents say how to answer; `spruce doctor --fix` updates installed copies.
  - **`spruce pr sync` exchanges threads with the pull request**, both ways, through your `gh`: lines, side, replies, authors,
    resolution. Until now it only read. Sent are threads of a task with a PR, redacted, and nothing else of a review; a
    message whose answer got lost is not sent twice; what GitHub refuses stays here with the reason.
  - The viewer's diffs are unified or side by side, in colours, and come in parts instead of being cut at 2,000,000 bytes.
  - JSON only gained fields: `threads`, `review_threads`, `blockers[].threads` and those of `pr sync` and `pr show`
    ([docs/json.md](docs/json.md)).
  - `gh` without a connection (`error connecting to …`) is a network error now (exit 6).

  **What CM changes.**
  - To build: new public fields, so a literal without `..Default::default()` needs them: `Review.threads`,
    `Blocker.threads`, `PrSynced.{threads, sent, unsent, changes_requested}`, `Discussion.threads`,
    `LineComment.{start_line, original_start_line, start_side}` (all empty, `None` or `false`). `Options`, `Identity`,
    `Adopt` and `MergeOpts` are as they were, and nothing was renamed or removed.
  - `Repo::merge_blockers` and `Repo::branch_merge` refuse a branch with an unresolved requested fix; `Blocker.threads` has
    the ids. A new push of the Worker does not end that: somebody resolves the thread.
  - **Update every Machine.** An older spruce ignores the threads (its landing does not see a requested fix), and drops them
    from `review.toml` when it adds a review comment to the task.

- **A public repository gets short metadata of agents' work, and nothing people or agents wrote.** Before each publication
  spruce looks at where the push really goes (push URLs included) and asks the installed `gh` whether that very repository
  on github.com is private. Public or unknown (no `gh`, an error, a timeout, another host, a folder) is one thing:
  - **Journals**: with `journal.push` not set, `all` goes to a private repository and `metadata` to a public or unknown
    one. An explicit `all`, `metadata` or `none` counts as before: `Options::journal_push`, then the personal config, then
    the project's. The `push = "all"` that `spruce init` wrote up to 0.9.2 is not taken for a choice; it is no longer in the
    template, and existing configs are not touched. To send full journals to such a remote, set it in the personal config.
  - **Metadata is a copy made by an allowlist** now: number, time, kind, changed, keep, and anonymous identifiers of
    session, agent and task. Before, it had summaries, prompts and tool input, under the session's name. Old copies are
    read, never continued or sent on.
  - **Task records and marks** go to a public or unknown remote as anonymous copies, `refs/spruce/branches/task-<id>`,
    `refs/spruce/marks/mark-<id>`, `refs/marks/mark-<id>`: statuses, commit ids, times. `push = "all"` does not change
    that. This clone keeps the full ones under their names; other clones see the copies. Reviews are not in them:
    approvals, those of path owners too, count in the clone that lands, and `verify` elsewhere says that it has none.
  - One line on stderr (hooks: `hook.log`) says who can read the remote and what goes there; JSON has it as `publication`.
  - **`spruce doctor`** has a check `publications`: what the remote has (full journals, old and new metadata, records,
    marks), with the commands that remove it. Full ones others may read are a warning. It deletes nothing, and never
    recommends such a command as the next one to run. JSON: `publications`. Its checks of the journal go by the policy in
    force: metadata in a public place is `ok`.
  - `spruce setup` is another name of `spruce init`.

  **What CM changes.**
  - Nothing to build: `Options`, `Identity`, `Adopt` and the other public structs are as they were, nothing was renamed or
    removed. New on `Repo`: `journal_policy`, `last_publication`, `take_publication_notices`; new modules `visibility` and
    `publications` (what `spruce doctor` asks). `journal_sync::strip` has the same signature and returns the new, smaller step.
  - **Machines need `gh`, logged in, in the `PATH` of the process (or in `Options::git_env`)** for a project whose
    remote is a private repository on github.com. Without it records go out anonymous, and another Machine or the host
    sees `task-<id>` instead of the Ticket's branch, with no description, no reviews, no `external_id`. Projects on another
    host, or with a bare repository in a folder as the remote, are in that case always: exchange records through one
    clone there, or keep `Options::local_records`.
  - A program that reads `refs/spruce/branches/<branch>` or `refs/marks/<mark>` on a public remote by name finds nothing
    new there: use this library in the clone that writes them.
  - Each publication starts one `gh` (with a network request, at most 5 seconds). Calls with nothing of journals or
    records to send start none.

- **Path owners: `.spruce/owners` on main names who must approve changes of which files.** Lines are those of CODEOWNERS
  (the last one that matches wins, one without owners takes files out), `include .github/CODEOWNERS` takes them from
  there, and `approvals=N` asks for more than one owner. Owners are `Name <email>`, an exact address, or `@login` of
  reviews synced from GitHub. Nothing changes in a repository without the file; CODEOWNERS alone does nothing.
  - Every landing asks them (`merge`, `--stack`, `--dry-run`, a local main, the viewer, Python, `Repo::branch_merge`), by
    the rules of main right before it and about what the merge really changes there. An approval holds while the file is
    as it was reviewed, whatever else the branch changes; another version of it, or another result of the merge, needs
    a new one.
  - A stack is computed whole before its first branch lands: a missing approval at its top moves nothing. `status`, the
    branch's page and `Repo::merge_blockers` also go by rules that only an open parent brings, pulled or not.
  - What is missing is a blocker of `merge_policy` (exit 9): `missing_owner_approvals`, or `invalid_owner_rules` with the
    file and line when the rules cannot be used, and then nothing lands. **`--override` does not let these two past.** A
    branch that would bring unusable rules to main is refused as well.
  - `spruce status` (before ready too), the branch's page and the refusal (its text too, not only `--json`) show each
    protected file, those with all their approvals too, its owners, approvals that count and that do not any more, and who
    can still approve. JSON: `path_owners`, only added (docs/json.md).
  - A landing of protected files names the reviews it went by (`Spruce-Review`), and `spruce verify` asks them again by the
    rules of that time: `owner_approvals_missing`, `owner_evidence_missing`, `owner_rules_invalid`, with the commit and
    the `paths`.
  - `spruce op undo` refuses to take a landing of protected files off the remote's main: use `spruce revert`.
  - It is the client that enforces this: write access to `main` on the server is the way round, and `verify` shows it.

  **What CM changes.** Nothing while no repository it lands in has `.spruce/owners` on main.
  - To build: `BranchMeta` has the new field `landed_review: Option<String>`, `Merged` and `Blocker` the new field
    `path_owners: Option<PathOwners>`, `Landing` `review: Option<String>`, `Violation` `paths: Vec<String>`: a literal
    without `..Default::default()` needs them (`None`, empty). `BlockerKind` has the new variants
    `MissingOwnerApprovals` and `InvalidOwnerRules`: a `match` without a wildcard needs arms. `Options`, `Identity`,
    `Adopt` and `MergeOpts` are as they were, and nothing was renamed or removed.
  - `Repo::merge_blockers` reports path owners too, against main as this clone has it: ask it for each branch of a Batch
    after the ones before it are on the main it is asked about, else a change that only the Batch makes is not seen.
  - **`Repo::branch_merged` still only records.** For a repository with owners the train adds the trailer
    `Spruce-Review: <id of refs/spruce/branches/<name> when it asked merge_blockers>` (`landing::REVIEW`) to its landing
    commit, next to those of `trailers()`. Without it `verify` reports `owner_evidence_missing` for protected files.
  - Records with `landed_review` are read by older versions, which drop the field when they write the record again; the
    trailer is what `verify` goes by. An older `spruce` asks no owners: install this version everywhere.

- **Java, Kotlin, Swift, C, C++, C# and PHP merge by declarations.** Where git's line merge of such a file conflicts,
  `spruce merge-driver code` now merges it by functions, methods, types, imports and so on, as it did for nine languages
  before; conflict markers, `spruce conflict explain` and the warnings while an agent edits name the declaration, with
  the types that tell overloads apart (`method f(int)`).
  - These seven are strict: with any syntax error in a version, an ambiguous declaration, additions whose order could
    matter, or a result that lost or doubled something, the line merge's text, markers and exit code stand as they were.
    The nine earlier languages merge as before.
  - Preprocessor conditions of C, C++ and C# are scopes: declarations merge inside equal branches; nothing is expanded
    or evaluated. A `.h` file is read as C or as C++, whichever reads all three versions.
  - Each grammar is a cargo feature of `spruce-vcs` and `spruce-vcs-merge`, on by default: `java`, `kotlin`, `swift`, `c`,
    `cpp`, `csharp`, `php`. README has the table of languages and the limits; `docs/langs1-report.md` real merges replayed
    and what the grammars add to the binary and the build.
  - `spruce init` and `spruce merge-driver install` write `.gitattributes` lines for `*.java`, `*.kt`, `*.kts`,
    `*.swift`, `*.c`, `*.h`, `*.cc`, `*.cpp`, `*.cxx`, `*.hpp`, `*.hh`, `*.hxx`, `*.cs` and `*.php`. In an existing
    repository run `spruce merge-driver install` once and commit the file; `spruce doctor` warns until then.
- **Fixed: the code merge driver could crash** when a conflict of the line merge lay around a whole list (seen with a Lua
  table); such a file is now merged or left to the line merge.
- Library `spruce-vcs-merge`: the languages are one table (`src/lang.rs`). `Lang` has seven new variants, so a `match` on it
  without a wildcard needs arms for them. New: `PATTERNS`, `Lang::known`, `Lang::candidates`, `Lang::feature`,
  `Lang::is_strict`.

  **What CM changes.** Nothing has to change to build: no item of `spruce-vcs-core` was renamed or removed and no struct
  got a field. `spruce-vcs-core` now depends on `spruce-vcs-merge` without its default features (tree-sitter, no grammars),
  and `lockmerge::CODE_FILES` is its `PATTERNS`, 14 patterns longer. The train merges the new files by declarations
  once the installed binary is this version and the tree it takes attributes from has their lines (`spruce merge-driver
  install` adds them to `.gitattributes`).

- **`spruce doctor` checks everything the work depends on**, in and outside a repository: git's version; the spruce
  programs `PATH`, hooks and merge drivers lead to; hooks and instructions of Claude Code, Codex, Gemini CLI and Cursor in
  every place they can be; room and access; the attributes in effect and the merge drivers; whether the remotes can be
  read and who sees them; the signing key; where the journal goes, and the steps that wait, are missing or were not sent.
  Each check has a stable `id`, a severity, a reason and the command to run next. Exit 0 with nothing worse than
  warnings, 6 when only the network or a login is in the way, else 1, always with the whole report. JSON: `checks`, `totals`,
  `journal` and `repairs` are new, nothing else changed (docs/json.md).
  - **`--fix` puts back what spruce installs**: instructions of an older spruce nobody changed, missing hooks and missing
    merge drivers. Each file is copied first and comes with the command that restores it; what git tracks, what was changed
    by hand and what cannot be read is left and listed.
  - **`--fix` no longer stops fsmonitor daemons.** Each leaked one comes with the command that stops it.
  - A repository that is broken is said to be, instead of being passed over. A remote that cannot be reached, a merge driver
    or hook whose program is gone and the like make it exit 1 or 6, where it always gave 0.
  - It only looks: steps that wait in the journal's queue are not written by it, as other successful commands do.
  - Ordinary commands say on stderr, at most once a day for each installation, that the instructions of an agent are from an
    older spruce. Not with `--json`, in hooks, merge drivers, `journal record`, `import`, `export` and `have`.

  **What CM changes.** Nothing to build. Library: `fsmonitor::doctor_cmd` stops no process any more, also with `fix`; new are
  `fsmonitor::doctor_out`, `Daemon::stop_command`, `lockmerge::{DriverConfig, DRIVERS, configure_driver}`,
  `journal_sync::unsent`, `journal_store::{Active, active_place}` and `util::sh_quote`. `Options`, `Identity` and `Adopt` are
  as they were, and nothing was renamed or removed. A program that runs `spruce doctor --json` has to take exit codes 1 and
  6 as a report, not as a failure to run.

- **The viewer asks the network to log in.** Whoever reached `spruce serve --bind 0.0.0.0` could read everything, merge and
  close. Now only a direct connection from the same machine, under a local `Host`, needs no login; everybody else sees
  nothing until they log in, or reads only, when the viewer runs with `--public-read`.
  - **`--public-url https://host[:port]`** names the HTTPS reverse proxy on the same machine, the only way to log in. The
    start prints a one-time code to stderr (10 minutes, one login); the login lasts 8 hours and ends with the process.
    README, "The viewer from the network", has the proxy configuration and what `--public-read` gives away.
  - `Host` is checked on every request, GET too, against the address and port the connection really has. A POST needs an
    `Origin`, or without one a `Referer`, of exactly this server: scripts that sent neither get a 403.
  - A request with forwarding headers under a local `Host` is refused: a proxy in front of a viewer without
    `--public-url` used to make its visitors local.
  - The printed address of an IPv6 `--bind` is one that opens (`http://[::1]:7420/`), and that of a host name is its
    address.

  **What CM changes.** `spruce_vcs_web::ServeOpts` has the new fields `public_read: bool` and
  `public_url: Option<String>`: a literal needs them (`false`, `None`). The JSON of `serve` is as it was. Who reads the
  viewer over a socket sends its address as `Host`. `spruce-vcs-core` did not change.

- **Journals of Codex, Antigravity, Pi and Cursor on a level with Claude Code.** New agents: `spruce agent install
  antigravity` and `spruce agent install pi` (an extension), in a project or with `--global`. The README has a table of
  what is recorded of each agent, with the versions it was tested with.
  - **Codex, Antigravity and Pi journals are completed from the agent's own history**: replies between tool calls,
    thinking, steps whose hook did not run, and tokens per model, branch and session. A step that both a hook and the
    history tell counts once, by the agent's ids and then by order; the same words said twice stay two steps.
  - **`spruce journal resync` reads those three as well.** It recognizes the format, and explains a history that is gone,
    of another session or not readable (`no_transcript`, `wrong_transcript`, `unsupported_transcript`, exit 2) without
    touching the journal. With `--all` each skipped session has its `reason`.
  - **`spruce usage` tells unknown from zero.** `?` is unknown and `+` is "at least"; in JSON `tokens_status`,
    `cost_status`, `missing_counters` and `unmeasured_sessions` are new, and a counter no request reports is `null`, not 0.
  - Built-in prices of OpenAI's and Google's models. The fast tier of a model whose fast price is not listed has no
    price now, instead of the normal one; `[pricing]` still overrides.
  - `redact` masks the values of an `.env` file that an agent writes through the tools of these agents too.
  - Cursor: its hooks are as before, with the turn and model kept. It was not tested with the client, and has no tokens and
    no resync: its hooks carry no counters and its transcript format is not documented.

  **What CM changes.** Only to build, and only where it uses `spruce_vcs_core::usage`: a literal of `usage::Row` needs
  the new field `missing: Vec<String>` (empty), one of `usage::ModelPrice` the new field `fast_long: Option<Price>`
  (`None`); `usage::Group` has private fields now, build it with `Default`. `usage::report` and `usage::entries` stay;
  `usage::counted` with `usage::report_of` also know the sessions without tokens. `Options`, `Identity` and `Adopt` are as
  they were, and nothing was renamed or removed. A reader of `spruce usage --json` must accept `null` in the counters.
- **A journal step that cannot be written is kept and written later.** A full disk, a journal somebody else holds locked
  or a process stopped half-way left a hole in the history of the agent and in `spruce why`. Now a step is first accepted
  into a private queue of its journal source, then published; what stays in the queue is written by the next successful
  `spruce` command, whatever it is, in its order and as it was: its time, attachments and snapshot, once, whatever was
  stopped in between. Nothing is sent by it.
  - A step that not even the queue takes is **skipped**, and noted without its contents in a file whose room was taken in
    advance. A hook, `spruce journal record` and `spruce agent flush` go on, with a warning.
  - `spruce journal`, `spruce journal sources` and `spruce doctor` count the pending and the skipped steps of each source;
    `spruce journal` lists the losses. JSON: `unrecorded`, `sources[].pending_steps` and `skipped_steps`; `journal record`
    has `outcome`, `id`, `reason`, `noted`, and `event` is null when the step is not in the journal (yet); `event.id`.
  - Masks, limits and safe mode hold before the first byte is written and again when a step is written later, by the rules
    of that moment. What they refuse never waits. `spruce safe check --history` looks into the queue.
    Safe mode turned on while steps wait looks at each as it was stored, before a mask or a limit would hide a secret in
    it, and at its snapshot also when that is the one of the step before.
  - `spruce journal prune` keeps a session with a waiting step (`kept[].pending`) and never deletes from the queue.

  **What CM changes.**
  - To build: `journal::Event` has the new field `id: Option<String>`, `journal_store::Source` the new fields
    `pending_steps` and `skipped_steps`: a literal needs them. `Options`, `Identity`, `Adopt` and `Step` are as they were,
    nothing was renamed or removed, and `Repo::journal_record(Step) -> Result<Event>` returns only events that are in the
    journal. It has two new errors, `journal_queued` (do **not** record the step again: it is safe) and `journal_skipped`.
  - To lose no step: give each step an id of its own and save it with the step **before** the first call, then call the new
    `Repo::journal_accept(&id, step) -> Result<StepOutcome>`. `Recorded` and `Queued`: spruce has it, forget it. `Skipped`,
    or no answer because the daemon stopped: call again with the same id, the session gets the step once. An `Err` is about
    the step, the configuration or safe mode: report it, do not repeat it. Set `Step.time`, so that a repeated call has the
    time of the step.
  - Call `Repo::journal_replay()` when the daemon opens a repository, and now and then while its `pending` is not 0: a
    daemon that uses the library runs no `spruce` command that would do it. `Repo::journal_unrecorded()` has the counts;
    `Repo::take_journal_warnings()` has the warnings, which are safe to log.
  - Install the same version on the Machines. An older `spruce` reads the new events, but neither writes nor prunes what
    waits.

- **One merge policy for every landing: ready, no open change request, enough approvals.** `spruce merge`, `--stack`,
  `--dry-run`, the viewer's button, `Repo::branch_merge` and Python's `merge()` now ask the same of exactly the commit
  that lands, on every attempt. Before, a branch nobody had marked ready landed, and so did one with a change request.
  - What is in the way is one error, `merge_policy`, with the new **exit code 9** and, in JSON, `blockers`: `not_ready`,
    `changes_requested`, `missing_approvals`, each with the branch, the head, the approvals and what to run. A refusal
    moves nothing. A stack is checked whole before its first branch lands.
  - **`spruce ready` no longer ends a change request** at the same head; a later approval or a push does. `review`,
    `status` and the viewer show the same.
  - **`merge.required_approvals`** (default 0): how many different reviewers must approve the commit, reviews synced
    from a PR included. A personal config can only raise it, and a branch does not land by a number it lowers itself. A
    value that is no whole number, or below 0, is `bad_merge_policy` (exit 2).
  - **`spruce merge --override "<why>"`** lands anyway, past these three conditions and nothing else. The reason and what
    was bypassed stay in the task's record (`policy_override`), and `branch show`, `branch list` and the viewer show it.
  - A PR task needs `spruce ready` before it lands. A new change request synced from its PR takes ready back.
  - An automatic pull of main keeps a branch ready only when no change request was open at its old head. With a required
    approval the new head needs new ones.
  - `spruce op undo` refuses to take a landing off the remote's main when approvals are required: use `spruce revert`.
  - Python: `merge(..., override_reason=None)`; `stack=True` with `dry_run=True` is a `ValueError` (it landed the stack).

  **What CM changes.**
  - To build: `MergeOpts` has the new field `override_reason: Option<String>`, `Merged` and `BranchMeta` the new field
    `policy_override: Option<PolicyOverride>`, `config::Merge` the new field `required_approvals: u64`: a literal without
    `..Default::default()` needs them (`None`, `0`). `ErrorKind` has the new variant `MergePolicy { blockers }` and
    `MergeError` the new variant `Policy { blockers }`: a `match` without a wildcard needs an arm. `Options`, `Identity`
    and `Adopt` are as they were, and nothing was renamed or removed.
  - `Repo::branch_merge` refuses a branch that is not ready at the head it lands: call `Repo::branch_ready` first, or give
    `override_reason`.
  - **The train moves main itself, so spruce cannot refuse it there.** `Repo::branch_merged` goes on recording what has
    landed and asks nothing. To enforce the policy, call the new `Repo::merge_blockers(name, Some(head))` for each branch
    of a Batch, after the last `Repo::fetch` and before `Repo::update_local` (or a push) moves main, and leave out the
    branches with blockers. `branch_ready` alone does not clear a change request any more.
  - Records with `policy_override` are read by older versions, which drop the field when they write the record again.

- **Fixed: a fetch deleted unsent records, or put the remote's older version over them.** A task record (also a mark or
  a lock) that was written here and that the remote had not taken, for example because signing the push failed, was
  deleted by the next successful fetch; an edit of a published one was undone. `spruce verify` then reported `no_meta`
  for the landing. Now a fetch writes the remote's records to refs of their own (`refs/spruce/remotes/<remote>/records/`)
  and compares three versions: the last one the remote is known to have had, the one here and the one fetched. What
  changed only there is taken over, deletions too; what changed only here stays.
  - **Records that wait are sent by the next `spruce push` that succeeds** (also by `commit --push`, `finish` and every
    other command that pushes), each only over the version the last fetch found on the remote. One the remote refuses
    goes on waiting and holds up neither the push nor the others. A mark and its commit go together.
  - **A record changed on both sides is a conflict**: the version here stays, the remote's is kept in
    `refs/spruce/remotes/<remote>/conflicts/`, a warning names the record and both versions (or the deletion), and
    neither is sent until a person decides: `spruce records` shows them, `spruce records publish --yes --diverged
    ours|theirs` or `spruce records discard --yes` settles them. A command that would change such a record stops with
    `record_conflict` (exit 5).
  - **Records kept here on purpose** (`Adopt::push = false`, `Options::local_records`) are no longer deleted by a fetch,
    and nothing sends them but a push of that very record or `spruce records publish`. In a clone from before this version
    a record that the remote does not have is kept the same way: nobody can tell whether it was never sent or was
    deleted there.
  - `status` and `doctor` count all three, in text and in JSON: `records.pending`, `conflicts`, `held` and the list
    `conflicted`. A mark and its commit count as one.
  - `spruce init` and `clone` no longer write refspecs for records into `remote.<name>.fetch`, and the first spruce
    command (or `Repo::open`) in an existing clone takes them out: a plain `git fetch --prune` does not touch records any
    more, and does not bring new ones either. Other refspecs, and those of journals, stay.
  - The safeguard of 0.9.2 against a remote that lost its records counts only records it is known to have had.
  - Library: new `Repo::records_left()` with `records::Unsent` and `records::RecordConflict`; `Repo::push(&[])` sends the
    records that wait and fails when one is not taken; `Repo::push` sends them after its own updates and reports one that
    is not taken in `Repo::take_journal_warnings`. No struct got a field and no public item changed its name.

  **What CM changes.** Nothing has to change to build. The waiting list of unsent records can go once these hold:
  - Every spruce that fetches in the clone, the library in CM and the installed binary, has this version: 0.9.2 still
    deletes them.
  - What is on the list now has been written once more with `Repo::update_local`: this version does not bring back
    records that an earlier fetch deleted.
  - From then on a record may be forgotten as soon as `Repo::update_local` has returned `Ok` on a `Repo` whose
    `local_records()` is `false`; before that it is accepted nowhere. A refused `Repo::push` of an update that was never
    given to `update_local` leaves nothing here to retry. A record adopted with `push: false` stays held also when it is
    changed with `update_local`; it goes with a `Repo::push` of its own ref, `branch_ready` or a landing.
  - To deliver, call `Repo::fetch` and then `Repo::push`, with any updates or with none: `Repo::push(&[])`. A record has
    arrived when `Repo::records_left` names it neither in `pending` nor in `conflicts` (`held` are those kept here on
    purpose); one in `conflicts` needs a person, a retry does not help.
  - **A plain `git push` is not this path.** It sends only the refs it names, not the others that wait; it does not check
    for conflicts, nor what the remote has unless it is given a lease; and spruce learns of it with the next
    `Repo::fetch`, until then the record still counts as pending. So a landing that pushes main with `git push` and the
    record in the same or another `git push` still needs `Repo::fetch` and `Repo::push(&[])` afterwards.

- **Fixed: on a busy computer safe mode now and then refused a commit right after a checkout** because of a file with a
  filter that nobody had changed («it is as new as the index»). Whether the file system tells two quick writes apart is
  measured, and a measurement during which spruce had to wait for the processor counted as a no. It is repeated now.

## 0.9.2

Released 2026-12-22.

- **`records = "remote" | "local"`: task records can stay in the clone.** With `local` (in `.spruce/config.toml`, or in
  the personal `.git/spruce/config.toml`, which wins) no command, hook or merge sends a task, review, `pr.toml`, mark or
  lock to the remote, and no fetch changes or deletes one; code is pushed as before. `status` and `doctor` say so in one
  line, `lock`, `locks` and `review` say that nobody else sees them. With `journal.mode = "local"` nothing of spruce
  leaves the computer (README «Nothing of spruce leaves my computer»).
  - The switch to `local` deletes nothing, here or on the remote. The switch back publishes nothing by itself: the clone
    stays local until `spruce records publish` has shown what would go and is repeated with `--yes`, or
    `spruce records discard --yes` takes the remote's records.
  - The first spruce command (or `Repo::open` of a program) after the switch to `local` takes the record and journal
    refspecs out of `remote.<name>.fetch`, whether it fetches or not: a plain `git fetch --prune` deletes no record then.
- **Fixed: a fetch from a remote whose `refs/spruce/*` had been removed deleted all records of the clone without a
  word.** A fetch that finds all records gone, or many at once, now keeps them, says what can be done and leaves records
  local until a person decides. One record deleted elsewhere is still deleted here.
  - Library: new `Repo::local_records()` and module `records`. `status` and `doctor` always have `records` in
    their JSON, `lock`, `locks` and `review` when records are local.
- **Commands that read the journal no longer start three git processes for each session.** `journal stats`,
  `journal prune`, `usage`, `why FILE:LINE`, `merge` and the viewer read all the sessions they need at once, with a number
  of git processes that does not depend on the number of sessions, and keep what they read in
  `.git/spruce/journal-cache/` (a journal repository's store: in a folder of its own). On a repository with 89 sessions
  and 8,589 events `usage` went from 0.7 s to under 0.05 s. The answers are the same. The cache is not in git, only its
  owner can read it, and it can be deleted at any time: a missing, damaged or outdated file is made again, and a
  rewritten journal is never answered from it. `journal prune` deletes the events of the sessions it prunes from it, and
  now also their text in `.git/spruce/search-cache/`, which only the owner can read from now on too. With safe mode on, a
  journal with something forbidden in it gets no copy there, and `spruce safe check --history` looks at what only the
  cache still has.
  - Library: the same functions, faster; a program that reads journals (`Repo::journal`, `journal::events`,
    `journal::all_events`) now writes this cache.
- **Fewer round trips to the remote.** With 0.5 s added to each connection, `finish` of one file takes 1.1 s instead of
  2.6 s, and the Stop hook of an agent's turn 1.1 s instead of 2.1 s.
  - `spruce finish`, `spruce commit --push` and the Stop hook fetch once and push once: the branch, its record and the
    project's journals go in one atomic push (before: up to 2 fetches and 3 pushes). `desc` and `ready` fetch once. The
    Stop hook pushes nothing when there is nothing to send; a new main is merged in before the push, not pushed after it.
  - A remote that refuses the whole because of a journal gets the branch and its record without it, as before; journals
    then go by themselves until the remote takes them. Journals of `journal.mode = "remote"` go to their own repository
    only.
  - `finish` that is refused (no description, unresolved conflicts, a lock of another branch) no longer pushes the branch
    first: nothing is sent.
- **Commands that only show things do not fetch again within 5 seconds of the last good fetch**: `status`, `log`, `locks`,
  `branch list | show | revisions | interdiff`, `review` without a verdict, `mark list | show`, `pr show | list`. Their
  JSON has `fetched_secs_ago`. New `git.fetch_fresh_secs` (default 5; 0: always fetch). `pull`, `merge`, `finish`,
  `verify` and all that change something always fetch.
  - Library: `Repo::fetch` and `Repo::fetch_soft` always fetch, `branch_ready` and `branch_merged` stay at one fetch and
    one push. New `ops::autopull::publish_turn`; `config::GitSection` has the new field `fetch_fresh_secs`.
- **`spruce why FILE` is several times faster in a repository with many landed branches.** For each commit that names no
  task it read the branch records again and asked git about every landed branch, one process each. Now the records are
  read once and the ancestry comes from one `git rev-list`, whatever the number of branches; the journals of a command
  are read once too. The answers are the same, also in shallow and partial clones. `spruce why FILE:LINE`, the viewer
  and `Repo::why` use the same code. Nothing changes for a program that uses the library.
- **Fixed: `spruce journal resync` beside a running import could say "0 added" and leave out prompts and replies.** The
  `spruce agent flush` a finished turn leaves behind set the place up to which the transcript is read back to its own, and
  the resync read only what came after it. What it left out came back only with another resync. Now a resync reads the
  whole transcript once the other import is done. It says on stderr that it waits, and fails with `locked` (exit 3) after
  ten seconds, as before.
- **Fixed: a killed hook or flush loses nothing.** Its lock on the transcript ends with the process (it held the others
  up for a minute, in which hooks recorded nothing); a prompt that was in the transcript before its hook recorded it, and
  the tokens of the last lines, are found by the next import. Tokens are not counted twice either.
- **Fixed: a pruned session could still come back** when a flush that was running during the prune had nothing to add: it
  left a state file, and the next flush took the session for a new one.
  - Library: `journal::save_state` with a `Repo::completing` handle fails with `unknown_session` for a session without
    steps, and writes the file whole or not at all; new `journal::write_atomic`.

**What CM changes for this release:** nothing has to change in its code; the pinned version and the binary on Machines go
up together. `Options`, `Identity` and `Adopt` are as they were, and no public item was renamed or removed. The one
public struct with a new field is `config::GitSection` (`fetch_fresh_secs`), which CM does not build. Good to know:

1. `Repo::open` with any options follows `records = "local"` of the repository. `Options.local_records: true` still wins
   and works as before. Ask `repo.local_records()`, not the option, when it matters where records are. Any other value of
   `records` than `"remote"` and `"local"` fails the open with `bad_config`.
2. `Repo::open` can now write the git config of a repository with local records (it removes refspecs from
   `remote.<name>.fetch`, once). When it cannot, the open succeeds and the next one tries again.
3. Records do not travel between Machines then: a task adopted on one is `not_found` on another. CM must read and write
   the records of such a repository in one clone.
4. After a fetch that found the remote emptied, `branch_ready` and `branch_merged` succeed with the record kept in the
   clone only. `Repo::take_journal_warnings` has the text for a person; `status --json` says
   `records.reason = "remote_emptied"`.
5. Programs that read journals through the library write `.git/spruce/journal-cache/` too. It holds prompts, only its
   owner can read it, and it can be deleted at any time.

## 0.9.1

Released 2026-12-22.

- **Fixed: in 0.9.0 a commit in safe mode could leave out an edit, without a word.** It happened to an edit made in the
  same second as the commit before that left the file at the same size: the new commit did not have it, and `git status`
  was clean afterwards. The edit stayed in the file on disk. It is committed now. An edit that 0.9.0 left out shows again
  in `git status` once the times of the files change: `git ls-files -z | xargs -0 touch -c` in that worktree.
- **Bringing journals to another computer** (README «Bringing journals to another computer»): `spruce journal export
  --session ID... | --prefix TEXT [--have FILE|-]` writes sessions of any source (`normal`, `local`, `remote`) as one
  stream with events, attachments and snapshots, `spruce journal import` stores them, and `spruce journal have` says what a
  clone has, so that a repeated transfer carries only what is missing. A session keeps its id and its source unless
  `--journal-source` names another; nothing is pushed. A cut stream leaves whole steps, a repeat adds nothing twice, a
  diverged session stays as it is and is reported. Ids, names and sizes are checked, and safe mode at the receiver looks
  at every step before it is stored. What the sender cannot read costs a snapshot or the rest of its session, never the
  other sessions, and is reported (`without_snapshot`, `unreadable`). An import into a partial clone asks the project's
  server for nothing: a snapshot on a commit that was not fetched is `missing_base`, as in any clone.
  - Library: new module `journal_stream` (`export`, `import`, `have`, `Have::read`; `Select`, `ImportOpts`, `Limits`,
    `State`), and `Repo::journal_export`, `journal_import`, `journal_have`. They work on a `Write` and a `Read`, one
    content at a time. The structs and `State` of the module are `#[non_exhaustive]`: make `Select` and `ImportOpts` (with
    its `Limits`) with `default()` and set their fields, and give a `match` on `State` a `_` arm.
- **Safe mode: what git stages is staged by git itself**, outside the object store, and checked there. Programs of
  `filter=...` (`.gitattributes`: git-lfs and others) are not run in safe mode any more, since they may keep a copy of
  what they are given: a new or changed file with such a filter is refused (`safe_not_inspected`), also when the program
  would change nothing in it, but for a git-lfs pointer standing in the place of its file.
  - A file with a filter that nobody changed since git wrote it does not stop the work: `pull` brings one that changed on
    main, `revert` one back, and a commit in the second of a checkout goes through.
  - A file over the limit is refused by its size, in a commit, `safe check` and a snapshot, and not copied into
    `.git/spruce` first; one that grows in between is still refused.
  - What a killed process left (`index.lock`, its folder in `.git/spruce`) is cleared by the next operation in safe mode,
    not after a day or never; that of a living one is known by a lock of the kernel and stays.
  - `spruce safe check` works when `.git` cannot be written.
  - A pull that only deletes a file in a repository with no folders no longer ends with `not a valid object`.
  - Line ends are stored as git stores them: a file committed with CRLF keeps them under `core.autocrlf=input` or
    `* text=auto`, and a `.gitattributes` or `.gitignore` that only the index has counts.
- **`spruce journal prune` succeeds only when nothing of the pruned sessions is left** (`journal.mode` `local` and
  `remote`). An error while deleting was dropped, and the files stayed for a day or for good. Now the prune tries again
  for about two seconds and then fails with `prune_incomplete` (exit 1), which names what is left (JSON: `left[]` with
  `path` and `reason`); everything else is deleted. That covers sessions, contents of snapshots, state files and snapshot
  indexes, and for `remote` the objects `git gc` could not delete, about which git only warns. The next prune finishes
  the work, also when it has no session to prune and when the one before was killed. It never touches a temporary folder
  of a process that lives; the clean-up of folders older than a day does not either now.
- **A pruned session does not come back by itself**, in every `journal.mode`: the `spruce agent flush` that the end of a
  turn leaves behind for some seconds made the session anew from the whole transcript when a prune was faster. It now
  leaves a session alone that has neither steps nor a state file here (called by hand for such a session, too).
  - Library: new `Repo::completing` (a handle that adds steps to existing sessions only, else `unknown_session`) and
    `journal_store::presence`.
- **The release does not repeat checks that already passed**: `scripts/release_next.sh` asks GitHub for the workflow `ci`
  on exactly the released commit. Passed: formatting, clippy and the tests are not run again; still going: it waits;
  failed or cancelled: it refuses and publishes nothing; no run or no answer: it runs them itself, with `cargo nextest`
  when it is installed. `RELEASE_FULL_CHECKS=1` always runs them; `cargo package` always runs.

**What CM changes for this release:** nothing has to change: public items were only added, and `Options`, `Identity` and
`Adopt` are as they were. Good to know:

1. To bring a Run's journal home, pipe `spruce journal have` (home) → `export --have -` (Machine) → `import` (home), or
   call the three functions of `journal_stream`. Both sides need 0.9.1.
2. `spruce journal prune` (and `journal_prune::prune_cmd`, `prune_source_cmd`) may return the new error
   `prune_incomplete` (code 1) with `journal.mode` `local` or `remote`: run it again, or show what `left[]` names.
3. With safe mode on, a new or changed file with a filter program is refused with the known slug `safe_not_inspected`,
   also where 0.9.0 took it because the program changed nothing.

## 0.9.0

Released 2026-12-22.

- **Safe mode** (README «Safe mode»): `--safe`, `SPRUCE_SAFE=1`, or `safe = true` in `.spruce/config.toml` or
  `<git common dir>/spruce/config.toml`; any of them turns it on, none turns it off, `--no-verify` does not skip it.
  Secrets, unknown binary files, archives, executables and files over 10 MiB are refused before the first object is
  written, in files, messages, task records, journals and pull request discussions; before a push or a landing the whole
  history it adds is walked. `[safe_rules]` adds rules, `[[safe_exceptions]]` lets one exact content through. New command
  `spruce safe check [--history]` (exit 0 clean, 1 found, 8 not inspected; works with safe mode off, only reads). Python:
  `Repo(..., safe=False)`, `init(..., safe=False)`, `Repo.safe`, `Repo.safe_check(history=False)`. Off by default: nothing
  changes for those who do not turn it on. `cargo run --release -p spruce-vcs --example safe_bench` measures its cost.
  - An operation of several steps is refused before the first one for what the last one would be refused for: `commit
    --push`, `finish`, `pull`, `revert`, `merge --stack`, `close` of several tasks, `lock` in a task that is not
    published yet, `op undo` of a landing, `pr adopt`, `attach` and `reply`, main brought into a task by itself. A
    landing or a close whose locks could not be released is refused too.
  - It covers journals in every `journal.mode` (below): a store outside the project's git database takes no more than the
    project's would, a push to the journal repository is checked like one to the project's, and
    `spruce safe check --history` reads every store of this clone, the active one and the others; a finding there has
    the `source`.
  - A secret behind JSON or TOML escapes is found beside another finding of the file too, so an exception for the one
    does not let the other through; rules for paths (`[[safe_rules.paths]]`, `local` of `[paths]`)
    are for the files of the project, not for spruce's own records in a push or `--history`; the refusal of a lock's
    reason, a review or a reply to a pull request names the record as the whole-record check does
    (`locks.toml#lock[0].reason`, `review.toml#comment[2].text`, `pr.toml#comment[3].body`), so one exception is enough;
    `format/unreadable-image-text` takes no exception (it is a mistake of the policy). CM has nothing to change.
  - JSON of `merge`: a worktree in `auto_pull.updated` whose push safe mode refused has a `reason` (the slug) beside
    `note`.
- In safe mode agent hooks end with an error (exit 1) when a snapshot, a checkpoint or a journal event was refused (after
  the rest of the step, when it was only a line of the transcript or the last reply); with it off they never fail, as
  before. One exception: a config file spruce cannot read, or a broken one that mentions `safe`, is an error of the hook
  too, since nobody can tell what it asked for.
- `spruce pr adopt` looks up the pull request's texts before it fetches the head.
- **Where journals are kept: `journal.mode = "normal" | "local" | "remote"`** (README «Where journals are kept», SPEC
  6). `normal` is what it was, byte for byte. `local` keeps events, attachments and snapshots in ordinary files under
  `.git/spruce/journal-local/`; `remote` in a git database of its own under `.git/spruce/journal-remotes/`, exchanged
  only with the private repository `journal.remote` (personal config only). In both, nothing of a journal gets into the
  project's git objects, refs, merge trailers or remote, also with an explicit `Options::journal_push`.
  - Every store is a *source* (`normal`, `local`, `remote-<hash>`). Sessions stay readable and restorable where they were
    recorded; one that began in another source is not continued (`session_source`). New: `spruce journal sources`,
    `--journal-source ID`, `<source>:<session>` wherever a session is given. JSON gains `source` (and `undo_session` in
    `restore` and `undo`, `sources` in `journal stats`, `journal` in `spruce run`).
  - Library: new module `journal_store`; new `Repo::journal_sources`, `journal_source`, `journal_sessions_in`,
    `take_journal_warnings`, `journal::bind_session`, `journal::sanitize_id`, `journal::sessions_of_cmd`,
    `journal_prune::prune_source_cmd`, `journal_history::Reader::source_of`. New fields: `journal::State::source`,
    `journal::StepDiff::source`, `journal::Restored::{source, undo_session}`, `search::Hit::source`,
    `config::Journal::{mode, remote, remote_ignored}`. Python: `source=` / `journal_source=` arguments.
  - **CM needs no change for it**: `Options`, `Identity`, `Adopt` and every public function are as they were, and without
    the setting so is the behaviour. On a Machine whose clone sets `journal.mode`, `journal_history::Reader` shows the
    sessions of every source; a name may then start with `<source>:`, when two sources have the same id.
- Fixed: `spruce commit --push --json` now reports the journal exchange, as `spruce push` does: the JSON gains `journal`
  (only when a commit was made and pushed). CM has nothing to change.
- Fixed: `spruce restore --step N PATH` failed for a file that only the snapshot has (neither on disk nor in the index).

**What CM changes for this release:**

1. `config::Config` has a new public field `safe: bool`, and `config::Journal` has `mode`, `remote` and `remote_ignored`;
   code that builds them as literals needs these (or `..Default::default()`). The same goes for the other structs whose
   new fields are named above. `Options`, `Identity` and `Adopt` did not change, nor did any function CM calls: safe
   mode comes from the config files, or from `Options { .. }.safe()`, which carries it in `git_env` (`SPRUCE_SAFE=1`).
2. With safe mode on, every call that writes or publishes may return an error with the slug `safe_blocked` (code 1) or
   `safe_not_inspected` (code 8), its details in `data.safe`. Opening a repository whose config has a malformed `safe`,
   `[safe_rules]` or `[[safe_exceptions]]` returns `bad_safe_policy` (code 2), with safe mode off too.
   Retrying does not help: show the message. `safe::is_refusal(&e)` tells the first two from other failures.
   `slot::reuse` checks the description and the start commit before it touches the slot. The merge drivers follow the
   config of the repository.
3. New in the library: module `safe` (`Report`, `Finding`, `Failure`, `Status`, `Audit`, `Stats`, `scrub`), `Options::safe`,
   `Repo::is_safe`, `Repo::safe_check`, `Repo::safe_stats`, `Config::load_with`, `journal::try_push_journals`,
   `overlap::try_conflicts`, `ops::autopull::end_of_turn` (as `push_journals`, `conflicts` and `at_end_of_turn`, but a
   refusal is returned); `Error` is `Clone`.

## 0.8.2

- **Local `people.toml` and `verify.toml`** (for CM's «no tool files in the repository» option). When main's tree
  has no `.spruce/people.toml` (or `.spruce/verify.toml`), `spruce verify` reads `<git common dir>/spruce/people.toml`
  (`.../verify.toml`) instead; main's file always wins, and the local one is then not read. Roles, violations,
  accepted exceptions and warnings are the same with either file; messages and errors (`bad_people`,
  `bad_verify_toml`) name the file read. `verify --json` gains `people_file` and `verify_file` (the file read, or
  null); `landing::Report` gains the same two fields. There is no command that writes `verify.toml`; the local one is
  edited by hand. Library: new `people::PATH`, `people::LOCAL`, `accept::LOCAL`; `People::load` and `Accepts::load`
  fall back to the local file. Nothing existing renamed; `Options`, `Identity` and `Adopt` unchanged: CM needs no
  change.
- **Merge drivers from `info/attributes`**: checked and documented (README «No spruce files in the tree»): with the
  driver lines in `<git common dir>/info/attributes` and the git config from `spruce merge-driver install
  --no-attributes`, `spruce merge` merges lock files and code files through the drivers with no `.gitattributes` and
  no `.spruce/` in the tree. No code change was needed.

## 0.8.1

- **Trajectory metrics of agent Runs** (SPEC 6f, decision "trajectory events"). A program that runs an agent writes
  `call` events (one per tool call: id, start order, kind, a hash of the file, end, success, timeout and limit,
  result bytes) and `model` events (fixed tokens per model request, when reported apart) with `data.trajectory`;
  no prompt, argument, path or output goes in. `spruce journal stats [--days D] [--now TIME]` keeps every field and
  adds `trajectory_format` and `trajectory` (per-session statistics, and two periods compared by family and model:
  edit → read rate, timeouts, result bytes median and p90, fixed tokens median, with sample sizes). Library: new
  modules `journal_trajectory` and `journal_trajectory_stats`, new `journal_prune::stats_cmd_at`; nothing existing
  changed. CM needs no change; `spruce journal record` of 0.8.0 already records these events.

## 0.8.0

- **`spruce run [--rev R] [--take R:PATH]... [--keep] -- CMD`** (decision d-0016): CMD in a throwaway worktree
  detached at R (default `HEAD`, so only committed work), with PATH taken from other revisions, prepared like a new
  task worktree; removed when CMD ends, also on Ctrl-C or SIGTERM (the signal goes to CMD first). The exit code is
  CMD's (127 when it cannot start); `--json` prints one line `{rev, rev_name, takes, dir, exit, seconds, kept,
  command}` after CMD's output; the journal gets one `run` event. While it runs the worktree is locked
  (`spruce run (pid N)`): `worktree prune` (also `--auto`, d-0017) keeps it (`kept[].kind = "running"`), and removes
  it once that process is gone, at any age. New in the library: `ops::throwaway` (nothing existing changed).

- **Worktrees of finished tasks go away by themselves** (decision d-0017). `worktree.prune_after` (default `"24h"`, `"0"` off): a worktree spruce made is removed that long after its task was merged or closed, when it is clean, holds no commit that is neither on a remote nor in the task, and no file outside the paths of class `cache` or `hidden` (path classes, d-0015) changed after the task ended; the task's record and journal stay. `spruce status`, `start`, `commit` and `serve` look at most once an hour (`.git/spruce/worktree-prune`) and leave the work to a detached `spruce worktree prune --auto`; removals are logged in `.git/spruce/worktree-prune.log`. Worktrees spruce did not make (it now notes its own in `<worktree git dir>/spruce/made-for`; older ones by the `worktree.dir` path) and the main worktree are never touched, by `worktree prune` either. `spruce worktree prune --dry-run` says why each other worktree stays (`kept[].kind`; JSON only gained fields and entries). `spruce worktree remove --if-touched TIME --if-head SHA` refuses (exit 4, `touched` / `head_moved`) when the worktree changed since a tool looked at it. Library: new module `ops::worktree_gc` (`prune`, `remove`, `due`, `claim`, `mark_made`, `cache_rules`; `touched_after` takes `&paths::PathRules`); `config::Worktree` did not change (the key is read on its own). CM needs no change.
- **Path classes** (decision d-0015). One ordered list, `[paths] rules = ["<class> <pattern>", ...]`, gives every path a class; the first match wins, the project's rules before the old keys and the built-in ones. `cache` (ignored build and dependency folders: `target/`, `node_modules/`, `.gradle/`, `.next/`, `dist/`, `vendor/`) is cloned copy-on-write into a new worktree and never snapshotted; `local` (the predicate `secret`: `.env*` but not `.env.example` and the like, `*.pem`, `*.key`, `id_rsa*`, `.npmrc`, `.pypirc`, `.netrc`, `.aws/`, `.ssh/`, `credentials.json`, ...) is copied into a new worktree and never snapshotted into the journal; `hidden` (`.venv/`, `__pycache__/`, `.DS_Store`, ...) is neither; `source` is the rest. A new worktree now gets the main worktree's ignored `.env`, so an agent can run the app there. A pattern is a `.gitignore` glob or `secret`. A tracked path stays source for copying and in snapshots; `spruce doctor` warns about a tracked secret (JSON `tracked_secrets`). `worktree.copy` and `journal.snapshot_ignore` keep working as `cache /<name>` and `hidden <name>/` rules. New command `spruce explain PATH [--json]`: the class, the rule (on the path or on a folder of it) and where the rule comes from (built-in, a `.spruce/config.toml` line, the personal config, an old key). Journal snapshots through git (sparse worktrees, `force_git_reads`) run one `git ls-files --others` more. Library: new modules `paths` (`PathRules`, `Class`, `is_secret`) and `ops::paths` (`explain`, `doctor`); `prepare::Prepared` has a new field `copied` (`#[serde(default)]`; JSON `prepared.copied`). `Options`, `Identity`, `Adopt` and `config::Config` did not change (`[paths]` is read on its own). CM needs no change.
- The release updates the Homebrew formula `bobuk-io/tap/spruce` (stage homebrew of `scripts/release_next.sh`, or `scripts/homebrew.sh --publish`) from `packaging/homebrew/spruce.rb.in`.

## 0.7.0

- **git starts again while its program is "text file busy".** On Linux a program file just written (a wrapper, a fake in a test) can be refused by exec for a moment while another thread's fork still holds it open; spruce retries the start a few times instead of failing with `git_missing`.

**What CM changes for this release:**

0. `Options` has a new field `local_records: bool` (default false): CM sets it to keep task records, `pr.toml`,
   marks, locks and journals out of the remote; only `refs/heads/*` is pushed, and fetches leave local records
   alone. `OpenPr` has a new field `remote: Option<String>` (the PR's repository; default the task remote), and
   `PrSynced` new fields `review_decision: Option<String>` and `head: String`.
0. `config::Worktree.fsmonitor` is `spruce_vcs_core::fsmonitor::Mode` (was `bool`), and `Config` has a new field
   `git: GitSection` (`timeout_secs`); code that builds them as literals needs the new types.
1. `BranchMeta` has a new field `pr: Option<spruce_vcs_core::pr::PrRef>` and `MergeOpts` a new field
   `gh: Option<spruce_vcs_core::pr::Gh>`: struct literals need `pr: None` / `gh: None` (or `..Default::default()`).
   `Options`, `Identity`, `Adopt` and `Step` did not change.
2. To land a copy of a task (`cm/land-<name>`, no metadata) with its PR's trailers, call
   `repo.pr_trailers(<task>)` and pass the pairs in `MergeOpts.trailers` (or append them to the commit message).
   `branch_merge` of the task itself adds them on its own; with `MergeOpts.gh` set it syncs the PR first.
3. `search::Kind` has a new variant `Pr` and `search::Hit` new fields `pr`, `author`, `url`. JSON output only gained
   fields.

- **`spruce pr`** (decision d-0014): GitHub pull requests as part of a task, through the user's `gh` login (spruce
  keeps no token; `SPRUCE_GH` names another `gh`).
  - `pr adopt N [--remote R] [--name NAME]`: the PR's head (`refs/pull/N/head`, one full refspec, `--no-prune`)
    becomes task `pr-N`, adopted and published like `branch adopt`; `pr = {host, repo, number, url, author,
    head_repo, head_branch}` in its metadata; then a sync.
  - `pr open [TASK] [--title] [--body|--body-file] [--draft] [--base]`: pushes the task to origin when
    `viewerPermission` allows (else, or when that push is refused, to the fork: `gh repo fork --remote=false` once,
    remote `fork`), then `gh pr create`; the body ends with `made with spruce`. Only code is pushed (one refspec,
    `--no-follow-tags`): never the journal or other spruce refs. The remote is kept in the metadata (`pr.remote`)
    and `spruce push` of the task pushes its code there too (JSON `pr_push`).
  - `pr sync [TASK]`: the whole PR in `pr.toml` next to `review.toml` in the task's meta commit (pushed with the
    other records): body, comments, reviews, line comments (path, line, side, commit, reply_to), timeline events
    (labels, assignments, review requests, state changes), CI check runs and statuses, the commits' authors. REST
    through `gh api --paginate`; a second sync adds only what is new (by GitHub id). Text is redacted first.
    Attachments linked from the texts (`*/user-attachments/*`, `*.githubusercontent.com`) are downloaded with
    `gh api <url>` into blobs `pr-file-<sha256>.<ext>` of the meta commit (flat, next to `pr.toml`), at most 10 MiB
    each and 50 MiB per task; others keep their URL with `fetched = false` and a `reason`, and never fail the sync.
    A new review that requests changes (approves) becomes a spruce `request_changes` (`approve`) comment by
    `github:@login`, so `spruce review` and `spruce status` show it with spruce's rules.
  - `pr reply [TASK] [--to ID] --body TEXT` (a line comment's thread, or a quoting comment), `pr show [TASK|COMMIT]
    [--files DIR]`, `pr attach COMMIT N|URL` (a commit landed outside `spruce pr`: the task that landed it, else a
    new merged task `pr-N`), `pr list`.
  - `spruce merge` of a task with a PR syncs it last (not for dry runs, offline or `local_only`; an unreachable
    GitHub does not stop the landing) and adds `PR: owner/name#N` and one `Co-authored-by` per author of the PR's
    commits but the lander (GitHub's `<id>+<login>@users.noreply.github.com` when the email is missing).
  - `spruce why FILE:LINE` names the task's PR and the line comments on that line (`pr`, `pr_comments`); `spruce why
    FILE` lists PRs (`tasks[].pr`, `prs`); `spruce log` marks landings with `#N` (`commits[].pr`); `spruce search`
    searches PR discussions too (`--type pr`; the viewer's search has a `pr` tab).
  - `pr open --remote R` targets another remote. A fork is pushed to by URL in the scheme of the upstream remote
    (ssh with the same host alias when it is ssh, else https); no `fork` remote is added (an existing one is used).
    No push and no fork: error `cannot_fork` saying why and what to ask the owner. Records go where the task's
    records go; when that remote refuses them, the PR is recorded locally. An ssh host alias in a remote URL is
    resolved with `ssh -G`. Comments, reviews and line comments keep `author_type` (`User`, `Bot`, ...);
    `PrSynced` and `pr.toml` carry the PR's `review_decision` (GraphQL), `PrSynced` its `head`.
  - `Options.local_records`: only code goes to the remote; every spruce record stays local.
  - Library: `spruce_vcs_core::pr` with `Gh`, `PrRef`, `PrState`, `PrTask`, `OpenPr`, `PrSynced`, `Discussion` and
    `Repo::pr_adopt`, `pr_open`, `pr_sync`, `pr_of`, `pr_discussion`, `pr_trailers`, `pr_reply`, `pr_attach`.
  - New dependencies: `gix-url` (remote URLs), `sha2` (attachment names).
- **fsmonitor hardening**. A stuck git fsmonitor daemon (macOS: "watching", but FSEvents no longer reach it) made
  every `git status` hang.
  - Deadline: git commands that may wait on the daemon (status, diff, ls-files, add, commit, update-index, checkout,
    switch, merge, reset, stash, worktree, restore, rm, ...) get `[git] timeout_secs` (default 20; 0 = none). Past
    it, with `core.fsmonitor` on, spruce kills the command, stops the worktree's daemon (`git fsmonitor--daemon
    stop`, then SIGTERM on macOS to the git process holding its `fsmonitor--daemon.ipc`, found with `lsof`) and
    runs the command again with `-c core.fsmonitor=false` when that is safe (reads always; add/commit when the
    index and HEAD's reflog did not change; others when they left no lock and no change); else error
    `git_timeout`. With fsmonitor off a slow command is simply waited for. One warning line on stderr.
  - Network commands (fetch, push, pull, clone, ls-remote) always run with `-c core.fsmonitor=false` and no deadline.
  - `worktree.fsmonitor` is `"auto"` by default: on only for repositories with 20 000 tracked files or more (index
    entry count); `true`/`false` keep working. `worktree remove`/`prune` stop the removed worktree's daemon.
  - `spruce doctor [--fix]`: fsmonitor daemons (macOS) and the leaked ones whose repository is gone; `--fix` stops
    them.
  - Library: `Git::with_timeout`, `Git::with_program`, `git::DEFAULT_TIMEOUT`, module `fsmonitor` (`Mode`,
    `wanted`, `is_on`, `stop`, `daemons`, `take_warnings`). For CM: `config::Worktree.fsmonitor` is now
    `fsmonitor::Mode` (was `bool`) and `Config` has a new `git: GitSection`. Tests set `core.fsmonitor = false`.

## 0.6.0

**What CM changes for 0.6.0:**

1. Bump the pinned `spruce-vcs-core` to 0.6.0 and the `spruce` binary on Machines to 0.6.0.
2. `Adopt` has a new field `parent: Option<String>`: the struct literal in `cm-git/src/spruce.rs` (`write_adopt`)
   needs `parent: None` (or `..Adopt::default()`). `Options`, `Identity`, `Step` and `BranchMeta` did not change.
3. `landing::Checked` has a new field `record_pending: bool` (CM only reads it).
4. `ops::merge::merge_in(repo, name, dry_run, offline)` is now `merge_in(repo, name, &MergeOpts)`; CM does not call
   it. To land through spruce, call `Repo::branch_merge` (below). JSON output only gained fields.

- **`Repo::branch_merge(name, &MergeOpts) -> Result<Merged, MergeError>`**: the landing of `spruce merge` for a
  program. `MergeOpts::default()` is exactly what the CLI does. The options:
  - `head`: land this commit instead of the branch's published head, so a branch that was never pushed lands. In a
    push landing the remote branch is deleted only when it is at that head.
  - `expect_main`, `expect_tree`: when main (after the fetch, if any) or the merged tree is not this, the call fails
    at once with `main_moved` and does not retry onto the new main; the error data has the new `main` and the
    `tree` the merge gives on it (and the expected values). A push lost to a record or branch change is still
    retried while main stays the expected one. Without them the retry is as before; its final `main_moved` gains
    `main`.
  - `local_only` (a local main only, else `remote_main`): no fetch and no push. Main, the record and the branch
    delete go in one local ref transaction (`git update-ref --stdin`); the branch is left out of it when a
    worktree has it checked out or it is not at the landed head, and `cleanup_local` runs as before. Locks are not
    released and journals are not pushed: the caller publishes the record later. The head defaults to the local
    branch.
  - `auto_pull: false`: no auto-pull into other worktrees after the landing (`auto_pull` is then
    `{"updated": [], "skipped": []}`).
  - `trailers`: more `Key: value` lines after spruce's own trailers and `Spruce-Journal` lines (e.g.
    `Committed-By: CM`); a key of letters, digits and `-`, a value on one line, else `bad_trailer`.
  - `dry_run`, `offline`: as `--dry-run`, `--offline`.
  `Merged`: `branch`, `commit` (`None` for a dry run), `tree`, `main_before`, `head`, `structural`, `ready`,
  `certified`, `stat`, `journals`, `auto_pull`. `MergeError`: `Conflict { paths, main }`, `MainMoved { main, tree }`,
  `ParentOpen { parent }`, `Empty`, `Unpublished`, `AlreadyMerged`, `Closed`, `NoDescription`,
  `UnresolvedConflicts { paths }`, `Other(Error)`; `slug()` gives the CLI's error kind. A real landing is recorded in
  the operation log as `merge`.
- **`spruce merge --dry-run --json`** also gives `main`, `head` and `structural` beside `tree`. A landing's JSON
  gains `tree`, `main_before` and `head`. The `conflict` error is now `ErrorKind::Conflict` with its paths (same
  code and slug) and its data gains `main`; `parent_open` gains `parent`.
- **Stacks by adoption**: `Adopt.parent` (`spruce branch adopt NAME --on PARENT`) adopts a branch stacked on an
  open branch, as `spruce start --on` makes one: the record gets `parent` and `parent_head` (the merge base with the
  parent's head), and the default base is that head. A parent that is not tracked is `unknown_branch`, one that is
  not open `parent_not_open`.
- **`verify` with a local main and a remote**: a landing that is not on the remote's main yet, whose record here is
  missing or still open (a fetch brought the remote's copy, or pruned a record never published), is not a violation:
  `record_pending: true`, and `(record not published yet)` in the human output. Once main is published, such a
  landing is a violation again (`no_meta`, `meta_not_merged`).
- A journal step of kind `tool` without a snapshot (`Step` with no `worktree` and no `tree`) already worked; a test
  now covers it.

## 0.5.1

Released 2026-12-17.

**What CM changes for 0.5.1:** bump the pinned `spruce-vcs-core` to 0.5.1 and the `spruce` binary on Machines to
0.5.1, nothing else. The public structs (`Options`, `Identity`, `Adopt`, `Step`) and the JSON output did not change.

- **Journal snapshot after a checkout.** The racy rule of the snapshot taken in process compares the
  modification time of a file with that of its private index by seconds and nanoseconds when both have
  nanoseconds (else by whole seconds, as before; equal is still racy). Steps right after a slot checkout no
  longer read again every file the checkout wrote in the same second as the index: once the index has been
  written after them, a step reads only what changed. The 20 ms / 2 s `recent` rule (files read within it
  are read once more by the next step) is unchanged. Measured on Linux with `journal_bench -- . --cm --turns 5
  --after-checkout`: later snapshot steps after a checkout 6.6 / 6.7 ms (median / p95) before, 1.2 / 1.3 ms
  now; the first step 6.5 / 7.0 ms before, 6.7 / 7.2 ms now; the most files a later step read: 1 now (the
  bench of the old rule could not count reads).
- New hidden `journal::snapshot_reads()`: the files and bytes the snapshot taken in process read in this
  process, for tests and the bench (like `force_git_reads`).
- `examples/journal_bench.rs`: flag `--after-checkout` (with `--cm`): 10 rounds of every tracked file
  rewritten as by a checkout, a pause past the `recent` margin (30 ms; 2.1 s where file times are whole
  seconds), then 3 CM turns; prints an `after checkout:` line (first and later snapshot steps, median/p95 ms,
  the most files a later step read). The same rounds with no pause go on a line of their own
  (`no pause after checkout:`): there the steps that follow within the margin read the checkout's files again,
  by the `recent` rule, which stays as it is (Linux updates file times by the clock tick).
- **Branch records under signing settings** (`ready`, `merged`, `mutate`, `slot::reuse`): branch records are
  written unsigned, as before: `git commit-tree` never got `-S`, so `commit.gpgsign` and `user.signingkey` never
  signed them. No signing key is read or used. A signing setting no longer sends the record through git: it is
  written in process, byte for byte as before. Measured on Linux with `record_sign_bench` (commit.gpgsign=true,
  50 runs): 4 git processes -> 0 (only `commit-tree` with a commit encoding or no identity); median / p95
  5.30 / 5.68 ms -> 0.125 / 0.136 ms. With a commit encoding or no identity in the environment the blobs and
  the tree are written in process and only `commit-tree` goes through git.

## 0.5.0

**What CM changes for 0.5.0** (the detailed paragraphs follow and stay as they are; the public structs `Options`,
`Identity` and `Adopt` did not change):

1. In CM, bump the pinned `spruce-vcs-core` from 0.4 to 0.5. The `spruce` binary on Machines must be 0.5.0 too
   (merge drivers, `journal record`).
2. In spruce mode, `cm_git::release_branch` + `cm_git::reuse_slot` + `spruce_life::run_started` in
   `SlotPool::prepare` / `steps::spruce_adopt` are replaced by one `slot::reuse(&Reuse { .. })`. The repair rule
   (`recreate`) stays, hooks and signing stay with CM, and the record at Run start is not pushed.
3. In `cm-git/src/spruce.rs` `write_adopt`, `git merge-base` becomes `r.merge_base(..)`. Optionally, `rev-parse`
   becomes `repo.git.rev(..)` and `remote get-url` becomes `repo.has_remote()` in `ready`/`merged`/`publish`.
4. The journal step (229) and the merge train need nothing more than the new version.
5. The `.gitignore` entry (gix-ignore / gix-glob): CM needs no change; its public API does not change (see the
   note at the end of the first paragraph below).

**A journal step starts no git process.** A usual step (`Repo::journal_record`, `journal::append_from`) no longer
runs `git add -A`, `git write-tree` and `git update-ref`, and a second `Repo::open` of the same path with the same
`Options` no longer runs `rev-parse` and `config -l`:

- The snapshot is taken in process (new `snapshot.rs`, `ignore.rs`): spruce reads and writes its private index
  `<git dir>/spruce/snapshot-*.index` itself, the same file in git's format (version 2; 2 and 3 are read), walks the
  worktree by stat against it (stat and folder listings on a few threads, as git preloads its index; a file is read
  again when its stat data changed or it is not older than the index, git's "racy git" rule), writes new blobs and
  trees through `Odb`, and keeps the trees of unchanged folders in the index's cache-tree (`TREE`) extension.
  Ignore rules are git's (`.gitignore` per folder, `info/exclude`, `core.excludesFile`, the step's `exclude`,
  `journal.snapshot_ignore`); a file the snapshot index tracks goes in even when ignored. The patterns of the ignore
  files are parsed and matched by the gix-ignore 0.24 and gix-glob 0.29 libraries (ASCII case folded under
`core.ignorecase=true`, the default of `git init` on macOS, else case-sensitive; no precious
  `$` files: `$x` is the file `$x`); `ignore.rs` keeps only the check of attributes files. spruce still picks the
  files to read (a `.gitignore` per folder, applying below its folder; `info/exclude`; `core.excludesFile` or
  `$XDG_CONFIG_HOME/git/ignore`) and the last matching rule wins, the deepest `.gitignore` first. An ignore file
  gix-ignore reads otherwise than git sends the snapshot to git: a NUL byte, a `\r` as its last byte, a line of
  whitespace other than spaces alone (such as a tab), or the byte order mark of an encoding other than UTF-8. The
  tree is the one `git add -A --sparse` + `write-tree` give on the same index (`tests/journal_snapshot_same.rs`
  compares them for each worktree state), and either way can follow the other on the same index file. The tracked
  `snapshot_ignore` folders are read from the real index too (no `git ls-files`).
- The journal ref moves by its files: `<ref>.lock` created exclusively (another writer's lock waited for up to
  `core.filesRefLockTimeout`, as git does), the old value checked against the loose ref or `packed-refs`, the new
  one renamed into place; the reflog is written only when git would (`core.logAllRefUpdates = always`, or a log
  exists). Compare-and-swap and the retry on a race are as before.
- `Repo::open` keeps the `rev-parse` answer and the config list in process memory, per path and git environment.
  The config is read again when one of its files changes (size, times or inode: the repository's, the worktree's,
  the global and the system one) or was written just before the read (20 ms; 2 s where file times are whole
  seconds), and is not kept at all when it has `include`/`includeIf`; `.spruce/config.toml` is read every time.
  When the repository's files answer for themselves (`gitfiles::open`), even the first open starts no git; what is
  kept covers the cases they leave to git.

Everything else goes through git exactly as before: a sparse worktree; an object format other than SHA-1;
reftable; `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY`, `GIT_COMMON_DIR` or `GIT_INDEX_VERSION`
set; `.gitattributes`, `info/attributes` or a global or system attributes file naming `filter`, `text`, `eol`,
`ident`, `crlf` or an `encoding`; `core.autocrlf` not false; `core.fileMode=false`; `core.symlinks=false`;
under `core.ignorecase=true`, a name met in two cases in one folder (on disk or in the index, as a rename that changes
only the case), a non-ASCII name, a `.gitignore`/`.gitattributes`/`.gitmodules` spelled in another case, or an
ignore pattern gix-glob folds otherwise than git (an upper-case letter after `\` or alone in a bracket expression,
a range with an upper-case end, a reversed range); a non-ASCII name with `core.precomposeunicode`; a submodule or nested repository; a split
index, index v4 (`index.version=4`, `feature.manyFiles`), an unknown index extension; an `exclude` entry with glob
characters; a file that cannot be read; `GIT_ATTR_SOURCE` or `attr.tree`; for the ref, a symbolic journal ref,
`core.sharedRepository` or `core.fsync`. `journal::force_git_reads(true)` (doc-hidden) now also turns off the
in-process snapshot, the in-process ref update and what `Repo::open` keeps, so tests and benchmarks compare both
ways. Events, snapshots and journal refs, the JSON and the public structs (`Options`, `Identity`, `Adopt`, `Step`)
are unchanged; **CM needs no change** (only the version bump). spruce-vcs-core has new dependencies, `gix-ignore`
0.24 and `gix-glob` 0.29 (rust-version 1.88, as the workspace); its public API does not change, and CM needs no
change for them.

Measured with the new `journal_bench --cm` (a `Repo::open` per step as CM does; a turn is a `prompt` step and a
`turn` step with a snapshot, a call one edited `.rs` file and a `tool` step with a snapshot excluding `target`; 50
turns of 2 calls; `--at <rev>` checks the clone out at a commit) on a clone of CM at 1633c35 (2970 files), Linux,
Ryzen 9 7950X3D, git 2.53, tmpfs, load average ~20 from other work: turn 4.9 ms median / 5.8 ms p95, call 5.3 /
5.9, 0 git processes per step; through git (`--git-reads`) 28.6 / 32.3 and 25.9 / 28.4, with 4 processes for a
`prompt` step and 7 for a step with a snapshot. On macOS (`core.ignorecase = true`, Apple M-series, APFS) the same
benchmark gives turn 9.6 / 13.8 ms and call 10.1 / 13.7 ms, also with 0 git processes per step.
`tests/journal_turn_cost.rs`: a second `Repo::open`, a step without a snapshot and a step with one after a file edit
each start 0 git processes.

**The repeat of a CM slot in one call, with 3 git processes: `slot::reuse`.** New public module
`spruce_vcs_core::slot`: `slot::reuse(&Reuse) -> Result<Reused>`. `Reuse` (has `Default`) has the fields `slot` (the
worktree), `slots` (the slots folder; `None`: the slot's parent), `branch` (`cm/<ticket>`), `start` (a revision),
`keep` (`git clean -e` patterns), `external_id`, `description`, `identity` and `git_env`. `Reused` (serializable)
has `branch`, `head` (the start commit), `record` (the record commit written now; `None` when the branch had one),
`freed` (worktrees whose HEAD was detached), `settled` (`{ path, op, reset }` per ended operation) and `by_files`.
What it does, in the order CM did it: it reads the worktrees and their HEADs from `<common>/worktrees/*` and frees
the branch in the slots that hold it (checked out, or rebasing it), and in records whose folder is gone; a worktree
outside the slots that holds it is an error (`branch_checked_out`) and nothing changes. It ends an unfinished merge,
rebase, cherry-pick or revert, found from the state files, with cm-git `settle_slot`'s commands (git runs only
then). It resolves `start` from the ref files, writes the branch record as cm-git `Spruce::write_adopt` does
(`adopt`, base and head = the start commit, the identity as author; straight into the object store), unless the
branch has one (which stays, as `Spruce::adopt` leaves it). Then one `git update-ref --stdin` moves the branch,
creates the record and detaches the HEADs of the slots that give the branch up; `git switch -q --force --no-guess
<branch>` puts the slot's HEAD, index and files on it; `git clean -q -d -x --force --force [-e <keep>]...` removes
untracked and ignored files. Every git process runs with `-c core.hooksPath=/dev/null` (cm-git's `Git` runs with
hooks off). In the usual case that is all: 3 git processes, no `Repo::open`, no `git config` (the config files are
read: system, global, local, worktree, includes). Where the files cannot give a sure answer (reftable, SHA-256,
`core.worktree`, `GIT_DIR` and every other `GIT_*` variable but the harmless ones such as `GIT_CONFIG_GLOBAL`,
`GIT_TRACE*`, `GIT_SSH_COMMAND`, a config the reader does not understand) it runs CM's old commands (`worktree prune`
/ `list`, `switch --force -C`, `clean`, `Repo::open` and the record) with the same result; signing settings
(`commit.gpgsign`, `user.signingkey`, `i18n.commitencoding`) send only the record through git (`commit-tree`).
`tests/slot_reuse.rs` checks it against the old CM path on twin repositories (plain repeat, unfinished merge and
rebase, branch held by another slot or by a rebase there, untracked/ignored/kept files, branch that exists with and
without a record, stale worktree record, reftable, `commit.gpgsign`, a `GIT_*` variable): same HEAD, branch, index,
files, record (but its time), `git status --porcelain --ignored`. Nothing else changed; no field of `Options`,
`Identity` or `Adopt` changed.

`cargo run --release -p spruce-vcs-core --example slot_reuse_bench -- <repo> [--runs N]` times both paths on a clone
of `<repo>` with `cm/*` branches, worktree slots and a local bare remote. On a Linux machine (git 2.53, a clone of the
CM tree, 2970 files, 50 runs, a shared machine under load) the old CM 1633c35 sequence took 49 ms median (p95 55 ms,
19 git processes: `worktree prune` 1.2 ms, `worktree list` 1.3, settle's `rev-parse` 1.3, `switch --force -C` 10.0,
`clean -dxff` 4.4, the hook's `git config` x2 2.6, `Repo::open` 2.2, record write and `update-ref` 3.7,
`remote get-url` 1.2, push of the record to the bare remote 20.7); `slot::reuse` took 16.9 ms median (p95 18.7 ms,
3 git processes). The steps `slot::reuse` replaces (or that can wait, the push) are 95% of the old path's time; the
hook config CM keeps is 5%.

What CM must change (with the version bump), in spruce mode: replace `cm_git::release_branch` +
`cm_git::reuse_slot` + `spruce_life::run_started` in `SlotPool::prepare` / `steps::spruce_adopt` with one
`slot::reuse(&Reuse { slot, slots: Some(self.slots), branch, start, keep, external_id: Some(ticket.name),
description: spruce_life::description(t), identity: Some(CM's identity), git_env: the remote env, .. })`; on an
error keep the repair rule (`recreate`). The hooks (`install_push_guard`, `install_spruce_hooks`) and the slot's
signing (`apply_signing`) stay with CM. Advice: do not push the record at the Run's start (`publish`: `remote get-url`
and a push, 22 ms of the old path's 49): `ready` publishes the record anyway (`Spruce::ready` pushes it before and
after `branch_ready`).

**The CM row "train batch" costs spruce 6.8–7.1x less (trainrow#01).** `cargo run --release -p spruce-vcs-core
--example train_bench -- --cm-row --runs 30` repeats the calls CM's train makes in spruce mode with no remote (per
branch `Repo::open`, the record through `meta::write` + `Repo::update_local`, `Repo::open`, `branch_ready` and the
gate's `git merge-tree`; main+A+B+C folded through `git merge-tree` twice; the Batch: per branch `Repo::open`,
`branch` + `meta::trailers`, `journal_history::Reader::sessions`, `git merge --no-ff`; `update_local` of main;
`git log --first-parent`, `Repo::open`, `branch_merged` x3) on a 624-line Rust file that A and B change in
neighbouring functions with a helper each at the same place, and the same chain on plain git; the overhead is the
difference. Linux, AMD Ryzen 9 7950X3D (a shared machine, load ~22 on 32 threads), git 2.53.0, 30 runs, run back to
back: the commit before the optimizations (`bd2c425`, `--cm-row` only), then the branch, twice.

| step | before: median / p95 ms, git / spruce processes | after | plain git |
| --- | --- | --- | --- |
| enqueue x3 | 50.3 / 53.4, 39 / 0 | 7.9 / 8.6, 3 / 0 | 4.3 / 5.5, 3 |
| fold x2 | 52.5 / 54.8, 18 / 2 | 27.8 / 29.7, 13 / 2 | 18.9 / 20.3, 12 |
| batch x3 | 48.5 / 52.7, 21 / 1 | 27.3 / 28.9, 12 / 1 | 23.3 / 26.2, 12 |
| update_local | 3.6 / 4.4, 3 / 0 | 1.5 / 1.7, 1 / 0 | 1.3 / 1.6, 1 |
| merged x3 | 28.2 / 30.4, 21 / 0 | 3.6 / 3.9, 1 / 0 | 1.4 / 1.8, 1 |
| chain | 184.0 / 190.4, 102 / 3 | 68.6 / 70.5, 30 / 3 | 49.3 / 52.1, 29 |
| **spruce overhead** | **134.7 / 138.3** | **19.8 / 15.6** | |

The second pair: 135.0 / 142.1 ms before, 19.1 / 20.7 ms after (7.1x / 6.9x). Git processes count those git and
the merge drivers start; "spruce" is the merge-driver runs. `crates/spruce-vcs/tests/train_row_cost.rs` pins the
new counts per step.

- **`Repo::open` starts no process** when the files tell: `path` holds `.git` (a directory or a linked worktree's
  gitfile), not bare, no `core.worktree`, owned by the user, no `GIT_DIR` / `GIT_WORK_TREE` / `GIT_COMMON_DIR` /
  `GIT_CONFIG` / `GIT_CONFIG_PARAMETERS`. The config is read as `git config -l` lists it: the system file
  (`$GIT_CONFIG_SYSTEM`, else asked once per process with `git var GIT_CONFIG_SYSTEM`), the global ones, the
  repository's `config` and `config.worktree`, `GIT_CONFIG_COUNT` entries, by git's syntax; a file with an
  `include`, a syntax git would reject or an unknown extension leaves it to git as before (`rev-parse`,
  `config -l -z`). New public module `spruce_vcs_core::gitfiles` (`Found`, `open`, `worktree_dirs`, `config`,
  `remote_configured`); `tests/gitfiles.rs` compares it with git.
- **`has_remote`** reads the config files instead of `git remote get-url` (git when a `remotes/` or `branches/` file
  is there, or the files cannot tell); the answer is git's.
- **`Git::is_ancestor` and the merge bases** of `branch_adopt`, `branch_ready` (revisions) and the new
  **`Git::merge_base` / `Repo::merge_base`** walk loose commits: one that reaches the other settles it with no
  process; anything else (a packed commit on the way, a shallow clone, grafts, more than 1000 commits) asks git.
- **Records and the operation log** (`refs/spruce/*`) are set in the ref files with git's lock-file protocol
  (`<ref>.lock` created exclusively, the old value checked under the lock, renamed into place) when git would do
  nothing more: no reflog to write (none exists, `core.logAllRefUpdates` is not `always`), no
  `reference-transaction` hook or `core.hooksPath`, no `core.sharedRepository`, files refs, no name clash, the
  object present, no other lock. Otherwise, and on any mismatch, `git update-ref` as before (same errors). Refs
  outside `refs/spruce/` (main, branches) still go through git.
- Loose objects of up to 2 KB (records, commits, op-log entries) are written as stored zlib streams (the compressor's
  setup cost more than it saved), read-only from the start. Object ids and content are unchanged.
- **`spruce merge-driver code`**: its plain command line skips the CLI parser; `git::program()` takes git from
  `GIT_EXEC_PATH` (git sets it for drivers: no `git --exec-path`); `.spruce/config.toml` is found from the worktree's
  files (no `git rev-parse`; `GIT_DIR` naming the same git dir and `-c` config that does not place the worktree are
  fine) and read only when the line merge conflicts; the line merge runs `git merge-file` on git's own `%O %A %B`
  (no temp copies). The structural merge parses the three versions on three threads, started while
  `git merge-file` runs (new public `spruce_vcs_merge::merge_files`), parses the result incrementally from ours'
  tree (debug builds and a corpus test check it against a fresh parse), counts lines beside it, and frees the trees
  on another thread. The driver keeps each result in `<common git dir>/spruce/merge-cache/` (at most 256 entries)
  keyed by the three versions, the path, both spruce config files and the `spruce` and `git` binaries: a train merges
  the same versions in its gate, its Luau check and its Batch. One driver run on the bench file, over git's own merge
  of it: ~17 ms before; now ~6.5 ms the first time and ~2.2 ms on a repeat.
- Merge results, conflicts and the choice between structural and line merge are unchanged:
  `cargo run --release -p spruce-vcs-merge --example replay -- .` prints the same before and after; records,
  trailers, the journal and the op log keep their format; fetch, push, CAS and the retries on `remote_moved` are
  untouched. `Options`, `Identity`, `Adopt` and JSON output are unchanged; nothing public was removed or renamed.

What CM changes (with the version bump; the `spruce` binary on the Machines must be this version for the driver's
part):

- `crates/cm-git/src/spruce.rs`, `write_adopt`: `r.git.run(&["merge-base", &mh, &head]).ok()` →
  `r.merge_base(&mh, &head)`: one git process less per adopt (3 in the row, ~3 ms here); the bench measures this new
  call. Optional, outside the bench (CM's own processes): in `ready` and `merged`,
  `Git::new(&self.path).run(&["rev-parse", "<x>^{commit}"])` → `self.repo.git.rev("<x>^{commit}")` (no process for a
  full id), and in `publish`, `git remote get-url` → `self.repo.has_remote()` (no process; `open` already sets
  `repo.remote`): 3 processes less per `ready` and per `merged`, 18 in the row, ~18 ms at this machine's ~1 ms per
  git process.
- `crates/cm-train/src/spruce.rs` (`merge_message`, `record_one`), `crates/cm-train/src/spruce_retry.rs`
  (`record_landings`) and `crates/cm-api/src/spruce_life.rs` (`open`, `entered`, `run_started`): nothing but the
  version. Their `Spruce::open` now starts no git process (was 2: `rev-parse`, `config -l`), `branch_ready` and
  `branch_merged` none with no remote (were 6 each: `remote get-url` x3, `merge-base`, `update-ref` x2), the merge
  driver 1 (`git merge-file`) on a structural merge and none on a repeat (was 3: `--exec-path`, `rev-parse`,
  `merge-file`). Together: the row's spruce overhead from ~135 ms to ~19 ms on this machine.

## 0.4.1

**A session's history with its changed paths, without git on a repeat: `journal_history`.** New public module
`spruce_vcs_core::journal_history`: `Reader::open(clone, git_env)` finds the git dir and the common dir from the
files (`.git`, a gitfile's `gitdir:`, `commondir`), with no `Repo::open`, no git process and no git config read;
`Reader::sessions(prefix)` lists sessions (e.g. `<ticket>-run-`) from the loose refs and `packed-refs` under
`refs/spruce/journal/` and `refs/spruce/journal-meta/`; `Reader::steps(session)` gives `HistorySteps`
(`Arc<Vec<HistoryStep>>`, each `{ commit, event, paths }`): the full journal or the metadata copy by the rule of
`journal::events`, and per step the paths its snapshot changed against the previous snapshot of the session, else
against `<snap>^` (the rule of `journal::step_diff`; `--no-renames`, so a rename gives both paths and `diff.renames`
does not matter; none for a step without a snapshot, the repository's first snapshot or a snapshot this clone lacks).
All the paths of one call come from one `git diff-tree --stdin`; tips and events are read from the ref files and loose
objects (git when the files cannot tell: packed objects, reftable, SHA-256, `GIT_DIR` in the environment). Results
are kept in process memory by the journal tip's event blob (cleared past 512 journals): a repeat starts no git
process, a grown journal diffs only its new steps, a rewritten one is read again. Measured by
`tests/journal_history_cost.rs` (Linux, git 2.53, debug build): a first read of 150 steps starts 1 git process
(`diff-tree`; 10 steps the same), a repeat with two Runs and a metadata copy 0, one new step 1; the median of 20
repeat calls (open, list, read 153 steps) is 0.13 ms. Nothing else changed: the journal format, `Repo::journal`,
`journal_diff`, `step_diff`, the CLI and the Python bindings are as before; no field of `Options`, `Identity` or
`Adopt` changed.

What CM changes in `crates/cm-api/src/history_spruce.rs` (with the version bump): keep one
`journal_history::Reader::open(clone, vec![])` per call instead of `Spruce::open` (no `rev-parse`, no `config -l`);
`ticket_sessions` becomes `reader.sessions("<ticket>-run-")` (then `run_of`) instead of `for-each-ref`, and also
sees Runs that only have a metadata copy; `rows` / `session_groups` take the events and the paths from
`reader.steps(&session)` (`step.event`, `step.paths`) instead of `s.journal(&session)` and one
`changed()` (`git diff --name-only`) per step. The paths are unquoted (`-z`), where `git diff --name-only` quoted
names with unusual characters.

**Journal steps start fewer git processes.** A step (`Repo::journal_record`, `journal::append_from`) reads the
journal tip, its `event.json`, HEAD and HEAD's tree from the ref files and loose objects instead of `git cat-file`
(git is still asked when the files cannot tell: reftable, packed objects, replace refs), and keeps the tracked
`snapshot_ignore` folders it got from `git ls-files` in `<git dir>/spruce/untracked-caches.json` until the index
changes (and HEAD's tree, when its commit is packed as in a fresh clone, in `<git dir>/spruce/head-tree`). A step with a snapshot now runs `add`, `write-tree` and `update-ref` (a sparse worktree also `config`), one
without runs `update-ref` alone: before, 5 and 2. Events, snapshots and the journal ref are the same as before. The
public API does not change (added only: `journal::force_git_reads`, hidden, for tests and benchmarks); CM only needs
to bump the version. `cargo run --release -p spruce-vcs-core --example journal_bench -- <repo>` measures a turn.

**The merge train's calls talk to the remote less and start fewer git processes.** `branch_ready`, `branch_merged`
and every other metadata change (`meta::mutate`) fetch once, and only what the change needs: the branch's metadata
ref, the branch and, with main on the remote, main (pattern refspecs `<name>*`, so a ref the remote lacks is pruned
as before, not an error), with no other branches, marks, locks or journals; `Repo::fetch` still fetches everything.
`branch_merged` no longer fetches before the change: its "commit is on main" check (`not_on_main`) runs after the
change's own fetch. The metadata, the lock table and the operation log's tip are read from the ref files and loose
objects (one `git cat-file` when the files cannot tell); `branch_adopt`, `branch_ready` and `branch_merged` no longer
list `refs/heads/*` before and after for the operation log (they move refs only through `push` / `update_local`, which
note each change); the local copies of pushed refs are updated in one `update-ref --stdin`; `spruce merge-driver code`
reads `.spruce/config.toml` after one `git rev-parse` instead of opening the repository; `verify` reads main once.
Compare-and-swap pushes, the three tries on `remote_moved`, the lock check of `branch_ready`, errors and JSON are as
before.

`cargo run --release -p spruce-vcs-core --example train_bench [-- --runs N] [--verbose]` times the train's chain
(`branch_adopt` x3, `branch_ready` x3, a Batch through `git merge-tree` with the merge driver, `Repo::update_local`
of main, `branch_merged` x3, `verify`) and counts the git processes, fetches and pushes of each step. On a Linux
machine (git 2.53, local bare remote, 30 runs) the chain's median went from 517 ms (main before
`slotrepeat#01`/`jturn#01`; 397 ms after them) to 225 ms; `branch_ready` and `branch_merged` start 5 git processes
each (were 37 and 32). CM must change nothing but the version: no public item, field or signature changed.

**Fewer git processes on the slot-repeat path.** The sequence CM runs when it reuses a slot and writes the branch
record (cm-git `write_adopt`: `Repo::open` with `Main::Local` and an `Identity`, `meta::read`, `local_head` twice,
`Git::rev` of the base, `meta::write`, `Repo::update_local`, `prepare::detect`) starts 3 git processes instead of 11
(`rev-parse` and `config` in `Repo::open`, `update-ref`). On a Linux machine (Ryzen 9 7950X3D, git 2.53) the
`slot_repeat` example went from a median of 13.9 ms (p95 15.9 ms) to 4.0 ms (p95 4.4 ms).

- `meta::write` / `write_with` write the blobs, the tree and the commit straight into the object store when the
  repository is SHA-1 with no `GIT_OBJECT_DIRECTORY` / `GIT_INDEX_FILE` override, the author and committer are in the
  environment (an `Identity` sets them) with no `GIT_*_DATE`, and the repository's config has no `commit.gpgsign`,
  `user.signingkey` or `i18n.commitEncoding`; otherwise through git as before. The commit is the one `git
  commit-tree` gives (same author, committer, time zone and message); the record format is unchanged.
- `Git::rev` reads a full ref name under `refs/heads/`, `refs/remotes/` or `refs/spruce/` from the loose ref file,
  then `packed-refs` (symbolic refs followed), and a full commit id from the object store, with no process; a ref in
  neither file does not exist. Anything else (`HEAD`, short names, `x^`, other types), reftable repositories,
  `GIT_NAMESPACE` and SHA-256 go to `git rev-parse` as before.
- `Repo::open` reads the git config at most once, with `git config -l -z` (was one `git config --get` per key); `meta::write`
  sees the signing settings of that read, so a `Repo` kept open does not notice a later change of them.

CM must change nothing but the version: no public item, field or signature changed.

Tip for CM: what is left on its side of the slot repeat is its own. `Spruce::publish` starts `git remote get-url`,
`git rev-parse` and `git push` (three processes of a plain `Git`: `repo.git.rev` of the meta ref, now read from
files, saves the second; the remote's URL could be read once at open), and `write_adopt` calls `local_head` twice
(now free here, but one call is enough).

## 0.4.0

**Journal steps from a ready tree.** `Step` has a new field `tree: Option<String>`: a tree id, a commit id or a ref
(anything `<name>^{tree}` resolves), snapshotted as the step instead of a worktree, so a program can record history
it already has in git (`"tree"` in the JSON of `spruce journal record STEP|-`, `tree=` in Python's
`journal_record`). The worktree and its HEAD are not read; the step's branch is only `Step.branch` (else `null`); a
commit's snapshot has the commit's first parent as its parent, a bare tree's has none. `tree` with `worktree` or
with `exclude` is a usage error (`tree_and_worktree`, `tree_and_exclude`); a name that is no tree is
`unknown_tree` (exit 2, `ErrorKind::NotFound("tree")`). In the library, `journal::append_from` takes a
`journal::SnapshotSource` (`Dir` or `Tree`); `journal::append` is unchanged. CM builds `Step` with
`..Default::default()`, so CM needs no change.

**Merge drivers in bare repositories and under `git merge-tree`.** `spruce merge-driver install` in a bare
repository writes only the git config (no `.gitattributes`, as with `--no-attributes`) instead of failing with
`not_a_repo`. `spruce merge-driver lock` and `code` work when git runs them from `git merge-tree --write-tree` in a
bare repository (attributes from `--attr-source` or `attr.tree`, lock sides from `SPRUCE_MERGE_OURS`/`THEIRS`): they
use the git dir alone, and the lock driver's inner merge-tree sees the same attributes. README: "Merging through `git
merge-tree`".

- Library, added only: `lockmerge::configure_git_dir(git_dir, exe)` writes the four driver keys for a git dir, bare or
  not (`configure(repo, exe)` now calls it); `lockmerge::merge_at(git_dir, ...)`, `merge` for a git dir. CM may adopt
  `configure_git_dir` for its bare copies; nothing CM uses changed.
- JSON: `merge-driver install` gains `bare` (`true` in a bare repository, else `false`).

**Fixes.** Two `spruce mark create` of the same name from two clones in the same second no longer both succeed: they
built the same commit, which git pushes as "up to date" without checking the lease that the ref must not exist; such
a create is now `remote_moved`, and the retry reports `mark_exists`. Parallel fetches in one clone retry when newer
git reports a ref another fetch moved as "incorrect old value provided" (before: `mark log` and others failed).
The lock driver in a repository with a work tree opens it again, as before the bare-repository change, so its inner
merge-tree reads the work tree's `.gitattributes`: when both branches add a dependency to `Cargo.toml` (or
`package.json`, `pyproject.toml`), `git merge`, `spruce merge` and `spruce pull` regenerate the lock instead of
leaving it conflicted with "Cargo.toml conflicts". Only a bare repository, or one without a work tree, uses the git
dir alone.

**Concurrent mark writes.** `spruce mark create/move/rollback/pause/resume/log/delete` retry a lost compare-and-swap
for up to 30 s (pauses from 25 ms doubling to 1 s, randomized), then return `busy` (exit 3, data `mark` and
`elapsed_ms`) instead of `remote_moved` (exit 5) after eight attempts. A fetch that collides with another fetch in
the same clone (`incorrect old value provided`, a held ref lock) is retried for up to 10 s instead of failing with
`git` (exit 1); this was what made concurrent `mark log` from one clone fail. After a successful push, a failed
update of the local copy of a ref no longer fails the command (the next fetch fixes it). `mark create` no longer
succeeds when the remote already has a byte-identical mark (two creates of one name by one identity in the same
second both used to win): it is a lost race, and the retry then reports `mark_exists`. CM needs no change.

## 0.3.0

**Accepted exceptions in `spruce verify`.** `.spruce/verify.toml` on main lists commits whose violations were
reviewed and accepted (`[[accept]]` with the full `commit`, a `reason`, optionally `kinds`): a commit landed around
spruce no longer fails verify forever. Accepted violations are reported (`ok~` and the reason; `accepted` on the
landing and on each violation in `--json`, a top-level `accepted` count) but not counted. Entries that accept
nothing are `warnings` (`accept_not_checked`, `accept_nothing`, `accept_unused_kind`); a malformed file is
`bad_verify_toml` (exit 2). `ci/verify.sh` leaves accepted violations out of the job summary's table. This
repository accepts the four commits CM landed in jj mode without trailers.

**Sparse worktrees.** `spruce clone URL --path DIR...` makes a partial clone (`--filter=blob:none`) with a cone-mode
sparse checkout of those directories. `spruce sparse [list] | set DIR... | add DIR... | disable` changes the current
worktree's paths (`set` refuses with exit 4, `dirty_outside`, when uncommitted changes would be left outside them).
New worktrees (`start --worktree`, `worktree add`, `agent run`) inherit the sparse paths of the worktree they are
made from; `--path DIR...` sets them, `--full` checks out everything. `status` shows them (`sparse` in `--json`).
The rest works on the full tree in a sparse worktree: checkpoints (and `resolve`, `pull`, `conflict take`) run `git
add --sparse`, so a file written outside the cone no longer makes `spruce commit` fail and is committed; journal
snapshots start from the worktree's own index, so files outside the cone are recorded unchanged instead of deleted
(before, `restore --step` and `undo` in such a worktree would have deleted them); `undo` takes the index's version of
a file outside the cone and builds its working-tree snapshot the way the journal does; `why FILE:LINE` on a file
that is not on disk reads the committed version. No `--shallow`: spruce needs
the history (`why`, `verify`, merges, `revert`). Library: `spruce_vcs_core::sparse`, `setup::clone_paths`,
`branch::start_with`.

**`spruce verify` in CI.** A GitHub Action in this repository (`uses: bobuk/spruce-vcs@<ref>`, inputs `version`
and `working-directory`): it installs a spruce release (checked against its `.sha256`), fetches what CI checkouts
leave out (the full history, `refs/spruce/branches/*`, `refs/spruce/marks/*`, `refs/marks/*`), runs `spruce verify
--json`, prints the report, writes a job summary with a table of violations and fails on them. The work is done by
`ci/install.sh` and `ci/verify.sh`, plain POSIX shell usable in any CI; `docs/ci.md` has the workflow and a GitLab CI
job doing the same.

**Protecting main.** A README section on level 0 in practice: a GitHub ruleset or GitLab protected branch so only
people update `main`, agents on a deploy key or token that cannot, `spruce verify` in CI, `.spruce/people.toml`; and
what it means that neither hosting can protect `refs/spruce/*` or `refs/marks/*`. A validating server mode is not
planned for now.

**`spruce ls` and `spruce cat`: reading files without a clone.** `spruce ls [--remote URL|NAME] [-r] [REV] [PATH]`
lists a directory at a revision (mode, type, size, path); `spruce cat [--remote URL|NAME] REV:PATH` prints a file's
bytes (binary-safe; `--json`: the text, or base64). REV is `main`, a task branch, a mark (`marks/prod`), a tag or a
commit. Without `--remote` they read this repository; with it any git URL, local path or remote name, also outside
any repository, through a cache of bare partial clones (`--filter=blob:none`, one per URL, under the platform's
cache directory or `$SPRUCE_CACHE_DIR`): only the needed ref is fetched, files come on demand, concurrent calls take
a lock. Unknown ref or path exit 2, network exit 6. Library: `spruce_vcs_core::remote_read`.

**`spruce branch wait`.** `branch wait [NAME] [--for EVENTS] [--timeout S] [--from STATE]` blocks until something
happens to a task branch: `merged`, `closed`, `review` (the default), `ready`, `pushed`, `main`. It polls with one
`git ls-remote` per interval and fetches only when the branch, its metadata or main changed; `--json` prints the
event, the new state and what to run next (`spruce review`, `spruce pull`, the next wait). `--from` takes the `state`
of an earlier wait so that nothing in between is missed; exit 3 on timeout. Library: `spruce_vcs_core::branch_wait`
(`mark watch` now shares its polling loop, `util::poll`).

**Branch names with `/`.** `feature/x`, `cm/<ticket>`: every command that takes a new branch name accepts them
(`start --name`, `worktree add`, `split --name`, `revert --name`, `branch adopt` and `Repo::branch_adopt`, stacks),
and the rest of the cycle works on them (commit, push, finish, merge, close, reopen, switch, `why`, op log). A
worktree directory gets `~` for `/` (`app-cm~t1`), so `cm/t1` and `cm-t1` never share one. The viewer's
`/branch/<name>` takes the rest of the path (links encode `/` as `%2F`). git cannot keep `cm` next to `cm/x`: such a
name is refused with `name_clash` (exit 2, `clashes_with` in `--json`), merged and closed branches included; a name
made from a summary gets a suffix instead. Names starting with `<remote>/` or `refs/` are refused (`bad_name`).

**`spruce mark follow` and `spruce mark watch`.** `mark follow NAME --check CMD --run CMD` moves a mark along `main`
by itself: it fetches, checks the head of `main` (`check: pass|fail <sha>` in the mark's history; a failed commit is
not checked again until `main` moves), moves the mark and deploys; a failed deploy pauses the mark and rolls it back.
A mark with `paths` moves without running anything when `main` did not touch them. The commands get `SPRUCE_MARK`,
`SPRUCE_COMMIT`, `SPRUCE_PREVIOUS`, `SPRUCE_MARK_PATHS`, `SPRUCE_EVENT`, run in the root of the working tree, and
`::step NAME` lines in their output become log entries of the mark. `--once` runs one iteration for cron and tests
(exit 0 moved or nothing to do, 1 check failed, 5 paused or deploy failed); `--json` prints one line per event.
`mark watch NAME [--timeout S] [--from COMMIT]` blocks until the mark moves or is paused (exit 3 on timeout), for
agents waiting on a deploy. Library: `spruce_vcs_core::mark_follow`.

**Deploy marks.** `spruce mark create|move|rollback|pause|resume|log|show|list|delete`: a mark is a named pointer to
a commit on `main` (`prod`, `staging`) that moves only forward; going back is an explicit `rollback`, `pause` keeps it
from moving, `log` records what was done with it at its commit. Its history is `refs/spruce/marks/<name>` (one commit
per event, `mark.toml`, the target as second parent), pushed together with `refs/marks/<name>` (so
`git checkout marks/prod` works) in one compare-and-swap push, retried when another clone changed it. Works with a
local `main`, with and without a remote. Every change is in the operation log (`spruce op undo` puts both refs back).
Library: `Repo::mark_*` and `spruce_vcs_core::marks`.

**Marks in the viewer.** `spruce serve` has `/marks` (every mark: its target linked to the commit, how far behind
`main`, paused and why; linked from History) and `/mark/<name>` (the state and every event: time, who, event, target,
log entries included). Commits a mark points to carry a badge on the history graph, the overview's activity and the
commit page. Read-only: nothing moves a mark from the web.

**Marks from Python.** `Repo.mark_list`, `mark_show`, `mark_create`, `mark_move`, `mark_rollback`, `mark_pause`,
`mark_resume`, `mark_log`, `mark_delete`: the arguments of `spruce mark ...`, the same `--json` documents, errors as
`SpruceError`; every change is recorded in the operation log (`op_undo` brings a deleted mark back).

**`spruce verify` checks marks.** A `move` that does not go forward, a `rollback` that does not go back, a target
changed by another event, `refs/marks/<m>` moved with plain git or without metadata, a target that is not on `main`:
each is a violation (exit 1), listed under `marks` in the JSON.

**Compare-and-swap pushes really are.** Every metadata, lock-table and mark update is pushed with a lease on the old
value; the refspecs carried a `+` as well, and with it two pushes racing from different clones could both succeed, the
later one silently dropping the earlier one's change (measured with git 2.50). The `+` is gone (a matching lease alone
allows the update), and a push that loses the race inside the remote (`cannot lock ref`) is retried like a stale
lease instead of failing as `remote_rejected`.

## 0.2.0

**Python bindings on PyPI.** `pip install spruce-vcs`: abi3 wheels (Python 3.9+) for manylinux x86_64/aarch64 and
macOS arm64/x86_64, built and published by the release workflow, and attached to the GitHub release.

**The task workflow from Python.** `spruce.init` and `Repo.start`, `commit`, `push`, `pull` (with `continue_` /
`abort`), `resolve`, `status`, `desc`, `ready`, `finish`, `merge`, `close`, `reopen`, `switch` and `restore`. They
return the same documents as `--json` and are recorded in the operation log, so `spruce op undo` works on them.
`Repo(..., agent=)` names the agent in the journal steps they record.

**Kept journal sessions.** `spruce journal record --keep` (`journal_record(keep=True)`) marks a session that
`journal prune` must never remove; `journal`, `sessions` and `serve` show the mark.

**Restore a step for some paths.** `spruce restore --step N -- PATH…` (`restore_step(session, step, paths=)`) puts
back only the named paths as they were at step N, exactly (files under them that the step did not have are removed),
and records an undo step like a full restore. `--source` with `--step` is now a usage error.

## 0.1.0

The first public release.

**Tasks as branches.** `spruce start` / `checkpoint` / `finish` / `merge`: a branch per task, checkpoints without
messages, a description written once, a human squash-merge into `main` (one commit per task, the description is its
message). Stacked tasks (`start --on`, restack after the parent lands), task revisions and interdiff, splitting a task
in two by paths, starting a task from a journal step, an operation log with undo, file locks for unmergeable files.

**The agent journal.** Hooks for Claude Code, Codex CLI, Gemini CLI and Cursor record every prompt, tool call, reply
and a snapshot of the working tree into `refs/spruce/journal/*`. `spruce journal`, `search`, `why FILE:LINE` (which
task, step and prompt wrote a line), `restore --step`, undo of a single step, tokens and estimated cost per task and
session, redaction of secrets, pruning and metadata-only push.

**Parallel agents.** `spruce agent run` gives each task its own worktree, with build caches cloned copy-on-write and
dependencies prepared per language; detached agents.

**Fewer conflicts between agents.**
- A structural merge driver for JavaScript/JSX, TypeScript/TSX, Python, Rust, Go, Lua, Ruby, JSON and TOML: merged
  declaration by declaration; order-free lists element by element; a declaration's signature and body separately;
  changes follow a declaration renamed or moved on the other side; markers name the declaration and carry the base;
  results that do not parse or keep a line a wrong number of times are refused.
- Lock files merged by regenerating them (`spruce merge-driver lock`).
- An agent is warned as soon as its edit would conflict with another open task, and `main` is pulled into its task
  at the end of each turn when that merges cleanly.
- Conflicts as state: a conflicted pull is a checkpoint, resolved later; `spruce conflict explain` shows both sides
  with their task, description and the prompt that wrote them.

**Viewer.** `spruce serve`: branches, diffs, descriptions, the journal and worktrees, review with actions, search,
light and dark themes, a read-only mode.

**For programs.** `--json` on every command with fixed exit codes and `recommended_next_commands`; the `spruce-vcs-core`
library (Rust) and Python bindings; adopting branches and recording landings made by other programs; `spruce verify`
and `spruce log`.

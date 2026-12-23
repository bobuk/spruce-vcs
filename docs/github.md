# GitHub

spruce needs no GitHub: any git server will do. With GitHub it can also open and follow pull requests, and it asks
GitHub one question of its own: who can read the repository.

- **What GitHub gets**, when, and how to restrict it: [GitHub data](privacy.md#github-data).
- **Is the repository private?** Before records or journals go to github.com spruce asks your `gh` for that repository. Only a
  private one gets full journals and records by default: [Public repositories](privacy.md#public-repositories).
- **Journals in a private repository of their own**: [Where journals are kept](privacy.md#where-journals-are-kept).
- **Protecting `main` with a ruleset**: [Protecting main](teamwork.md#protecting-main).
- **A pull request merged on GitHub's site** is signed by GitHub, not by who pressed the button. `spruce verify` tells the two
  apart once `.spruce/people.toml` names GitHub's key: [Signed landings](teamwork.md#signed-landings).
- **`spruce verify` and required checks in Actions**: [spruce in CI](ci.md).

## GitHub pull requests

Through your `gh` login (spruce stores no token); nothing else in spruce needs GitHub.

| Command | What it does |
|---|---|
| `spruce pr adopt N [--remote R] [--name NAME]` | PR N becomes task `pr-N` (its head fetched, adopted and published like `branch adopt`), its discussion synced. |
| `spruce pr open [TASK] [--remote R] [--title T] [--body B \| --body-file F] [--draft] [--base B]` | Push the task to remote R (default origin), or, when you cannot push there, to your fork (`gh repo fork` once; pushed by URL in the remote's scheme, no remote added; an existing `fork` remote is used), and open a PR; title and body default to the description, the body ends with `made with spruce`. Only code is pushed, never the journal. Later `spruce push` keeps the PR's branch up to date. When the task's remote refuses records, the PR is recorded locally. |
| `spruce pr sync [TASK]` | For a task that has landed, first finish with its PR ([below](#after-the-landing)). Keep the PR's discussion in the task's records (`pr.toml` next to `review.toml`, pushed with them): body, comments, reviews, line comments, labels/assignments/review requests, CI checks, commit authors, and attachments (images and files from the texts, up to 10 MiB each and 50 MiB per task; others kept as links). Only what is new. Text is redacted. A GitHub review that requests changes (or approves) is a spruce review comment by `github:@login`. [Threads on lines](teamwork.md#threads-on-lines) go both ways, as told after this table. |
| `spruce pr show [TASK\|COMMIT] [--files DIR]` | The discussion in order, with comment ids and attachments; `--files` writes the attachments into DIR. |
| `spruce pr reply [TASK] [--to ID] --body TEXT` | Comment on the PR, or reply to comment ID (in its thread for a line comment); then sync. |
| `spruce pr attach COMMIT N\|URL` | Keep a PR's discussion for a commit landed before or outside `spruce pr` (in the task that landed it, else a new merged task `pr-N`). |
| `spruce pr list` | Open tasks with a PR and its state as last synced. |

**Threads on lines and the PR.** `spruce pr sync` (and `pr reply`, which syncs) brings threads of the PR into the task's
review, with their lines, side, replies, authors (`github:@login`) and resolution, and then sends the task's own: threads,
replies, and what was resolved or reopened, through your `gh`. This is the only thing of a review that is ever sent; general
comments, verdicts and everything of a task without a PR stay in spruce. A sent message names its author and says whether it
requests a fix, is redacted like the journal, and ends with an invisible mark (`<!-- spruce:<id> -->`). By that mark a sync
finds a message whose answer from GitHub got lost, instead of sending it twice. Who comments on GitHub cannot request a
fix there: a GitHub review that requests changes blocks as before. GitHub takes only lines that its diff shows: a thread it
refuses stays in spruce with the reason (`not sent` in the output, `unsent` in the JSON) and is tried again when the PR's head
changes; after other errors, at the next sync.

`spruce merge` of a task with a PR syncs it once more (not offline; a GitHub that cannot be reached does not stop
the landing; `merge --stack` does not sync: run `spruce pr sync` first) and adds `PR: owner/name#N` and one
`Co-authored-by` for each author of the PR's commits and for who opened the PR, everybody once and never the one who lands
it. A hidden email becomes GitHub's `<id>+<login>@users.noreply.github.com`; what the last sync knew is enough when GitHub
does not answer. `spruce why`, `log` and `search --type pr` show PRs too. `SPRUCE_GH` names another `gh` program.

### After the landing

A squash commit is no commit of the PR, so GitHub leaves the PR open. Once the landing is on the remote's `main`, `spruce
merge` (also `--stack`, `--agent` and the viewer's button) comments on the PR and closes it, through your `gh`:

```text
Landed in `main` as [1a2b3c4d5e](https://github.com/owner/name/commit/1a2b3c4d5e...).
```

- **Only the PR that was landed.** It must still be open, for the branch the task landed on, from the same source branch, at
  the head that landed. A PR with new commits or another target stays as it is, and a warning says why. One that is closed or
  merged already gets no comment.
- **GitHub did not answer?** The landing stands. The warning ends with the command that tries again, for example
  `spruce pr sync pr-7`; the next `spruce merge` in this clone, of any task, tries too. What is due is kept in this clone
  (`<git common dir>/spruce/pr-close/`), so a crash loses nothing, and a comment whose answer got lost is found again by the
  invisible mark in its last line: there is one comment, however often it is tried.
- **The landing is undone.** Landing a `spruce revert` of the task, or `spruce op undo` of the landing, corrects spruce's
  comment, "..., and reverted by [...]: these changes are no longer in `main`", and nothing waiting is closed any more. A
  revert that has not landed changes nothing. spruce does not open a closed PR again and edits no other comment. When the task
  lands again, that landing gets its own comment. Reverted from another clone: the clone that landed it corrects the comment
  at its next `spruce merge` or `spruce pr sync TASK`.
- **The source branch stays.** With `delete_branch_after_merge = true` spruce deletes it after the PR is closed, only in the
  repository of the PR (never in a fork) and only while it is at the head that landed; the branch of an open task stays too.
- **Settings**: `pr.close_after_merge` (default `true`) and `pr.delete_branch_after_merge` (default `false`), see
  [Configuration](configuration.md). With `close_after_merge = false` nothing is said or closed, also not what still waits; a
  comment that is there is corrected all the same when its landing is reverted.
- **Not by spruce**: a landing in a local `main`, a `--dry-run`, one that was refused, and one that another program made or
  recorded (`spruce branch merged`, the library without `MergeOpts.gh`, CM). Whoever made it closes the PR; a later
  `spruce pr sync` or `spruce merge` does not.

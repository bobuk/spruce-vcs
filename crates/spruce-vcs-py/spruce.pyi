"""Python bindings for spruce: task branches, the agent journal and history in plain git refs."""

from os import PathLike
from typing import Any, Literal, Optional, Sequence, Union

__version__: str

_Path = Union[str, PathLike[str]]
JSON = dict[str, Any]

class SpruceError(Exception):
    """A spruce operation failed."""

    kind: str
    """general | git | usage | not_found | locked | dirty | conflict | ref_moved | network | auth | uncertified | integrity |
    merge_policy (`data["blockers"]`: what is in the way of the landing)"""
    code: int
    """The CLI exit code of this kind (1-9)."""
    slug: str
    """Stable short name, e.g. "unknown_branch", "no_session", "dirty"."""
    message: str
    next: list[str]
    """Suggested next commands."""
    data: Any

def init(
    path: _Path,
    remote: Optional[str] = None,
    create_remote: Optional[_Path] = None,
    local_main: bool = False,
    name: Optional[str] = None,
    email: Optional[str] = None,
    signing_key: Optional[str] = None,
    safe: bool = False,
) -> JSON:
    """Set up spruce in `path`, like `spruce init`; `local_main`: no remote needed; `safe`: in safe mode (it refuses
    secrets, unknown binary files and oversized files before anything is written). Returns its `--json` document.
    The lock-file merge driver is not configured (it runs the CLI): `spruce merge-driver install`."""

class Repo:
    """A spruce repository: any directory inside one of its worktrees."""

    def __init__(
        self,
        path: _Path,
        name: Optional[str] = None,
        email: Optional[str] = None,
        signing_key: Optional[str] = None,
        journal_push: Optional[Literal["none", "metadata", "all"]] = None,
        agent: Optional[str] = None,
        safe: bool = False,
    ) -> None:
        """`safe`: safe mode, also when the config does not ask for it; `False` does not turn it off. A refusal is a
        `SpruceError` with the slug `safe_blocked` or `safe_not_inspected` and `data["safe"]`: `status`, `findings`
        (`path` or `record`, `line`, `rule`, `revision`, `source`, `remediation`) and `failures`. `source`: the journal
        source that has it, when it is not in the project's git database."""
    @property
    def root(self) -> str: ...
    @property
    def main(self) -> str: ...
    @property
    def safe(self) -> bool:
        """Safe mode is on: by `safe=True`, by the config or by `SPRUCE_SAFE`."""
    def safe_check(self, history: bool = False) -> JSON:
        """Look for what safe mode forbids, like `spruce safe check [--history]`: in the worktree, or in everything the
        refs and the journals of this clone hold. Works with safe mode off and changes nothing. Returns `status` ("clean" | "findings" | "inspection_failed"), `findings`, `failures`, `history`,
        `refs`, `bytes_inspected`, `contents_inspected`, `checks_reused`; it does not raise for findings."""
    def branches(self) -> list[JSON]: ...
    def branch(self, name: str) -> JSON: ...
    def branch_ready(self, name: str, head: Optional[str] = None, description: Optional[str] = None) -> JSON: ...
    def branch_merged(self, name: str, merged_as: str, merged_by: Optional[str] = None) -> JSON: ...
    def branch_adopt(
        self,
        name: str,
        description: str,
        base: Optional[str] = None,
        external_id: Optional[str] = None,
        push: bool = False,
        parent: Optional[str] = None,
    ) -> JSON: ...
    def journal_sources(self) -> list[JSON]:
        """The places journals are kept (`journal.mode`): `id` (`normal`, `local`, `remote-<hash>`), `mode`, `active`,
        `destination`, `sessions`, `pending`, `sync_error`. New sessions go to the active one; the others are read."""
    def journal_source(self, session: str) -> str:
        """The id of the source a session is in. `ambiguous_session` when several have it."""
    def journal_sessions(self, source: Optional[str] = None) -> list[str]:
        """Sessions, newest first. One that several sources have is `<source>:<session>`: every method that takes a
        session takes that form. With `source`, that source's, each in that form."""
    def journal(self, session: str, source: Optional[str] = None) -> list[JSON]: ...
    def journal_record(
        self,
        session: str,
        kind: str,
        summary: str,
        data: Optional[JSON] = None,
        agent: Optional[str] = None,
        worktree: Optional[_Path] = None,
        exclude: Optional[Sequence[str]] = None,
        branch: Optional[str] = None,
        time: Optional[str] = None,
        keep: bool = False,
        tree: Optional[str] = None,
    ) -> JSON:
        """Append a step in the active source. Errors: `session_source` (the session began in another source: start a
        new one), `journal_mode`, `journal_remote`, `journal_remote_is_project`, `journal_remote_substituted` (the
        configuration is not valid; nothing is written)."""
    def journal_diff(self, session: str, step: int, source: Optional[str] = None) -> JSON:
        """`from`, `to`, `diff` and `source`; `missing_snapshot` when the snapshot is not here."""
    def restore_step(
        self, session: str, step: int, paths: Optional[Sequence[str]] = None, source: Optional[str] = None
    ) -> JSON:
        """`session`, `source`, `step`, `snapshot`, `paths`, and `undo_step` of `undo_session`: the tree as it was. That
        is a new session when `session` is not in the active source."""
    def why(self, path: str, line: int, rev: Optional[str] = None) -> JSON: ...
    def log(self, limit: Optional[int] = None) -> list[JSON]: ...
    def verify(self) -> JSON: ...
    def locks(self) -> list[JSON]: ...
    def branch_split(self, name: str, paths: list[str], summary: str, new: Optional[str] = None) -> JSON: ...
    def branch_revisions(self, name: str) -> list[JSON]: ...
    def branch_interdiff(self, name: str, from_: Optional[str] = None, to: Optional[str] = None) -> JSON: ...
    def op_log(self, limit: Optional[int] = None) -> list[JSON]: ...
    def op_undo(self, n: Optional[int] = None, force: bool = False) -> JSON: ...
    def prepare_worktree(self, path: _Path, rules: Optional[Sequence[str]] = None) -> JSON: ...
    def journal_push(self) -> JSON:
        """`pushed`, `mode` (the policy), `source`, and `error` when it failed. With `journal.mode = "local"` nothing is
        ever sent, with `"remote"` only to the journal repository, whatever `journal_push` says. A refusal of safe mode
        is raised."""
    def take_publication_notices(self) -> list[str]:
        """One line for each push since the last call to a remote that is public, or whose visibility is unknown: who
        can read it and what goes there."""
    def take_journal_warnings(self) -> list[str]:
        """Exchanges with the journal repository that failed since the last call."""

    # Commands: what the CLI does. Each returns the command's `--json` document (`ok`, its fields,
    # `recommended_next_commands`) and is recorded in the operation log like the CLI's.
    def start(
        self,
        summary: str = "",
        name: Optional[str] = None,
        on: Optional[str] = None,
        from_step: Optional[int] = None,
        session: Optional[str] = None,
        worktree: bool = False,
        dir: Optional[_Path] = None,
        journal_source: Optional[str] = None,
    ) -> JSON: ...
    def commit(self, paths: Optional[Sequence[str]] = None, push: bool = False, no_verify: bool = False) -> JSON: ...
    def push(self, force: bool = False, dry_run: bool = False) -> JSON: ...
    def pull(self, continue_: bool = False, abort: bool = False) -> JSON: ...
    def resolve(self, paths: Optional[Sequence[str]] = None) -> JSON: ...
    def status(self) -> JSON: ...
    def desc(self, text: Optional[str] = None, append: bool = False) -> JSON: ...
    def ready(self, off: bool = False) -> JSON: ...
    def finish(self, description: Optional[str] = None, dry_run: bool = False) -> JSON: ...
    def merge(
        self,
        branch: Optional[str] = None,
        dry_run: bool = False,
        offline: bool = False,
        stack: bool = False,
        override_reason: Optional[str] = None,
    ) -> JSON:
        """Land a branch. A `SpruceError` of kind `merge_policy` (code 9) when it is not ready at its head, a change
        request is open there, approvals are missing, or owners of the protected files it changes (`.spruce/owners` on
        main) have not approved them: `data["blockers"]`, each with `kind`, `branch`, `head`, `ready_head`, `approvals`,
        `required_approvals`, `message` and `next`, those about owners with `path_owners` too (also in the result, and
        in `status()`). `override_reason` (one line) lands it anyway, each branch of a `stack` too, but not past path
        owners (`missing_owner_approvals`, `invalid_owner_rules`); `policy_override` (`reason`, `bypassed`) says so in the result and in
        `branch(name)`. `stack` with `dry_run` is a `ValueError`."""
    def record_check(
        self,
        name: str,
        outcome: str,
        task: Optional[str] = None,
        commit: Optional[str] = None,
        completed_at: Optional[str] = None,
        link: Optional[str] = None,
        output: Optional[str] = None,
    ) -> JSON:
        """Record the result of a check (`outcome`: "success" or "failure") of `task` (default: the current one) at
        `commit` (default: HEAD): `check` with `id`, `task`, `commit`, `name`, `outcome`, `time`, `actor`, `link` and
        `shared` (others get it from the remote). Text and link are redacted before they are stored; `output` stays in this
        clone. The last result of a name at a commit counts for `[merge] required_checks`: `merge` refuses with blockers
        of kind `missing_checks` and `failed_checks`, their names in `checks`."""
    def checks(self, task: str) -> list[JSON]:
        """Every recorded result of `task`, oldest first, as this clone knows them."""
    def close(self, names: Optional[Sequence[str]] = None, reason: Optional[str] = None) -> JSON: ...
    def reopen(self, name: str) -> JSON: ...
    def switch(self, name: Optional[str] = None, detach: bool = False) -> JSON: ...
    def restore(
        self,
        paths: Optional[Sequence[str]] = None,
        source: Optional[str] = None,
        step: Optional[int] = None,
        session: Optional[str] = None,
        journal_source: Optional[str] = None,
    ) -> JSON: ...

    # Marks: named deploy pointers to commits on main (`prod`, `staging`), like `spruce mark ...`. Each returns the
    # command's `--json` document; every one but `mark_list` and `mark_show` is recorded in the operation log
    # (`op_undo` puts both refs back). COMMIT arguments are any revision; `main`, `main~2` mean main where it lives.
    # Errors: `unknown_mark` / `unknown_commit` (not_found), `bad_mark_name`, `mark_exists`, `not_on_main` (usage),
    # `not_forward`, `not_backward`, `mark_paused` (conflict).
    def mark_list(self) -> JSON:
        """Every mark: `{"marks": [mark, ...]}`; a mark is `name`, `target`, `title` (of the target), `behind` (commits
        of main after it), `paused`, `paused_reason`, `paths`, `created`, `author`."""
    def mark_show(self, name: str) -> JSON:
        """One mark and its history: `{"mark": mark, "events": [...]}`, newest first; an event is `commit`, `time`,
        `author`, `kind` (create | move | rollback | pause | resume | log), `message`, `target`, `paused`, `text`."""
    def mark_create(self, name: str, at: Optional[str] = None, paths: Optional[Sequence[str]] = None) -> JSON:
        """Create a mark at `at` (default: the head of main), which must be on main. `paths`: what the mark cares
        about. Returns `{"mark": mark}`."""
    def mark_move(self, name: str, commit: Optional[str] = None) -> JSON:
        """Move a mark forward to `commit` (default: the head of main). Its target must be an ancestor of it; the
        same commit is a no-op (`changed: False`); refused while paused. Returns `{"mark", "from", "to",
        "changed"}`."""
    def mark_rollback(self, name: str, commit: str, reason: Optional[str] = None) -> JSON:
        """Move a mark back to `commit`, a strict ancestor of its target (allowed while paused). Returns
        `{"mark", "from", "to", "changed"}`."""
    def mark_pause(self, name: str, reason: Optional[str] = None) -> JSON:
        """Keep a mark from moving forward until it is resumed (a paused mark: `changed: False`)."""
    def mark_resume(self, name: str) -> JSON:
        """Let a paused mark move again (a mark that is not paused: `changed: False`)."""
    def mark_log(self, name: str, text: str) -> JSON:
        """Add an entry to a mark's log at its current target ("deployed to eu-1"). Returns `{"mark", "from", "to",
        "changed", "text"}`."""
    def mark_delete(self, name: str) -> JSON:
        """Delete a mark (both refs). Returns `{"deleted": name, "target": ...}`."""

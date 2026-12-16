Accepted exceptions in `spruce verify`: `.spruce/verify.toml`

**What**

A commit landed around spruce (plain git, or a program that wrote no trailers) after the first spruce landing used
to fail `spruce verify` forever, because history on a shared main is not rewritten. This repository has four such
commits (landed by CM in jj mode), which blocked enabling verify in CI.

- `.spruce/verify.toml`, read from main's tree like `people.toml` (a branch's copy is a proposal):
  `[[accept]]` with `commit` (full id only: 40 or 64 hex; short ids are refused), a required `reason`, and
  optional `kinds` (only these violation kinds; default all of the commit's). Unknown fields, duplicate commits,
  an empty reason or empty `kinds` make it `bad_verify_toml` (exit 2): a typo must not silently widen an entry.
  New module `spruce_vcs_core::accept` (`Accepts`, `Accept`, `PATH`).
- Accepted violations stay listed but are not counted: `Violation.accepted` (bool), `Checked.accepted` (the
  reason, or null), `Report.accepted` (count), `Report.warnings`. `violations` now counts only the unaccepted ones
  (unchanged without the file). Human output: `ok~`, `   ~ kind: ...`, `   ~ accepted in .spruce/verify.toml:
  reason`, summary `no violations (N accepted, M warning(s))`; colours for these lines.
- Stale entries are warnings, not violations: `accept_not_checked` (not a checked commit of main: off main, or
  from before the first spruce landing), `accept_nothing` (the commit has no violations), `accept_unused_kind`.
- `ci/verify.sh`: accepted violations are left out of the job summary's table; the summary mentions how many were
  accepted and lists the warnings.
- This repository: `.spruce/verify.toml` accepts exactly `91c392c`, `86c5db1`, `56d9229`, `7d8de9d` (full ids),
  `kinds = ["no_trailers"]`, reason "landed by CM in jj mode, before spruce mode".
- Docs: README (`spruce verify` row, a section "Accepted exceptions" after people.toml), docs/json.md, CHANGELOG
  (Unreleased), `spruce verify --help`. JSON shape snapshot updated (fields added only).

**Checked**

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: all pass. New: `tests/verify.rs::accepted_exceptions_in_verify_toml` (plain-git commits
  on main accepted; a kinds-limited entry leaving `unknown_lander` counted, exit 1; a stale id, an entry for a clean
  commit and an unused kind as warnings; the branch copy not in force before merge; the human output; a malformed
  file → exit 2), `ci_scripts.rs` extended (accepted → exit 0, summary says so, no table row), unit test of the
  parser, colour tests.
- This repository: `spruce verify` before the change: the four `no_trailers` violations. With `.spruce/verify.toml`
  on top of current origin/main (in a throwaway clone, origin disconnected, nothing pushed): the four are `ok~`, no
  warnings; the only violations were those of the stand-in commit itself (no trailers, unknown lander), which the
  real landing of this task will not have. After merging, `spruce verify` here should be clean.

**Left**

- Mark violations cannot be accepted. Most are the mark's present state (`ref_mismatch`, `ref_missing`,
  `target_off_main`, `no_meta`), fixed by moving the mark with spruce; the event ones (`move_not_forward`,
  `rollback_not_back`, `silent_move`) are permanent, and would need an entry keyed by mark + event commit. Not done;
  marks' violations carry `accepted: false` for a uniform shape.
- No `spruce verify --accept` helper (by design: the file is edited by hand and reviewed).
- Public structs `landing::Checked`, `landing::Violation`, `landing::Report` gained fields; code that builds them
  as struct literals (none known, CM only reads the report) would need the new fields.
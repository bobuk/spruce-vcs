Marks in the viewer: /marks, /mark/<name>, badges on marked commits

**What**
- `spruce serve` gets `/marks`: every mark with its target (linked to `/commit/<sha>`), the target's title, how far
  behind `main` it is (linked to a `/history?n=` long enough to show the target), paths, and a `paused: <reason>`
  pill. Linked from the History page header next to "operations" (the way `/locks` is linked from Branches).
- `/mark/<name>`: the state (target, title, behind, paths, who created it and when), a warning hint with
  `spruce mark resume <name>` when paused, and every event newest first: time, who, the event as a pill (create,
  move, rollback, pause, resume, log), from → to for moves and rollbacks, the reason of a rollback or pause, log
  entries, and the target at that event. An unknown mark is a 404.
- Badges: commits a mark points to carry a flag badge (paused marks in the warning colour, reason in the tooltip) on
  the history graph (also the overview's Activity card, same renderer) and on the commit page, where they link to
  `/mark/<name>`.
- Read-only: no forms, no POST routes; marks still move only with `spruce mark`.
- Code: a new `crates/spruce-vcs-web/src/marks.rs` built on `spruce_vcs_core::marks` (`list`, `read`, `events`,
  `behind`, `title`), nothing re-implemented. `pages.rs` only gains the two routes, the History link, the commit page
  badges, and `pub(super)` on `Page`, `layout`, `card`, `rows_or_empty`; `graph.rs` adds the badges to main rows
  (one `marks::list` per render). CSS for `.mark-badge` and `.mark-text` uses the theme variables, so light and dark
  both work.
- README viewer section (and `/mark/<name>` among the stable links), CHANGELOG under Unreleased.

**Checked**
- New `crates/spruce-vcs/tests/serve_marks.rs` (uses `env.viewer`, not read-only on purpose): empty state; both marks
  listed with linked targets, behind counts, titles and the escaped pause reason; `/mark/prod` has all four events
  with the right pills, the rollback reason, the escaped log entry, newest first, no forms; the paused hint on
  `/mark/staging`; 404 for an unknown mark; badges on `/history`, `/` and the commit pages (only the marks at that
  commit); POSTs to mark addresses are refused and the mark does not move.
- Looked at the generated HTML of both pages by hand on a scratch repository.
- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`: all pass.

**Left**
- No link in the top navigation bar: the brief said "like `/locks`", and locks are linked from a page header, not
  the top bar, so marks are linked from the History header. A top-bar entry is a one-line change if wanted.
- Badges only show on commits inside the graph's window (the last N commits of `main`); the `/marks` page links every
  target directly.
- Not checked in a real browser (no screenshots); styling follows the existing pill/chip look.
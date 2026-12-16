Один заголовок Unreleased в CHANGELOG

After the merges of jturn#01 and slotrepeat#01, CHANGELOG.md on main has two `## Unreleased` headings (line 3 and line 14). Remove the second heading (line 14) and keep both entries (journal steps; slot-repeat path) under the single `## Unreleased` at line 3, with one blank line between them. Change nothing else in the text. Check: `grep -c '^## Unreleased' CHANGELOG.md` prints 1, and the section `## 0.4.0` and the ones below it are unchanged.

A Finding of the review after main of slotrepeat#01.

Severity: low
Place: CHANGELOG.md:14

Merging slotrepeat#01 after jturn#01 left two consecutive `## Unreleased` headings in CHANGELOG.md (lines 3 and 14). Removing the second heading keeps both entries under a single `## Unreleased` section for the next release ticket.
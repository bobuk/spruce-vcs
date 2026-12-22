```toml
key = "lesson-6"
kind = "lesson"
number = 6
state = "active"
version = "v-6bbbfc9fd3e591b4"
seq = 1
author = "foreman"
human = false
adr = false
title = "role: fix"
short = "Commit each working step before you start a long check, a test matrix or a safeguard-removal run. Once the Ticket's check lines are green and the Report is written, do not open a new search for gaps: fix only a proven break of the Spec, commit it, and put other ideas under Left."
cue_role = "fix"
at = 2026-12-22T05:12:16Z
```

Cue: role: fix
Lesson: Commit each working step before you start a long check, a test matrix or a safeguard-removal run. Once the Ticket's check lines are green and the Report is written, do not open a new search for gaps: fix only a proven break of the Spec, commit it, and put other ideas under Left.
Evidence: safe#01 (Ticket 755): Run 1094 reported Done with green checks, then worked about 1.5 hours more and hit the time limit with 16 changed files uncommitted. Run 755 of the same Ticket was also interrupted with its work only in a journal snapshot.


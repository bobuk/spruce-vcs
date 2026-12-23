```toml
key = "lesson-8"
kind = "lesson"
number = 8
state = "replaced"
version = "v-37267947104c5ad1"
seq = 1
author = "analyst"
human = false
adr = false
title = "role: analyst"
short = "Verify that a prerequisite Request has Tickets before using waits_for or wait. Never guess a Ticket name or remove an explicit landing dependency to bypass a refusal."
cue_role = "analyst"
at = 2026-12-23T02:41:54Z
```

Cue: role: analyst
Lesson: Verify that a prerequisite Request has Tickets before using waits_for or wait. Never guess a Ticket name or remove an explicit landing dependency to bypass a refusal.
Evidence: r411 slides requires r410 quickstart to land first. CM rejected waits_for r410 because it has no Tickets and rejected wait quickstart#01 because that Ticket does not exist. The accepted Spec remains unchanged.


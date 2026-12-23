```toml
key = "lesson-9"
kind = "lesson"
number = 9
state = "active"
version = "v-91070e1565445d8a"
seq = 1
author = "foreman"
human = false
adr = false
title = "role: analyst"
short = "`wait` and `waits_for` take only a Request that has Tickets, and an accepted Spec takes no new blocks, so check the other Request with `cm request show <id> --json` while the Draft is open. If it has no Ticket yet, ask the person in the Draft or add a gate check that fails until its change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name or drop a landing dependency to get past a refusal."
cue_role = "analyst"
at = 2026-12-23T13:04:06Z
```

Cue: role: analyst
Lesson: `wait` and `waits_for` take only a Request that has Tickets, and an accepted Spec takes no new blocks, so check the other Request with `cm request show <id> --json` while the Draft is open. If it has no Ticket yet, ask the person in the Draft or add a gate check that fails until its change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name or drop a landing dependency to get past a refusal.
Evidence: release05 (235) plan task: wait on gixignore#01 refused (analyst.wait_unknown) because gixignore (234) was still a Draft; then draft add refused (draft.accepted). Planned with a Cargo.lock gate instead.; r411 slides requires r410 quickstart to land first. CM rejected waits_for r410 because it has no Tickets and rejected wait quickstart#01 because that Ticket does not exist. The accepted Spec remains unchanged.


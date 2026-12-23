```toml
key = "lesson-3"
kind = "lesson"
number = 3
state = "replaced"
version = "v-d9093899aa070442"
seq = 5
base = "v-fae1262590c28ffa"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "`wait` takes only an existing Ticket, and an accepted Spec takes no new blocks, so check the other Request with `cm request show <id> --json` while the Draft is open. If it has no Ticket yet, ask the person in the Draft or add a gate check that fails until its change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-22T17:02:53Z
```

Cue: stack: rust; role: analyst
Lesson: `wait` takes only an existing Ticket, and an accepted Spec takes no new blocks, so check the other Request with `cm request show <id> --json` while the Draft is open. If it has no Ticket yet, ask the person in the Draft or add a gate check that fails until its change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name.
Evidence: release05 (235) plan task: wait on gixignore#01 refused (analyst.wait_unknown) because gixignore (234) was still a Draft; then draft add refused (draft.accepted). Planned with a Cargo.lock gate instead.


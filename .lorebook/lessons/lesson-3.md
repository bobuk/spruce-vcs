```toml
key = "lesson-3"
kind = "lesson"
number = 3
state = "active"
version = "v-d092cfb03096efe2"
seq = 3
base = "v-11c5fedbccd3b5bf"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "When a Request must wait for another, check that Request with `cm request show <id> --json` while the Draft is open: `wait` takes only an existing Ticket, and an accepted Spec gets no new blocks. If it has no Ticket yet, ask the person in the Draft, or add a gate check that fails until the change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-19T06:00:37Z
```

Cue: stack: rust; role: analyst
Lesson: When a Request must wait for another, check that Request with `cm request show <id> --json` while the Draft is open: `wait` takes only an existing Ticket, and an accepted Spec gets no new blocks. If it has no Ticket yet, ask the person in the Draft, or add a gate check that fails until the change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name.
Evidence: release05 (235) plan task: wait on gixignore#01 refused (analyst.wait_unknown) because gixignore (234) was still a Draft; then draft add refused (draft.accepted). Planned with a Cargo.lock gate instead.


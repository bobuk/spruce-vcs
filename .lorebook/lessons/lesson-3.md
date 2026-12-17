```toml
key = "lesson-3"
kind = "lesson"
number = 3
state = "active"
version = "v-11c5fedbccd3b5bf"
seq = 2
base = "v-c820ad8f70a2dee9"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "When a Request must wait for another, check that Request with `cm request show <id> --json` while writing the Draft: `wait` takes only an existing Ticket, and an accepted Spec cannot get new blocks. If it has no Ticket yet, ask the person in the Draft before it is accepted, or add a gate check that fails until the change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-17T13:59:48Z
```

Cue: stack: rust; role: analyst
Lesson: When a Request must wait for another, check that Request with `cm request show <id> --json` while writing the Draft: `wait` takes only an existing Ticket, and an accepted Spec cannot get new blocks. If it has no Ticket yet, ask the person in the Draft before it is accepted, or add a gate check that fails until the change is in main (for example its new dependency in Cargo.lock); never guess a Ticket name.
Evidence: release05 (235) plan task: wait on gixignore#01 refused (analyst.wait_unknown) because gixignore (234) was still a Draft; then draft add refused (draft.accepted). Planned with a Cargo.lock gate instead.


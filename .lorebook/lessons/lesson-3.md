```toml
key = "lesson-3"
kind = "lesson"
number = 3
state = "active"
version = "v-c820ad8f70a2dee9"
seq = 1
author = "analyst"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "When a Request must wait for another Request, check that Request's state with `cm request show <id> --json` while writing the Draft. `wait` takes only an existing Ticket, and an accepted Spec cannot get new blocks. If the other Request has no Ticket yet, ask the person in the Draft before it is accepted. Otherwise put a gate check in the Ticket that fails until the awaited change is in main (for example, its new dependency in Cargo.lock). Never guess the other Ticket's name."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-17T01:34:48Z
```

Cue: stack: rust; role: analyst
Lesson: When a Request must wait for another Request, check that Request's state with `cm request show <id> --json` while writing the Draft. `wait` takes only an existing Ticket, and an accepted Spec cannot get new blocks. If the other Request has no Ticket yet, ask the person in the Draft before it is accepted. Otherwise put a gate check in the Ticket that fails until the awaited change is in main (for example, its new dependency in Cargo.lock). Never guess the other Ticket's name.
Evidence: release05 (235) plan task: wait on gixignore#01 refused (analyst.wait_unknown) because gixignore (234) was still a Draft; then draft add refused (draft.accepted). Planned with a Cargo.lock gate instead.


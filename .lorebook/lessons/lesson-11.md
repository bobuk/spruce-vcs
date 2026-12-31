```toml
key = "lesson-11"
kind = "lesson"
number = 11
state = "active"
version = "v-6ee13266a34ea1b5"
seq = 2
base = "v-d7a7bb69f9bbc377"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "When a Ticket changes CLI JSON or adds a configuration section, the plan names the json_shapes test, its snapshot, docs/json.md (additive only; direct JSON assertions for commands the snapshot lacks), CONFIG in quickstart/reference.rs and the check commands. Plan a read-only review of live experiment evidence apart from the authorized writes that made it, and do not give it to the person."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-31T21:10:52Z
```

Cue: stack: rust; role: analyst
Lesson: When a Ticket changes CLI JSON or adds a configuration section, the plan names the json_shapes test, its snapshot, docs/json.md (additive only; direct JSON assertions for commands the snapshot lacks), CONFIG in quickstart/reference.rs and the check commands. Plan a read-only review of live experiment evidence apart from the authorized writes that made it, and do not give it to the person.
Evidence: Ticket prclose#01, Request 407: plan review found the missing pr CONFIG allowlist update, omitted documentation/JSON and final verification commands, and read-only account verification incorrectly assigned to the person. The corrected plan was applied.; Ticket unsentrecords#01, Request r371: plan review caught missing JSON contract coverage for status. crates/spruce-vcs/tests/json_shapes.rs checks the status snapshot and documentation. The corrected plan includes both files, the test target and separate doctor assertions.


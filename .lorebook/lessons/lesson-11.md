```toml
key = "lesson-11"
kind = "lesson"
number = 11
state = "active"
version = "v-d7a7bb69f9bbc377"
seq = 1
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "When a Ticket changes CLI JSON output or adds a configuration section, put in the plan the json_shapes test, its snapshot and docs/json.md (additive changes only, direct JSON assertions for commands the snapshot does not have), CONFIG in quickstart/reference.rs, and the check commands. Plan a read-only review of live experiment evidence apart from the authorized writes that produced it, and do not assign it to the person."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-24T09:03:28Z
```

Cue: stack: rust; role: analyst
Lesson: When a Ticket changes CLI JSON output or adds a configuration section, put in the plan the json_shapes test, its snapshot and docs/json.md (additive changes only, direct JSON assertions for commands the snapshot does not have), CONFIG in quickstart/reference.rs, and the check commands. Plan a read-only review of live experiment evidence apart from the authorized writes that produced it, and do not assign it to the person.
Evidence: Ticket prclose#01, Request 407: plan review found the missing pr CONFIG allowlist update, omitted documentation/JSON and final verification commands, and read-only account verification incorrectly assigned to the person. The corrected plan was applied.; Ticket unsentrecords#01, Request r371: plan review caught missing JSON contract coverage for status. crates/spruce-vcs/tests/json_shapes.rs checks the status snapshot and documentation. The corrected plan includes both files, the test target and separate doctor assertions.


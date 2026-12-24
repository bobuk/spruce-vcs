```toml
key = "lesson-7"
kind = "lesson"
number = 7
state = "replaced"
version = "v-688027154d934298"
seq = 2
base = "v-b3caaeab60bc2e59"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "When a Ticket changes CLI JSON output, put the json_shapes test, its snapshot and docs/json.md in the plan and allow only additive changes. Cover commands that the snapshot does not have with direct JSON assertions."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-22T17:02:51Z
```

Cue: stack: rust; role: analyst
Lesson: When a Ticket changes CLI JSON output, put the json_shapes test, its snapshot and docs/json.md in the plan and allow only additive changes. Cover commands that the snapshot does not have with direct JSON assertions.
Evidence: Ticket unsentrecords#01, Request r371: plan review caught missing JSON contract coverage for status. crates/spruce-vcs/tests/json_shapes.rs checks the status snapshot and documentation. The corrected plan includes both files, the test target and separate doctor assertions.


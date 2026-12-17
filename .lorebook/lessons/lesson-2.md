```toml
key = "lesson-2"
kind = "lesson"
number = 2
state = "replaced"
version = "v-aa8e1be7eb5d512c"
seq = 1
author = "analyst"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "For a vcs-bench row of CM, read what the row runs from the CM clone next to this repository at the measured rev (`git show <rev>:crates/cm-runs/tests/common/vcs_bench/*.rs`, cm-train, cm-api/spruce_life.rs, cm-git/src/spruce.rs). Check which spruce version CM pins there before blaming code that is already fixed. Write CM's call sequence into the Draft: a spruce Worker cannot read CM."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-16T23:46:54Z
```

Cue: stack: rust; role: analyst
Lesson: For a vcs-bench row of CM, read what the row runs from the CM clone next to this repository at the measured rev (`git show <rev>:crates/cm-runs/tests/common/vcs_bench/*.rs`, cm-train, cm-api/spruce_life.rs, cm-git/src/spruce.rs). Check which spruce version CM pins there before blaming code that is already fixed. Write CM's call sequence into the Draft: a spruce Worker cannot read CM.
Evidence: r231 (trainrow): CM 1633c35 already pinned spruce 0.4.1 with trainfast#01, and spruce's own train_bench did not match the CM row (remote, tiny file, no Repo::open per call).


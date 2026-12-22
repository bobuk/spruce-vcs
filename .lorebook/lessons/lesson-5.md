```toml
key = "lesson-5"
kind = "lesson"
number = 5
state = "active"
version = "v-831a778a4de96455"
seq = 5
base = "v-6b2bea1651033fca"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "Before planning a speed-up of a CM vcs-bench row, read in the CM clone, at the measured rev, what the row runs (crates/cm-runs/tests/common/vcs_bench/*.rs, cm-git/src/spruce.rs) and which spruce version CM pins. Write CM's call sequence and every git process on the row's path into the Draft, since a spruce Worker cannot read CM."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-22T17:02:51Z
```

Cue: stack: rust; role: analyst
Lesson: Before planning a speed-up of a CM vcs-bench row, read in the CM clone, at the measured rev, what the row runs (crates/cm-runs/tests/common/vcs_bench/*.rs, cm-git/src/spruce.rs) and which spruce version CM pins. Write CM's call sequence and every git process on the row's path into the Draft, since a spruce Worker cannot read CM.
Evidence: slotrepeat#01 cut spruce's part of slot repeat to 3 processes and 4 ms, yet r230 still shows 69 ms against jj's 21 ms on spruce 0.4.1.; r231 (trainrow): CM 1633c35 already pinned spruce 0.4.1 with trainfast#01, and spruce's own train_bench did not match the CM row (remote, tiny file, no Repo::open per call).


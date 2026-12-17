```toml
key = "lesson-5"
kind = "lesson"
number = 5
state = "active"
version = "v-93e2a7df8510440f"
seq = 1
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "Before planning a speed-up for a CM vcs-bench row, read what the row runs in the CM clone next to this repository at the measured rev (crates/cm-runs/tests/common/vcs_bench/*.rs, cm-train, cm-api/spruce_life.rs, cm-git/src/spruce.rs) and check which spruce version CM pins there. List every git process on the row's path, including CM's own slot lease (release_branch, reuse_slot, hooks), and write CM's call sequence into the Draft, because a spruce Worker cannot read CM."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-17T13:59:51Z
```

Cue: stack: rust; role: analyst
Lesson: Before planning a speed-up for a CM vcs-bench row, read what the row runs in the CM clone next to this repository at the measured rev (crates/cm-runs/tests/common/vcs_bench/*.rs, cm-train, cm-api/spruce_life.rs, cm-git/src/spruce.rs) and check which spruce version CM pins there. List every git process on the row's path, including CM's own slot lease (release_branch, reuse_slot, hooks), and write CM's call sequence into the Draft, because a spruce Worker cannot read CM.
Evidence: slotrepeat#01 cut spruce's part of slot repeat to 3 processes and 4 ms, yet r230 still shows 69 ms against jj's 21 ms on spruce 0.4.1.; r231 (trainrow): CM 1633c35 already pinned spruce 0.4.1 with trainfast#01, and spruce's own train_bench did not match the CM row (remote, tiny file, no Repo::open per call).


```toml
key = "lesson-1"
kind = "lesson"
number = 1
state = "replaced"
version = "v-c94badb6bd864b60"
seq = 1
author = "analyst"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "Before planning a speed-up for a CM vcs-bench row, list every git process on that row's path in CM's code, not only spruce's calls. Spruce mode also runs the whole git-mode slot lease (`release_branch`, `reuse_slot`, hooks), which CM's code owns, and trimming spruce alone cannot close that gap."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-16T23:45:53Z
```

Cue: stack: rust; role: analyst
Lesson: Before planning a speed-up for a CM vcs-bench row, list every git process on that row's path in CM's code, not only spruce's calls. Spruce mode also runs the whole git-mode slot lease (`release_branch`, `reuse_slot`, hooks), which CM's code owns, and trimming spruce alone cannot close that gap.
Evidence: slotrepeat#01 cut spruce's part of slot repeat to 3 processes and 4 ms, yet r230 still shows 69 ms against jj's 21 ms on spruce 0.4.1.


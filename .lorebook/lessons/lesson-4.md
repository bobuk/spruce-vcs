```toml
key = "lesson-4"
kind = "lesson"
number = 4
state = "active"
version = "v-3c3ec8a7c7450460"
seq = 3
base = "v-92690a8666affa6d"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "The journal snapshot rereads on the next step any file it read within 20 ms of its mtime (`recent` in crates/spruce-vcs-core/src/snapshot.rs). So a bench or test that snapshots right after writes must wait more than 20 ms, or say how the first reread is counted."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-19T06:00:37Z
```

Cue: stack: rust; role: analyst
Lesson: The journal snapshot rereads on the next step any file it read within 20 ms of its mtime (`recent` in crates/spruce-vcs-core/src/snapshot.rs). So a bench or test that snapshots right after writes must wait more than 20 ms, or say how the first reread is counted.
Evidence: racyns#01: the Ticket asked for a no-pause bench where later steps read few files; the Worker saw 72-242 rereads on step 2 because of the unchanged recent rule and had to ask.


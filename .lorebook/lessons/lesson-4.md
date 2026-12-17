```toml
key = "lesson-4"
kind = "lesson"
number = 4
state = "active"
version = "v-64785eeafef2c673"
seq = 1
author = "analyst"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "When a Spec asks for a spruce bench or test that runs journal snapshot steps right after files are written, account for the `recent` rule in crates/spruce-vcs-core/src/snapshot.rs: a file read within 20 ms of its mtime is smudged and reread on the next step. Either wait more than 20 ms (as the test does) or say how the first reread is counted. Do not write 'no pause' and also expect every later step to read about 1 file."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-17T04:53:25Z
```

Cue: stack: rust; role: analyst
Lesson: When a Spec asks for a spruce bench or test that runs journal snapshot steps right after files are written, account for the `recent` rule in crates/spruce-vcs-core/src/snapshot.rs: a file read within 20 ms of its mtime is smudged and reread on the next step. Either wait more than 20 ms (as the test does) or say how the first reread is counted. Do not write 'no pause' and also expect every later step to read about 1 file.
Evidence: racyns#01: the Ticket asked for a no-pause bench where later steps read few files; the Worker saw 72-242 rereads on step 2 because of the unchanged recent rule and had to ask.


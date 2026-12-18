```toml
key = "lesson-4"
kind = "lesson"
number = 4
state = "active"
version = "v-92690a8666affa6d"
seq = 2
base = "v-64785eeafef2c673"
author = "foreman"
human = false
adr = false
title = "stack: rust; role: analyst"
short = "A file the journal snapshot reads within 20 ms of its mtime is smudged and reread on the next step (`recent` in crates/spruce-vcs-core/src/snapshot.rs). So a bench or test whose snapshot steps run right after writes must wait more than 20 ms or say how the first reread is counted; 'no pause' and about 1 file read per later step cannot both hold."
cue_role = "analyst"
cue_stacks = ["rust"]
at = 2026-12-18T10:00:04Z
```

Cue: stack: rust; role: analyst
Lesson: A file the journal snapshot reads within 20 ms of its mtime is smudged and reread on the next step (`recent` in crates/spruce-vcs-core/src/snapshot.rs). So a bench or test whose snapshot steps run right after writes must wait more than 20 ms or say how the first reread is counted; 'no pause' and about 1 file read per later step cannot both hold.
Evidence: racyns#01: the Ticket asked for a no-pause bench where later steps read few files; the Worker saw 72-242 rereads on step 2 because of the unchanged recent rule and had to ask.


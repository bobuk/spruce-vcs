Перенос журнала между компьютерами: journal export и import

Programs that run spruce on several computers (CM: Runs on a Linux Machine, history on the Mac) need to bring a journal home when it is not in the project's git refs (`journal.mode = "local"`, and `remote` when its repository cannot be reached). Today only the files under `.git/spruce/journal-local/` could be copied, and their layout is internal.

Add an export and an import of journal sessions as one stream:
- `spruce journal export --session <id>... [--prefix <text>] [--have <file or ->] > stream` and `spruce journal import < stream`, and the same as library functions of `spruce-vcs-core` (a reader and a writer, no whole journal in memory);
- the stream has a version and carries events, attachments and snapshots with all contents they need; it works for every source (`normal`, `local`, `remote`);
- only what is missing is sent: the receiver says what it has (the last step of each session; contents by id), so a repeated transfer is small;
- import checks every id, writes contents first and the event last, so a cut stream leaves no step without its attachments; doing it again adds nothing twice; a session that diverged stays as it is and is reported;
- the receiver keeps the session in the store the caller names. By default a session of `local` goes to `local`: nothing of it gets into the project's git objects or refs, and nothing is pushed;
- the id of the session and its source stay readable (`journal_history::Reader`, `restore`, `why`) on the receiving side;
- safe mode, when on at the receiver, looks at what comes in before it is stored. A stream is data from outside: no path of it may leave the store, and sizes have limits;
- README, docs/json.md, CHANGELOG.

Tests: export on one clone and import into another for each source; a cut stream; a repeat; a diverged session; a broken or hostile stream; a session that grows between two transfers.
Do it after the 0.9.0 release has landed: it goes into 0.9.1. This is Linux work.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
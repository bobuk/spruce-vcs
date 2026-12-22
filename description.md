Перенос журнала: замечания ревью до выпуска 0.9.1

Findings of an independent review of `journalmove#01` (7062d045), whose own review after main was lost. To be fixed before the release of 0.9.1. Lines are of 7062d045, `crates/spruce-vcs-core/src/journal_stream.rs`. The format of the stream does not change.

1. [medium, proved] Import into `local` loses or swaps attachments named `new-<N>`: they are spooled as `new-0`, `new-1`... (`file()` ~1258) in the folder where they are then renamed one by one to their own names (`place()`, `Store::Local`, ~1408). A step with `a.txt`, `new-0`, `new-3`, `z.txt` arrived with a wrong `z.txt` and no `new-3`, reported as `imported`. Spool in a separate folder or under names an attachment cannot have. Test with those names.
2. [medium, proved] Import into `normal` in a partial clone starts one `git fetch` per object that is missing (63 for 109 records): the existence checks (`Side::has`, `head_git` ~347) fetch lazily. Set `GIT_NO_LAZY_FETCH=1` for them. A test counts that no fetch is started; decide about the base commit of a snapshot and say so in the Report.
3. [low, proved] One thing the sender cannot read (a damaged content file, a content of a partial clone whose server is away, an attachment name with `:` or `\`) ends the whole export; healthy sessions after it are not sent. Leave out that snapshot or session, report it, go on, as the README says.
4. [low] `step()` calls `whole()` before it looks at `c.stopped` (~1310, ~1356): an old `have` list ends the import instead of giving `gap` for that session.
5. Before it is published: mark `State`, `Received`, `Imported`, `Sent`, `Exported`, `Select`, `ImportOpts`, `Limits` as `#[non_exhaustive]`, with constructors or `Default` so a caller can still build the options.
6. Docs: `diverged` may come with `added > 0`; `have` lists the content ids of the whole store.
7. A limit on the count of pending `blob` records of one step.

Linux work. One Ticket.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
spruce why FILE: без отдельного git на каждую ветку

`spruce why FILE` takes 5.2 s on Linux and 15 s on the Mac on CM's repository (2,895 git processes; `Cargo.lock` 2.8 s, `README.md` 1.4 s). Measured on 2026-12-22.

Cause: `task_of` (`crates/spruce-vcs-core/src/why.rs:94`): a commit of main without a `Spruce-Branch` trailer (427 of 629) is tested against every landed branch with one `git merge-base` each (`holds()`, 2,514 processes), and the list of branches is read again for each commit. A commit-graph did not help.

Criteria:
1. Branch records are read once per command; ancestry is answered from one graph in memory (`git rev-list --parents` takes about 30 ms there) or in one git call.
2. Goal on that repository: no `merge-base` per branch, under 0.7 s on Linux before the journal cache (Ticket `journalcache#01`). A test counts processes with many branches.
3. The same answers as now, compared on 20 files of that repository and in tests: squash landings, merges, stacked tasks, deleted branches, shallow and partial clones.
4. Numbers before and after in the Report. Linux work. CHANGELOG.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.
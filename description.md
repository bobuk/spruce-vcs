Отключать скачивание записей при открытии локального клона

A Finding of the review after main of localrecords#01.

Severity: medium
Place: crates/spruce-vcs-core/src/repo.rs:641

records::stop_mirroring (and journal_sync::drop_refspecs) is only called inside Repo::fetch_everything (repo.rs:641) and Before::keep, not in Repo::open (repo.rs:294) or fetch_branch. On an existing clone initialized with records = "remote", setting records = "local" and running non-full-fetch commands such as spruce records, spruce doctor, spruce commit, or library branch_adopt/branch_ready/branch_merged writes records-local and reports records as local, yet leaves +refs/spruce/* and +refs/marks/* in remote.<name>.fetch. Following the README sequence (set records = "local", verify with spruce records/doctor, delete refs/spruce/* on the remote) followed by a plain git fetch --prune still deletes all local records. Calling stop_mirroring and drop_refspecs in Repo::open when records.kept_here() is true avoids this while costing no extra git process once clean (via config_cached()).
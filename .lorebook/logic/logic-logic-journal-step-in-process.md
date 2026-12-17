```toml
key = "logic-logic-journal-step-in-process"
kind = "logic"
state = "active"
version = "v-080f94b8368cd87c"
seq = 4
base = "v-de3e38b95533f9d9"
author = "worker:work"
human = false
adr = false
title = "How a journal step runs with no git process"
short = "In-process snapshot (snapshot.rs, gix-ignore, core.ignorecase included), ref update by files, Repo::open cache; fallback list"
at = 2026-12-17T02:10:08Z
```

(jstepfast#01) A usual journal step starts no git process.

- snapshot.rs: journal::snapshot_tree first tries crate::snapshot::take (in-process `git add -A --sparse` + `write-tree` on the private index <git dir>/spruce/snapshot-<hash>.index, git index v2 written, v2/v3 read, TREE extension kept as the tree cache; REUC/UNTR/FSMN/EOIE/IEOT dropped). Returns None -> the old git path runs on the same index file. Fallback list: sparse (info/sparse-checkout exists), no odb (SHA-256/overrides), GIT_DIR/WORK_TREE/INDEX_FILE/OBJECT_DIRECTORY/COMMON_DIR/INDEX_VERSION/ATTR_SOURCE, GIT_TEST_*, core.autocrlf/sparseCheckout/splitIndex/ignoreStat/bare, feature.manyFiles, index.version not 2/3, core.worktree, attr.tree, core.fileMode/symlinks false, any attributes file (info/attributes, core.attributesFile, XDG, system candidates, any .gitattributes walked) containing filter/text/eol/ident/encoding/crlf, a symlinked .gitignore/.gitattributes/.gitmodules, a non-root `.git` entry (nested repo), a non-ASCII name with core.precomposeunicode, names git's verify_path refuses, a user `exclude` with glob chars or ./.. parts, unknown index extension / unmerged / skip-worktree / ita / assume-valid / gitlink entries, any IO error.
- Racy rule: an entry is clean only if all stat fields (ns, not dev) match AND its mtime sec < the index file's mtime sec; entries read this run whose mtime is within 20 ms of the start (2 s on whole-second file systems) are written with size 0 (smudged, as git does). Stat + folder listing of tracked paths run first on 4 threads (work-stealing batches); available_parallelism is cached (it reads cgroup files on Linux, ~1 ms).
- Ref update: git::Files::update_ref (lock O_EXCL with core.filesRefLockTimeout wait, CAS vs loose/packed, reflog only when logAllRefUpdates=always or log exists; None -> git for symbolic refs, sharedRepository, core.fsync, reflog without env committer).
- Repo::open keeps rev-parse + `config -l -z --show-origin` per (abs path, base_env, process GIT_*/HOME/XDG env); config watched by Stamp (dev, ino, size, mtime/ctime ns) of origins + repo/worktree/global/system candidates (config::git_paths, no git process: a cold open must stay rev-parse + config, tests/slot_repeat.rs pins it); not kept with include/includeIf; a file written within 20 ms of the read is reread next time (tests use settle()).
- force_git_reads(true) turns all of it off (and the open cache). Measured: journal_bench --cm on CM 1633c35, Linux: turn 4.9/5.8 ms, call 5.3/5.9 ms; through git 28.6/32.3 and 25.9/28.4.

- Ignore patterns: parsed and matched by gix-ignore 0.24 / gix-glob 0.29 (gixignore#01); ignore.rs keeps only attributes_may_convert; precedence: deepest .gitignore first, then info/exclude, then core.excludesFile.
- (jstepfast#03) core.ignorecase=true (git init's default on macOS APFS) is followed in process: patterns matched with gix-glob Case::Fold. gix-glob lowercases the whole pattern, git (WM_CASEFOLD) does not fold a letter after `\` or in a bracket expression and retries ranges with the text letter upper-cased; so under icase an ignore file goes to git (snapshot::gix_fold_differs) on: an upper-case letter after `\`, a lone upper-case class member without its lower-case twin (`[Dd]` stays in process), a range with an upper-case end or one letter and one non-letter end, a reversed range, an upper-case letter in `[:class:]`. Also left to git under icase: a name in two cases in one folder (disk or index; a rename that changes only case), any non-ASCII name, .gitignore/.gitattributes/.gitmodules spelled in another case. Pathspec excludes stay case-sensitive, as git's are without :(icase). tests/journal_snapshot_same.rs checks this against git. macOS journal_bench --cm on CM 1633c35: turn 9.6/13.8 ms, call 10.1/13.7 ms, 0 git processes per step.


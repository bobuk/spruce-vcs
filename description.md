Повторное чтение с копией метаданных запускает git

Follow-up of histfast#01 after its review in main (commit cad75d2fbeb092f70316d9f0b4455c1617772566).

Criteria:
1. Fixed: [medium] crates/spruce-vcs-core/src/journal_history.rs:148 — Reader::steps only caches the picked ref in cache(), discarding the losing ref's Tip. When a session has both refs/spruce/journal/<session> and refs/spruce/journal-meta/<session> (e.g. with journal.push = "metadata" or fetched metadata copies) and git gc has packed the objects, Reader::tips misses cache() and tip_from_files() on the losing ref and runs git cat-file --batch on every repeat call instead of 0 git processes. Cache the tip metadata (commit -> Tip) for both refs checked by tips().
2. Fixed: criterion 3 not met: Repeat call with no journal change: 0 git processes. This includes listing sessions by prefix with two Runs and one metadata copy.
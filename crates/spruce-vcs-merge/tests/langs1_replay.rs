//! Merges of real projects, recorded in `tests/fixtures/langs1/manifest.json` with where they are from, merged
//! again with no network. For each language at least three merges whose file conflicts in git's line merge, and
//! for every clean result what a reader of it found. `examples/replay.rs --recorded` prints the same table.

#[path = "support/recorded.rs"]
mod recorded;
#[path = "support/replay_report.rs"]
mod replay_report;

use recorded::Set;

fn set() -> Set {
    Set { name: "langs1", langs: vec!["java", "kotlin", "swift", "c", "cpp", "csharp", "php"] }
}

#[test]
fn every_case_says_where_it_is_from() {
    set().every_case_says_where_it_is_from();
}

#[test]
fn every_case_conflicts_for_git_and_merges_as_it_was_reviewed() {
    set().every_case_conflicts_for_git_and_merges_as_it_was_reviewed();
}

#[test]
fn every_clean_result_has_a_verdict_and_none_is_wrong() {
    set().every_clean_result_has_a_verdict_and_none_is_wrong();
}

#[test]
fn the_report_has_the_counts_of_these_cases() {
    set().the_report_has_the_counts_of_these_cases();
}

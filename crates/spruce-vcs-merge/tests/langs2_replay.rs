//! Merges of real projects in the languages added after those of `langs1_replay.rs`, recorded in
//! `tests/fixtures/langs2/manifest.json`; the same is asked of them.

#[path = "support/recorded.rs"]
mod recorded;
#[path = "support/replay_report.rs"]
mod replay_report;

use recorded::Set;
use spruce_vcs_merge::Lang;

fn set() -> Set {
    // every strict language but the seven of `langs1_replay.rs`: a language with no recorded merges fails here
    let langs1 = ["java", "kotlin", "swift", "c", "cpp", "csharp", "php"];
    let langs = Lang::known().into_iter().filter(|l| l.is_strict() && !langs1.contains(&l.name()));
    Set { name: "langs2", langs: langs.map(Lang::name).collect() }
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

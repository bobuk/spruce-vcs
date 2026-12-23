//! Seeded random merges of the seven languages of langs1: `support/model.rs` has the model, the properties and the
//! variables that run one seed again.

#[path = "support/cases.rs"]
mod cases;
#[path = "support/model.rs"]
mod model;

use spruce_vcs_merge::Lang;

properties!(LANGS1: java 0, kotlin 1, swift 2, c 3, cpp 4, csharp 5, php 6);

/// The model sees the damage it is there for.
#[test]
fn the_model_sees_lost_doubled_and_moved_code() {
    model::sees_lost_doubled_and_moved_code(Lang::Java);
}

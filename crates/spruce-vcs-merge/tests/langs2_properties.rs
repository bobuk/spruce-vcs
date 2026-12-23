//! Seeded random merges of the nine languages of langs2: `support/model.rs` has the model, the properties and the
//! variables that run one seed again.

#[path = "support/cases.rs"]
mod cases;
#[path = "support/model.rs"]
mod model;

properties!(LANGS2: scala 0, dart 1, elixir 2, zig 3, bash 4, markdown 5, hcl 6, haskell 7, r 8);

/// The model sees the damage it is there for.
#[test]
fn the_model_sees_lost_doubled_and_moved_code() {
    for (lang, ..) in cases::LANGS2 {
        model::sees_lost_doubled_and_moved_code(lang);
    }
}

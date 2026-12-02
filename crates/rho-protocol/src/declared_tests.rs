use super::*;

// Covers: the gated methods stay in name order, so two changes that each
// gate one merge cleanly. Owner: protocol capability gate.
#[test]
fn the_methods_that_need_answer_are_in_name_order() {
    assert!(
        NEEDS_ANSWER.windows(2).all(|pair| pair[0] < pair[1]),
        "add a gated method at its name in NEEDS_ANSWER"
    );
}

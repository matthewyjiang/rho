use super::*;

// Covers: the gated and the linked machines' methods stay in name order,
// so two changes that each add one merge cleanly. Owner: protocol
// capability gate.
#[test]
fn the_methods_that_need_answer_are_in_name_order() {
    for (list, methods) in [
        ("NEEDS_ANSWER", NEEDS_ANSWER),
        ("FOR_LINKED_MACHINES", FOR_LINKED_MACHINES),
    ] {
        assert!(
            methods.windows(2).all(|pair| pair[0] < pair[1]),
            "add a method at its name in {list}"
        );
    }
}

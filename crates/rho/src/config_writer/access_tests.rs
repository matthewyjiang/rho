use pretty_assertions::assert_eq;

use super::mode_for;

// Covers: a file rho may not give the original's group is open to another
// group, and to everyone, only for what both could do before, and one it may
// not give to the original's owner still lets the group write, as in a shared
// checkout.
// Owner: config writer
#[test]
fn a_file_that_changes_hands_is_no_more_open() {
    let cases = [
        // mode, owner kept, group kept, then
        (0o4755, true, true, 0o4755),
        (0o4775, false, true, 0o775),
        (0o664, false, true, 0o664),
        (0o664, true, false, 0o644),
        (0o660, false, false, 0o600),
        (0o604, true, false, 0o600),
        (0o2775, true, false, 0o755),
    ];
    assert_eq!(
        cases.map(|(mode, owner, group, _)| mode_for(mode, owner, group)),
        cases.map(|(_, _, _, then)| then)
    );
}

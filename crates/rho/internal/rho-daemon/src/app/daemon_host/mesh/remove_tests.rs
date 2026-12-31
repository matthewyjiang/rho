use pretty_assertions::assert_eq;

use super::reaches;

// Covers: a removal reaches only a link made by the second it was made,
// counted back on this machine's own clock from the seconds ago the
// remover sent: one made later, as when the two linked again before the
// removal arrived, stays.
// Owner: daemon mesh removal, the unlinking side.
#[test]
fn a_removal_reaches_only_a_link_made_before_it() {
    let now = 1_000_000;
    let cases = [
        // (linked_at, removed_secs_ago)
        (now - 3_600, 60),
        (now - 60, 60),
        (now - 59, 60),
        (now, 0),
        (now + 1, 0),
    ];
    let reached: Vec<bool> = cases
        .iter()
        .map(|(linked_at, ago)| reaches(*linked_at, *ago, now))
        .collect();
    assert_eq!(reached, [true, true, false, true, false]);
}

use pretty_assertions::assert_eq;

use super::{qualified, split_qualified};

// Covers: a qualified id splits at its last `:` back into what built it, so
// a machine name may hold one; an id with no machine, or no id, is bare.
// Owner: the one format of a qualified id, which the sessions tool parses
// and the stamp of a message from another machine's session prints.
#[test]
fn qualified_ids_split_back_at_their_last_colon() {
    for (machine, id) in [("mac", "0190f5e2-aaaa"), ("lab:gpu", "0190f5e2-aaaa")] {
        assert_eq!(
            split_qualified(&qualified(machine, id)),
            Some((machine, id))
        );
    }
    for bare in ["0190f5e2-aaaa", ":0190f5e2-aaaa", "mac:"] {
        assert_eq!(split_qualified(bare), None, "{bare}");
    }
}

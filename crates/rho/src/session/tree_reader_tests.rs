use pretty_assertions::assert_eq;

use super::TreeReader;
use crate::session::{
    lease::{self, LeasePurpose},
    Session,
};

// Covers: a session that closes while its tree is read lets go of its file
// at once, so a delete that closed it is not refused, and reads as closed
// from then on.
// Owner: session store tree reader.
#[test]
fn a_read_under_way_keeps_no_closed_session_from_being_deleted() {
    let root = tempfile::tempdir().unwrap();
    let id = "tree-reader";
    let session = Session::create_with_id_in_root_for_test(root.path(), root.path(), id).unwrap();
    let reader = TreeReader::of(&session);
    let delete = || {
        lease::acquire(root.path(), root.path(), id, LeasePurpose::Delete)
            .map(drop)
            .map_err(|error| error.to_string())
    };

    let during = reader
        .with_tree(|_| {
            drop(session);
            Ok(delete())
        })
        .unwrap();
    let after = reader.with_tree(|_| Ok(())).unwrap();

    assert_eq!((during, after), (Some(Ok(())), None));
}

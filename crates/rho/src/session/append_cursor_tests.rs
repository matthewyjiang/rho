use rho_providers::model::Message;

use super::*;
use crate::session::Session;

// Covers: a message no search finds, as another session open on the file saved
// it between this one's load and its stamp.
// Owner: session store append cursor.
#[test]
fn a_save_during_a_load_is_read_next() {
    let root = tempfile::tempdir().unwrap();
    let session = Session::create_in_root(root.path(), root.path()).unwrap();
    let save = || {
        session
            .append_message(&Message::user_text("saved"))
            .unwrap()
    };
    save();
    let mut cursor = AppendCursor::default();

    let loaded = cursor.take_tree_or(session.path(), |path| {
        let tree = SessionTree::load(path);
        save();
        tree
    });
    cursor.keep_tree(loaded.unwrap());

    let next = cursor.take_tree(session.path()).unwrap();
    assert_eq!(next.nodes_in_storage_order().count(), 2);
}

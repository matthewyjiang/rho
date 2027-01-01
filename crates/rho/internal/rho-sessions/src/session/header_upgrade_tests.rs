use std::{cell::Cell, fs};

use rho_providers::model::Message;

use crate::session::{
    snapshot_store::tests::{create_session, snapshot},
    tree::SessionTree,
    Session,
};

thread_local! {
    static AFTER_SYNC: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
}

pub(super) fn after_sync() {
    if let Some(save) = AFTER_SYNC.take() {
        save();
    }
}

// Covers: another view saves after the first view has upgraded the header
// but before it appends. Neither save may overwrite the other or disappear
// from the upgrading view's cache. Owner: session file append.
#[test]
fn both_views_keep_their_first_save_during_an_upgrade() -> anyhow::Result<()> {
    let (home, cwd, session) = create_session();
    let first = snapshot(&session, 1, vec![Message::user_text("root")]);
    session.save_snapshot(&first, first.history())?;
    let old = fs::read_to_string(session.path())?.replacen("\"version\":8", "\"version\":7", 1);
    fs::write(session.path(), old)?;
    let side = Session::from_parts(
        home.path(),
        cwd.path(),
        session.id().into(),
        session.path().to_owned(),
    )?;
    let branch = |text| {
        snapshot(
            &session,
            2,
            vec![Message::user_text("root"), Message::assistant_text(text)],
        )
    };
    let other = branch("side");
    AFTER_SYNC.set(Some(Box::new(move || {
        side.save_snapshot(&other, &[]).unwrap()
    })));
    session.save_snapshot(&branch("main"), &[])?;
    for tree in [SessionTree::load(session.path())?, session.session_tree()?] {
        let saved: Vec<_> = tree
            .nodes_in_storage_order()
            .map(|node| tree.state_for(node.id()).unwrap().model)
            .collect();
        pretty_assertions::assert_eq!(
            saved,
            [
                first.history(),
                branch("side").history(),
                branch("main").history()
            ]
        );
    }
    Ok(())
}

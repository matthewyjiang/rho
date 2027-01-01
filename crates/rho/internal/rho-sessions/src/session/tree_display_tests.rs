use super::{RowReader, AFTER_LOCATION};
use crate::session::{Session, TreeReader};
use rho_sdk::model::Message;

// Covers: a child-defaults edit can move the exact record a page is about
// to open. Both the in-flight read and later pages keep the same message.
// Owner: saved display locations.
#[test]
fn a_rewrite_between_range_lookup_and_open_keeps_the_message() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let session = Session::create_in_root(root.path(), root.path())?;
    session.append_message(&Message::user_text("saved prompt"))?;
    let display = TreeReader::of(&session).feed_rows(/*after*/ None)?;
    let message = &display.rows[0];
    let saved = display.saved(message);
    let editing = session.clone();
    AFTER_LOCATION.with(|hook| {
        hook.set(Some(Box::new(move || {
            editing
                .replace_session_metadata(&[("setting", "new value")])
                .unwrap();
        })));
    });
    assert_eq!(RowReader::default().read(&saved)?, *message);
    assert_eq!(
        session.session_metadata("setting")?.as_deref(),
        Some("new value")
    );
    session.replace_session_metadata(&[("setting", "another value")])?;
    assert_eq!(RowReader::default().read(&saved)?, *message);
    Ok(())
}

use super::*;
use crate::tui::panels::tests::assert_one_meaning_per_key;

// Covers: Enter and Esc mean one thing each, before, after and while a stop
// waits to be confirmed.
// Owner: background panel.
#[test]
fn each_key_has_one_meaning_in_every_state() {
    let row = |state| WorkRow {
        id: WorkId {
            kind: WorkKind::Process,
            id: "build".into(),
        },
        title: "cargo build".into(),
        state,
        ran: Some(3),
        ended_ago: None,
    };
    let mut view = assert_one_meaning_per_key(BackgroundView::default(), /*tabs*/ 2);
    view.show(vec![row(WorkState::Done)], /*loading*/ false);
    let mut view = assert_one_meaning_per_key(view, /*tabs*/ 2);
    view.show(vec![row(WorkState::Running)], /*loading*/ false);
    let mut view = assert_one_meaning_per_key(view, /*tabs*/ 2);
    view.confirming = view.stoppable().cloned();
    assert!(view.offers(Do::Stop));
    assert_one_meaning_per_key(view, /*tabs*/ 2);
    assert_one_meaning_per_key(crate::tui::todo_view::TodoView::default(), /*tabs*/ 2);
}

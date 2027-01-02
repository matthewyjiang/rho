use super::*;

// Covers: a panel that reads its text again during a drag loses the selection,
// or keeps one that is on other words by then.
// Owner: `Text`.
#[test]
fn a_selection_lasts_as_long_as_its_text() {
    for (again, copied) in [("one two", Some("one")), ("six two", None)] {
        let mut text = Text {
            area: Rect::new(0, 0, 10, 1),
            ..Text::default()
        };
        text.wrap(
            /*width*/ 10,
            /*look*/ 0,
            |_| vec!["one two".into()],
        );
        text.press(Position::new(0, 0));
        text.drag(Position::new(2, 0));
        text.changed();
        text.wrap(/*width*/ 10, /*look*/ 0, |_| vec![again.into()]);

        let released = text.release(Position::new(2, 0));
        assert_eq!(released.as_deref(), copied, "{again}");
    }
}

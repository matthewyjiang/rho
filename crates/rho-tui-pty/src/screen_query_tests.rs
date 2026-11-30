use super::ScreenModel;
use pretty_assertions::assert_eq;

// Covers: cursor queries must use the cursor at the query, not at the end of a
// read chunk, and must survive every chunk boundary. Owner: terminal emulation.
#[test]
fn cursor_queries_reply_at_the_requested_position_across_chunks() {
    let output = b"\x1b[2;3H\x1b[6n\x1b[4;5H\x1b[6n";
    for split in 0..=output.len() {
        let mut screen = ScreenModel::new(8, 12);
        screen.process(&output[..split]);
        screen.process(&output[split..]);
        assert_eq!(screen.take_terminal_replies(), b"\x1b[2;3R\x1b[4;5R");
        assert_eq!(screen.cursor(), (3, 4));
        assert_eq!(screen.take_terminal_replies(), Vec::<u8>::new());
    }
}

// Covers: scenarios read where OSC 8 hyperlinks were written, including URLs
// holding `;`. Owner: terminal emulation.
#[test]
fn hyperlink_writes_record_their_row_columns_and_url() {
    let mut screen = ScreenModel::new(4, 20);
    screen.process(b"ab\x1b]8;;file://h/a;b.rs\x1b\\cd\x1b]8;;\x1b\\e");
    assert_eq!(
        screen.hyperlinks(),
        [super::HyperlinkWrite {
            row: 0,
            columns: 2..4,
            url: "file://h/a;b.rs".into(),
        }]
    );
}

// Covers: a path a later frame redraws plain at the same place is no longer
// reported linked; only the last completed frame's links count.
// Owner: terminal emulation.
#[test]
fn hyperlinks_are_those_of_the_last_completed_frame() {
    let mut screen = ScreenModel::new(4, 20);
    screen.process(b"\x1b[?2026h\x1b]8;;file://h/a.rs\x1b\\a.rs\x1b]8;;\x1b\\\x1b[?2026l");
    assert_eq!(screen.hyperlinks().len(), 1);
    // The next frame is open: the presented one still shows the link.
    screen.process(b"\x1b[?2026h\x1b[1;1Ha.rs");
    assert_eq!(screen.hyperlinks().len(), 1);
    screen.process(b"\x1b[?2026l");
    assert_eq!(screen.hyperlinks(), []);
}

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, Terminal};
use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFamily, ToolHeader};

use super::*;
use crate::tui::{tests::test_app, Entry, ToolEntry};

type TestTerminal = Terminal<TestBackend>;

/// A transcript of many screens, of which nothing is measured: a card, then
/// messages.
fn long_transcript(messages: usize) -> (App, TestTerminal) {
    let mut app = test_app();
    let mut card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::Default,
        ToolHeader::shell("$", Some("first card".into())),
    );
    card.body = ToolBody::Lines(vec!["output".into()]);
    app.insert_entry(&Entry::Tool(ToolEntry::new(card, false, None, None)));
    for index in 0..messages {
        app.insert_entry(&Entry::User(format!("message {index} ").repeat(12)));
    }
    let terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    (app, terminal)
}

fn draw(app: &mut App, terminal: &mut TestTerminal) -> Vec<String> {
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..12)
        .map(|y| {
            let row = (0..buffer.area.width - 1).map(|x| buffer[(x, y)].symbol());
            row.collect::<String>().trim_end().to_owned()
        })
        .collect()
}

/// Measures one screen of older rows, as a slice of a frame does.
fn older_rows_come_in(app: &mut App) {
    let settings = app.frame_context(Rect::new(0, 0, 80, 24)).settings;
    let added = app.measure_older_rows(settings, |_, added| added >= 24);
    assert!(added > 0);
}

fn press(app: &mut App, terminal: &mut TestTerminal, code: KeyCode, modifiers: KeyModifiers) {
    let key = KeyEvent::new(code, modifiers);
    assert!(app.handle_history_key(key, terminal).unwrap());
}

// Covers: a long transcript shows its end before its start is measured, and
// rows measured later move neither the view, also one scrolled up, nor the
// text selected in it.
// Owner: pure placement; a PTY cannot stop between two slices.
#[test]
fn older_rows_come_in_above_the_view() {
    use crate::tui::text_selection::{SelectionPosition, TextSelection};

    for scrolled in [false, true] {
        let (mut app, mut terminal) = long_transcript(3000);
        draw(&mut app, &mut terminal);
        assert!(app.history.has_unmeasured_prefix());
        if scrolled {
            press(&mut app, &mut terminal, KeyCode::PageUp, KeyModifiers::NONE);
        }
        let ctx = app.frame_context(Rect::new(0, 0, 80, 24));
        let height = usize::from(ctx.layout.history_content.height);
        let top = app.visible_history_start(ctx.history_len, height);
        let mut selection = TextSelection::new(SelectionPosition {
            line: top + 2,
            column: 1,
        });
        selection.update(SelectionPosition {
            line: top + 3,
            column: 9,
        });
        *app.history.text_selection_mut() = Some(selection);
        let shown = draw(&mut app, &mut terminal);

        older_rows_come_in(&mut app);

        assert_eq!(draw(&mut app, &mut terminal), shown, "scrolled {scrolled}");
        let ctx = app.frame_context(Rect::new(0, 0, 80, 24));
        let top = app.visible_history_start(ctx.history_len, height);
        let selected = app.history.text_selection().unwrap().selected_line_range();
        assert_eq!(selected, top + 2..top + 4, "scrolled {scrolled}");
    }
}

// Covers: the top is where the person asked to go, not the first row that
// happened to be measured, also after find was open there, or after going up.
// Owner: pure placement.
#[test]
fn the_top_stays_the_top_while_older_rows_come_in() {
    let (mut app, mut terminal) = long_transcript(3000);
    draw(&mut app, &mut terminal);
    press(
        &mut app,
        &mut terminal,
        KeyCode::Home,
        KeyModifiers::CONTROL,
    );
    app.open_transcript_search(&mut terminal).unwrap();
    draw(&mut app, &mut terminal);
    assert!(app.history.has_unmeasured_prefix());
    app.handle_transcript_search_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    press(&mut app, &mut terminal, KeyCode::PageUp, KeyModifiers::NONE);

    while app.history.has_unmeasured_prefix() {
        older_rows_come_in(&mut app);
    }

    let start = app
        .history_rows(app.info.runtime.history_render_settings(80, 0))
        .header[0]
        .to_string();
    assert_eq!(draw(&mut app, &mut terminal)[0], start.trim_end());
}

// Covers: a card in rows not measured yet is selected once a frame reaches
// it, unless another key came first, and then keeps its place.
// Owner: pure placement.
#[test]
fn a_card_in_unmeasured_rows_is_found() {
    for cancelled in [false, true] {
        let (mut app, mut terminal) = long_transcript(3000);
        draw(&mut app, &mut terminal);

        app.select_card(&mut terminal).unwrap();
        assert_eq!(app.selected_entry(), None, "not in one go");
        if cancelled {
            app.give_up_wanted(&Event::Paste("text".into()));
        }
        while app.history.has_unmeasured_prefix() {
            draw(&mut app, &mut terminal);
        }

        assert_eq!(app.selected_entry(), (!cancelled).then_some(0));
    }
}

// Covers: a selected card stays on its row as older ones come in.
// Owner: pure placement.
#[test]
fn a_selected_card_stays_as_older_rows_come_in() {
    let (mut app, mut terminal) = long_transcript(3000);
    app.insert_entry(&Entry::Assistant("```text\na block\n```".into()));
    for index in 0..10 {
        app.insert_entry(&Entry::User(format!("later {index}")));
    }
    older_rows_come_in(&mut app);
    press(&mut app, &mut terminal, KeyCode::PageUp, KeyModifiers::NONE);
    app.select_card(&mut terminal).unwrap();
    assert_eq!(app.selected_entry(), Some(3001));
    let shown = draw(&mut app, &mut terminal);

    older_rows_come_in(&mut app);

    assert!(app.history.has_unmeasured_prefix());
    assert_eq!(draw(&mut app, &mut terminal), shown);
}

/// The first `line N` in view.
fn first_line(rows: &[String]) -> usize {
    let number = rows.iter().find_map(|row| {
        let (_, rest) = row.split_once("line ")?;
        rest.split(' ').next()?.parse().ok()
    });
    number.unwrap_or_else(|| panic!("no line in {rows:#?}"))
}

// Covers: a new width measures from the end again, but the part of a message
// at the top of a view scrolled up stays there, though it has another number
// of rows, also as older rows come in after, and with the keyboard on a code
// block above the view.
// Owner: pure placement.
#[test]
fn a_new_width_keeps_the_message_in_view() {
    for (width, block_selected) in [(50, false), (120, false), (50, true), (120, true)] {
        let (mut app, mut terminal) = long_transcript(3000);
        let long: String = (0..200)
            .map(|line| format!("line {line} {}\n\n", "word ".repeat(18)))
            .collect();
        app.insert_entry(&Entry::Assistant(
            format!("```text\na block\n```\n\n{long}").into(),
        ));
        draw(&mut app, &mut terminal);
        let page = if block_selected {
            app.select_card(&mut terminal).unwrap();
            KeyCode::PageDown
        } else {
            KeyCode::PageUp
        };
        for _ in 0..12 {
            press(&mut app, &mut terminal, page, KeyModifiers::NONE);
            draw(&mut app, &mut terminal);
        }
        assert_eq!(app.selected_entry().is_some(), block_selected);
        let before = first_line(&draw(&mut app, &mut terminal));

        terminal.backend_mut().resize(width, 24);
        let shown = draw(&mut app, &mut terminal);

        let after = first_line(&shown);
        assert!(before.abs_diff(after) <= 2, "{width}: {before} to {after}");
        assert!(app.history.has_unmeasured_prefix());
        let settings = app.frame_context(Rect::new(0, 0, width, 24)).settings;
        app.measure_older_rows(settings, |_, added| added >= 24);
        assert_eq!(draw(&mut app, &mut terminal), shown, "{width}");
    }
}

// Covers: a new width while a card below a long message is selected isn't taken
// for scrolling, so leaving the cards follows the end again.
// Owner: pure placement.
#[test]
fn a_new_width_does_not_let_go_of_the_end() {
    let (mut app, mut terminal) = long_transcript(3000);
    app.insert_entry(&Entry::User("a long message ".repeat(200)));
    app.insert_entry(&Entry::Assistant("```text\na block\n```".into()));
    draw(&mut app, &mut terminal);
    app.select_card(&mut terminal).unwrap();
    // A held view, as after going to a card, at the end.
    let ctx = app.frame_context(Rect::new(0, 0, 80, 24));
    let height = usize::from(ctx.layout.history_content.height);
    app.history.scroll_chrome_mut().hold_top_line(
        ctx.history_len,
        height,
        ctx.history_len - height,
    );
    draw(&mut app, &mut terminal);

    terminal.backend_mut().resize(50, 24);
    draw(&mut app, &mut terminal);
    app.leave_cards();

    assert_eq!(app.history.scroll(), HistoryScroll::Bottom);
}

// Covers: the same session sent again leaves a view scrolled up where it was,
// whether or not all its rows were measured.
// Owner: pure placement; a PTY may draw between the two.
#[test]
fn a_replay_keeps_the_view() {
    for all_measured in [true, false] {
        let (mut app, mut terminal) = long_transcript(3000);
        draw(&mut app, &mut terminal);
        while all_measured && app.history.has_unmeasured_prefix() {
            older_rows_come_in(&mut app);
        }
        press(&mut app, &mut terminal, KeyCode::PageUp, KeyModifiers::NONE);
        let shown = draw(&mut app, &mut terminal);
        assert_eq!(app.history.has_unmeasured_prefix(), !all_measured);

        let entries = app.history.entries().to_vec();
        app.set_history_entries(Vec::new());
        for entry in &entries {
            app.insert_entry(entry);
        }

        let after = draw(&mut app, &mut terminal);
        assert_eq!(after, shown, "all measured: {all_measured}");
    }
}

// Covers: a view in the running cards stays there when every row is measured
// again.
// Owner: pure placement.
#[test]
fn a_view_in_the_running_cards_stays() {
    let (mut app, mut terminal) = long_transcript(3000);
    let mut card = ToolCard::new(
        ToolCardStatus::Running,
        ToolFamily::Default,
        ToolHeader::shell("$", Some("running".into())),
    );
    card.body = ToolBody::Lines((0..80).map(|row| format!("line {row}")).collect());
    app.info.runtime.max_tool_output_lines = 100;
    app.turn.tool_started(rho_sdk::ToolCallId::new(), card);
    draw(&mut app, &mut terminal);
    press(&mut app, &mut terminal, KeyCode::PageUp, KeyModifiers::NONE);
    let shown = draw(&mut app, &mut terminal);

    app.insert_entry(&Entry::Notice("came in".into()));
    app.history.invalidate_from(0);

    let after = draw(&mut app, &mut terminal);
    assert_eq!(
        first_line(&after).abs_diff(first_line(&shown)),
        2,
        "{after:#?}"
    );
    assert!(app.history.has_unmeasured_prefix());
}

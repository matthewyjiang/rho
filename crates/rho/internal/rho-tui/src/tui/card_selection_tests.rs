use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, Terminal};
use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFamily, ToolHeader};

use super::*;
use crate::tui::{tests::test_app, ToolEntry};

type TestTerminal = Terminal<TestBackend>;

fn output(name: &str, rows: usize) -> ToolCard {
    let mut card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::Default,
        ToolHeader::shell("$", Some(name.to_owned())),
    );
    card.body = ToolBody::Lines((1..=rows).map(|row| format!("{name} {row}")).collect());
    card
}

fn press(app: &mut App, terminal: &mut TestTerminal, code: KeyCode) {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    assert!(app.handle_card_key(key, terminal).unwrap());
    draw(app, terminal);
}

fn draw(app: &mut App, terminal: &mut TestTerminal) {
    terminal.draw(|frame| app.draw(frame)).unwrap();
}

/// Row and text of the first marked row on screen.
fn marked(terminal: &TestTerminal) -> Option<(u16, String)> {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .find(|y| buffer[(0, *y)].symbol() == MARK)
        .map(|y| {
            let text: String = (1..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            (y, text.trim().to_owned())
        })
}

// Covers: the selected card keeps its screen row, and stays selected, while
// it grows, while a card above it grows, once it ends before that one and so
// moves above it, and while text comes in below.
// Owner: pure placement; a PTY cannot tell the frames between these events
// apart.
#[test]
fn the_selected_card_stays_in_place_while_the_turn_goes_on() {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    for turn in 0..10 {
        app.insert_entry(&Entry::User(format!("message {turn}")));
        app.insert_entry(&Entry::Tool(ToolEntry::new(
            output("done", 20),
            false,
            None,
            None,
        )));
    }
    let (above, selected) = (ToolCallId::new(), ToolCallId::new());
    app.chat.tools.started(above.clone(), output("above", 1));
    app.chat
        .tools
        .started(selected.clone(), output("selected", 2));
    draw(&mut app, &mut terminal);
    app.select_card(&mut terminal).unwrap();
    draw(&mut app, &mut terminal);
    let place = marked(&terminal).unwrap();
    assert!(place.1.contains("selected"), "{place:?}");

    app.chat
        .tools
        .updated(selected.clone(), output("selected", 30));
    draw(&mut app, &mut terminal);
    assert_eq!(marked(&terminal).as_ref(), Some(&place), "it grows");

    app.chat.tools.updated(above.clone(), output("above", 6));
    draw(&mut app, &mut terminal);
    assert_eq!(marked(&terminal).as_ref(), Some(&place), "one above grows");

    app.card_finished(&selected);
    app.chat.tools.finished(&selected);
    app.insert_entry(&Entry::Tool(ToolEntry::new(
        output("selected", 30),
        false,
        None,
        None,
    )));
    draw(&mut app, &mut terminal);
    assert_eq!(marked(&terminal).as_ref(), Some(&place), "it ends");

    app.insert_entry(&Entry::Notice("more\n".repeat(40)));
    draw(&mut app, &mut terminal);
    assert_eq!(marked(&terminal).as_ref(), Some(&place), "text below");
}

// Covers: with the view at the end, a card that ends shorter, the selected
// one or one above it, doesn't let go of the selected card, which then grows
// in place.
// Owner: pure placement.
#[test]
fn a_card_that_shrinks_at_the_end_does_not_let_go() {
    for shrinks_above in [true, false] {
        let mut app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for turn in 0..20 {
            app.insert_entry(&Entry::User(format!("message {turn}")));
        }
        let (above, selected) = (ToolCallId::new(), ToolCallId::new());
        app.chat.tools.started(above.clone(), output("above", 5));
        app.chat
            .tools
            .started(selected.clone(), output("selected", 5));
        draw(&mut app, &mut terminal);
        app.select_card(&mut terminal).unwrap();
        draw(&mut app, &mut terminal);

        let (shrinks, name) = if shrinks_above {
            (above, "above")
        } else {
            (selected.clone(), "selected")
        };
        app.chat.tools.updated(shrinks, output(name, 1));
        draw(&mut app, &mut terminal);
        let place = marked(&terminal);
        app.chat.tools.updated(selected, output("selected", 7));
        draw(&mut app, &mut terminal);

        assert!(place.is_some(), "{name} shrinks");
        assert_eq!(marked(&terminal), place, "{name} shrinks");
    }
}

// Covers: a wider window, which wraps the transcript into fewer rows, doesn't
// let go of the selected card.
// Owner: pure placement.
#[test]
fn a_wider_window_does_not_let_go_of_the_selected_card() {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(40, 24)).unwrap();
    for turn in 0..20 {
        app.insert_entry(&Entry::User(format!("message {turn} ").repeat(12)));
    }
    let selected = ToolCallId::new();
    app.chat
        .tools
        .started(selected.clone(), output("selected", 2));
    draw(&mut app, &mut terminal);
    app.select_card(&mut terminal).unwrap();
    draw(&mut app, &mut terminal);

    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    app.clamp_history_scroll_for_terminal(&mut terminal)
        .unwrap();
    draw(&mut app, &mut terminal);
    let place = marked(&terminal);
    app.chat.tools.updated(selected, output("selected", 7));
    draw(&mut app, &mut terminal);

    assert!(place.is_some());
    assert_eq!(marked(&terminal), place);
}

// Covers: going up from a code block reaches a tool card many screens above,
// and opening it there closes the open one above it without moving it.
// Owner: pure placement across a long transcript.
#[test]
fn a_card_far_above_opens_in_place() {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    for (name, expanded) in [("oldest", true), ("older", false)] {
        app.insert_entry(&Entry::Tool(ToolEntry::new(
            output(name, 40),
            expanded,
            None,
            None,
        )));
    }
    for turn in 0..100 {
        app.insert_entry(&Entry::User(format!("message {turn}")));
    }
    app.insert_entry(&Entry::Assistant("```text\nlast block\n```".into()));
    draw(&mut app, &mut terminal);

    app.select_card(&mut terminal).unwrap();
    draw(&mut app, &mut terminal);
    let block = marked(&terminal).unwrap();
    assert!(block.1.contains("COPY"), "{block:?}");

    press(&mut app, &mut terminal, KeyCode::Up);
    let older = marked(&terminal).unwrap();
    assert!(older.1.contains("older"), "{older:?}");

    press(&mut app, &mut terminal, KeyCode::Enter);
    assert_eq!(marked(&terminal), Some(older));
    let expanded: Vec<bool> = app.chat.entries()[..2]
        .iter()
        .map(|entry| matches!(entry, Entry::Tool(tool) if tool.expanded))
        .collect();
    assert_eq!(expanded, [false, true]);
}

// Covers: a view that gets shorter, as when a question opens, keeps the
// selected card on screen, so no key acts on a card out of sight.
// Owner: pure placement.
#[test]
fn a_shorter_view_keeps_the_selected_card_on_screen() {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    for turn in 0..20 {
        app.insert_entry(&Entry::User(format!("message {turn}")));
    }
    app.insert_entry(&Entry::Tool(ToolEntry::new(
        output("last", 2),
        false,
        None,
        None,
    )));
    app.select_card(&mut terminal).unwrap();
    draw(&mut app, &mut terminal);
    let (row, _) = marked(&terminal).unwrap();
    assert!(row >= 12, "the card starts low on the screen: {row}");

    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    draw(&mut app, &mut terminal);

    let (_, text) = marked(&terminal).unwrap();
    assert!(text.contains("last"), "{text}");
}

// Covers: leaving the cards follows the end again when the person was there,
// though rows came in since, and not once they scrolled away or opened a card
// to read it.
// Owner: pure scroll policy.
#[test]
fn leaving_the_cards_follows_the_end_unless_the_person_left_it() {
    type Act = fn(&mut App, &mut TestTerminal);
    let cases: [(&str, Act, bool); 3] = [
        ("nothing", |_, _| {}, true),
        (
            "scrolls up",
            |app, _| app.chat.scroll_chrome_mut().scroll_by(200, 10, -5),
            false,
        ),
        (
            "opens the card",
            |app, terminal| press(app, terminal, KeyCode::Enter),
            false,
        ),
    ];
    for (name, act, follows) in cases {
        let mut app = test_app();
        // Its activity line takes rows only while the view follows the end.
        app.turn.enter_provider_turn();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for turn in 0..30 {
            app.insert_entry(&Entry::User(format!("message {turn}")));
        }
        app.insert_entry(&Entry::Tool(ToolEntry::new(
            output("last", 60),
            false,
            None,
            None,
        )));
        draw(&mut app, &mut terminal);
        app.select_card(&mut terminal).unwrap();
        draw(&mut app, &mut terminal);

        act(&mut app, &mut terminal);
        app.insert_entry(&Entry::Notice("more\n".repeat(40)));
        draw(&mut app, &mut terminal);
        press(&mut app, &mut terminal, KeyCode::Esc);

        assert_eq!(
            app.chat.scroll() == HistoryScroll::Bottom,
            follows,
            "{name}"
        );
    }
}

// Covers: going down to a code block below the view shows its code, not only
// its header on the last row.
// Owner: pure placement.
#[test]
fn a_code_block_below_the_view_shows_with_its_code() {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    app.insert_entry(&Entry::Tool(ToolEntry::new(
        output("tool", 2),
        false,
        None,
        None,
    )));
    app.insert_entry(&Entry::Notice("more\n".repeat(30)));
    app.insert_entry(&Entry::Assistant("```text\nthe code\n```".into()));
    app.insert_entry(&Entry::Notice("more\n".repeat(30)));
    draw(&mut app, &mut terminal);
    app.chat
        .scroll_chrome_mut()
        .restore(HistoryScroll::Manual { top_line: 0 });
    app.select_card(&mut terminal).unwrap();
    draw(&mut app, &mut terminal);
    press(&mut app, &mut terminal, KeyCode::Down);

    let (row, header) = marked(&terminal).unwrap();
    assert!(header.contains("COPY"), "{header}");
    let buffer = terminal.backend().buffer();
    let below: String = (0..80).map(|x| buffer[(x, row + 1)].symbol()).collect();
    assert!(below.contains("the code"), "{below}");
}

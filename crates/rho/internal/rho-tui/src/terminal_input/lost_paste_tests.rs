use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use pretty_assertions::assert_eq;

use super::*;

fn mouse_move() -> Event {
    Event::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: 1,
        row: 1,
        modifiers: KeyModifiers::NONE,
    })
}

/// What the terminal reports, or `Pause` for nothing until the deadline.
enum Input {
    Event(Event),
    Pause,
}
use Input::Pause;

fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn plain(code: KeyCode) -> Event {
    key(code, KeyModifiers::NONE)
}

fn keys(text: &str) -> impl Iterator<Item = Input> + '_ {
    text.chars()
        .map(|ch| Input::Event(plain(KeyCode::Char(ch))))
}

fn events(events: impl IntoIterator<Item = Event>) -> impl Iterator<Item = Input> {
    events.into_iter().map(Input::Event)
}

fn esc() -> impl Iterator<Item = Input> {
    events([plain(KeyCode::Esc)])
}

fn typed_out(text: &str) -> Vec<Event> {
    text.chars().map(|ch| plain(KeyCode::Char(ch))).collect()
}

fn run(input: impl Iterator<Item = Input>) -> Vec<Event> {
    let mut lost = LostPaste::default();
    for input in input {
        match input {
            Input::Event(event) => lost.push(event),
            Pause => {
                if lost.deadline(Instant::now()).is_some() {
                    lost.pause();
                }
            }
        }
    }
    std::iter::from_fn(|| lost.pop()).collect()
}

// Covers: nothing pasted reaches the app as a key or a click, whatever keys
// crossterm made of it, and events that are not part of the paste survive it.
// Owner: terminal input decoding; the PTY scenario covers the raw bytes.
#[test]
fn keys_after_a_lost_opening_become_one_paste() {
    let pasted = esc()
        .chain(keys("[200~a"))
        .chain(events([
            plain(KeyCode::Enter),
            key(KeyCode::Char('j'), KeyModifiers::CONTROL),
            plain(KeyCode::Tab),
            plain(KeyCode::Backspace),
            plain(KeyCode::Esc),
            key(KeyCode::Char('B'), KeyModifiers::SHIFT),
            key(KeyCode::Char('x'), KeyModifiers::ALT),
            key(KeyCode::Char(' '), KeyModifiers::CONTROL),
            key(KeyCode::Char('7'), KeyModifiers::CONTROL),
            plain(KeyCode::Up),
            mouse_move(),
            Event::Resize(80, 24),
            plain(KeyCode::Char('é')),
        ]))
        .chain([Pause])
        .chain(keys("y"));

    assert_eq!(
        run(pasted),
        vec![
            plain(KeyCode::Esc),
            Event::Resize(80, 24),
            Event::Paste("a\r\n\t\x7f\x1bB\x1bx\0\x1fé".into()),
            plain(KeyCode::Char('y')),
        ]
    );
}

// Covers: typed text that resembles the opening is not taken for a paste, no
// key held back while comparing is lost or reordered, and input after the end
// of a lost paste is not part of it.
// Owner: terminal input decoding
#[test]
fn input_around_a_lost_paste_passes_unchanged() {
    let esc_then = |text: &str| [vec![plain(KeyCode::Esc)], typed_out(text)].concat();
    let cases: Vec<(&str, Vec<Input>, Vec<Event>)> = vec![
        (
            "typed without Esc",
            keys("[200~a").collect(),
            typed_out("[200~a"),
        ),
        (
            "typed after a pause",
            esc().chain([Pause]).chain(keys("[200~a")).collect(),
            esc_then("[200~a"),
        ),
        (
            "pause within the opening",
            esc()
                .chain(keys("[20"))
                .chain([Pause])
                .chain(keys("0~a"))
                .collect(),
            esc_then("[200~a"),
        ),
        (
            "another sequence",
            esc().chain(keys("[201~")).collect(),
            esc_then("[201~"),
        ),
        (
            "double Esc",
            esc().chain(esc()).collect(),
            vec![plain(KeyCode::Esc), plain(KeyCode::Esc)],
        ),
        (
            "ordinary paste after Esc",
            esc().chain(events([Event::Paste("a\rb".into())])).collect(),
            vec![plain(KeyCode::Esc), Event::Paste("a\rb".into())],
        ),
        (
            "closing split from its ESC ends the paste",
            esc()
                .chain(keys("[200~a"))
                .chain(esc())
                .chain(keys("[201~y"))
                .collect(),
            vec![
                plain(KeyCode::Esc),
                Event::Paste("a".into()),
                plain(KeyCode::Char('y')),
            ],
        ),
        (
            "ordinary paste after a lost one",
            esc()
                .chain(keys("[200~a"))
                .chain(events([Event::Paste("b".into())]))
                .collect(),
            vec![
                plain(KeyCode::Esc),
                Event::Paste("a".into()),
                Event::Paste("b".into()),
            ],
        ),
    ];
    for (case, input, expected) in cases {
        assert_eq!(run(input.into_iter()), expected, "{case}");
    }
}

// Covers: a busy app does not cut a paste in two, and a moving mouse does not
// keep it open. Only time spent listening counts as a pause, and it runs on
// when another task or an event outside the paste interrupts the wait.
// Owner: terminal input decoding
#[test]
fn a_pause_is_counted_from_when_someone_listens() {
    let mut lost = LostPaste::default();
    let start = Instant::now();
    lost.push(plain(KeyCode::Esc));
    for event in typed_out("[200~") {
        lost.push(event);
    }
    let listening = start + Duration::from_secs(2);
    let deadline = lost.deadline(listening);

    assert_eq!(deadline, Some(listening + PASTE_GAP));
    assert_eq!(lost.deadline(listening + PASTE_GAP / 2), deadline);
    lost.push(mouse_move());
    assert_eq!(lost.deadline(listening + PASTE_GAP / 2), deadline);
    lost.push(plain(KeyCode::Char('a')));
    let later = listening + PASTE_GAP / 2;
    assert_eq!(lost.deadline(later), Some(later + PASTE_GAP));

    // Handling an event of its own, such as a redraw, is time spent elsewhere.
    lost.push(Event::Resize(80, 24));
    while lost.pop().is_some() {}
    let redrawn = later + PASTE_GAP * 2;
    assert_eq!(lost.deadline(redrawn), Some(redrawn + PASTE_GAP));
}

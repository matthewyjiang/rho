use std::borrow::Cow;

use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, Terminal};

use super::*;
use crate::tui::tests::test_app;

/// Checks a panel's table in the state it is in: no key has two meanings,
/// none takes a key the host gives every panel, and each click is on an
/// action that has a key.
pub(in crate::tui) fn assert_one_meaning_per_key<P: Panel>(panel: P, tabs: usize) -> P {
    let mut docked = Docked {
        panel,
        clicks: Hits::default(),
        keys: None,
        pressed: None,
    };
    let typing = docked.panel.typing();
    let codes: Vec<_> = docked
        .rows()
        .flat_map(|row| row.keys.iter().map(|(code, _)| *code))
        .collect();
    for code in codes {
        let meanings = pressed(docked.rows(), code)
            .filter(|action| !typing.takes(code) && docked.panel.offers(*action))
            .count();
        assert!(meanings <= 1, "{code:?} has {meanings} meanings");
        // Esc steps back inside the panel before it leaves it.
        let shared = code != KeyCode::Esc && pressed(docked.host_rows(tabs), code).next().is_some();
        assert!(!shared || meanings == 0, "{code:?} is the host's");
    }
    let area = Rect::new(0, 0, 50, 30);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    terminal
        .draw(|frame| {
            let dock = Dock {
                tabs: &[(PanelId(0), "Panel")],
                active: PanelId(0),
                focused: true,
                pointer: None,
                now: Instant::now(),
            };
            docked.draw(frame, area, dock);
        })
        .unwrap();
    for at in area.positions() {
        if let Some(click) = docked.clicks.at(at) {
            let has_key = docked
                .rows()
                .any(|row| row.keys.iter().any(|(_, action)| *action == click.action));
            assert!(has_key, "the click at {at} has no key");
        }
    }
    docked.panel
}

/// `panel` after `code` went through its table, as when it is docked.
pub(in crate::tui) fn pressing<P: Panel>(panel: P, code: KeyCode) -> P {
    let mut docked = Docked {
        panel,
        clicks: Hits::default(),
        keys: None,
        pressed: None,
    };
    docked.key(KeyEvent::new(code, KeyModifiers::NONE), /*tabs*/ 1);
    docked.panel
}

/// A panel as an extension may bring one: its keys and texts are read as it
/// opens, none is known here.
struct Builds {
    sections: Vec<Section<Do>>,
    chosen: usize,
    started: usize,
    focus_lost: usize,
    scroll: Scroll,
}

impl Builds {
    fn from_script(script: &str) -> Self {
        let rows = script.lines().map(|line| {
            let (key, text) = line.split_once(' ').unwrap();
            let (key, action) = match key {
                "down" => (KeyCode::Down, Do::Next),
                letter => (KeyCode::Char(letter.parse().unwrap()), Do::Start),
            };
            let rank = if action == Do::Start { 5 } else { 0 };
            Row::new([(key, action)], text.to_owned()).in_footer(rank)
        });
        Self {
            sections: vec![Section::new("Builds".to_owned(), rows.collect::<Vec<_>>())],
            chosen: 0,
            started: 0,
            focus_lost: 0,
            scroll: Scroll::default(),
        }
    }
}

const SCRIPT: &str = "down next build\nb build";

#[derive(Clone, Copy, PartialEq)]
enum Do {
    Next,
    Start,
}

impl View for Builds {
    fn left(&mut self) {
        self.focus_lost += 1;
    }

    fn scroll(&mut self, _at: Position) -> &mut Scroll {
        &mut self.scroll
    }
}

impl Panel for Builds {
    type Action = Do;
    type Row = usize;

    fn sections(&self) -> &[Section<Do>] {
        &self.sections
    }

    fn offers(&self, action: Do) -> bool {
        // One build at a time.
        action != Do::Start || self.started == 0
    }

    fn act(&mut self, action: Offered<Do>) -> Then {
        match action.action() {
            Do::Next => self.chosen += 1,
            Do::Start => self.started += 1,
        }
        None
    }

    fn select(&mut self, row: usize) -> bool {
        self.chosen = row;
        true
    }

    fn draw(&mut self, frame: &mut Frame<'_>, pane: &mut Pane, paint: Paint<'_, Self>) {
        for (row, name) in ["rho", "rho-ui"].into_iter().enumerate() {
            let click = Click {
                row: Some(row),
                action: Do::Start,
            };
            let hover = Theme::list_hover();
            pane.row(
                frame,
                row,
                name.into(),
                Some((&mut *paint.clicks, click, hover)),
            );
        }
    }
}

fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    assert!(
        app.handle_dock_key(KeyEvent::new(code, modifiers)),
        "{code:?}"
    );
}

fn screen(app: &mut App, terminal: &mut Terminal<TestBackend>) -> Vec<String> {
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let rows = buffer.area.rows();
    rows.map(|row| row.positions().map(|at| buffer[at].symbol()).collect())
        .collect()
}

// Covers: a panel that only registers itself gets its tab, footer, `?` list,
// keys and clicks, its side's toggle reopens it, and the general help never
// names any panel.
// Owner: side panel host.
#[test]
fn a_made_up_panel_needs_only_its_own_definition() {
    let mut app = test_app();
    app.panels.register(Kind {
        name: Cow::Borrowed("Builds"),
        side: Side::Right,
        open: |_| docked(Builds::from_script(SCRIPT)),
    });
    let mut terminal = Terminal::new(TestBackend::new(148, 37)).unwrap();
    let alt_j = (KeyCode::Char('j'), KeyModifiers::ALT);
    let plain = KeyModifiers::NONE;
    let shows = |rows: &[String], text: &str| rows.iter().any(|row| row.contains(text));

    press(&mut app, alt_j.0, alt_j.1);
    press(&mut app, KeyCode::Left, plain);
    let rows = screen(&mut app, &mut terminal);
    assert!(
        rows[1].contains("Background") && rows[1].contains("Builds"),
        "{rows:#?}"
    );
    for hint in ["b build", "q close panel", "? all keys"] {
        assert!(shows(&rows, hint), "{hint}: {rows:#?}");
    }

    press(&mut app, KeyCode::Char('?'), plain);
    let rows = screen(&mut app, &mut terminal);
    for (key, text) in [("↓", "next build"), ("b", "build"), ("q", "Close panel")] {
        let listed = |row: &String| row.contains(&format!(" {key} ")) && row.contains(text);
        assert!(rows.iter().any(listed), "{key} {text}: {rows:#?}");
    }
    press(&mut app, KeyCode::Esc, plain);
    press(&mut app, KeyCode::Down, plain);

    // The click selects its row and builds; `b` is then off.
    let rows = screen(&mut app, &mut terminal);
    let y = rows.iter().position(|row| row.contains("rho-ui")).unwrap();
    let down = crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left);
    let x = rows[y].split("rho-ui").next().unwrap().chars().count();
    app.handle_mouse_event(down, x as u16, y as u16, &mut terminal)
        .unwrap();
    press(&mut app, KeyCode::Char('b'), plain);
    let builds = app.window.docked::<Builds>().unwrap();
    assert_eq!((builds.chosen, builds.started), (1, 1));

    // Closed and opened again, and gone to from the chat.
    press(&mut app, alt_j.0, alt_j.1);
    assert!(app.window.docked::<Builds>().is_none());
    press(&mut app, alt_j.0, alt_j.1);
    press(&mut app, KeyCode::Esc, plain);
    assert!(app.message_focused());
    press(&mut app, alt_j.0, alt_j.1);
    assert!(app.window.docked::<Builds>().is_some() && !app.message_focused());

    let help = crate::tui::help_picker::help_picker(&app.info.runtime.keybindings);
    for side in Side::BOTH {
        for (_, name) in app.panels.on(side) {
            let names = |text: &str| text.contains(name);
            assert!(
                !help.items.iter().any(|item| names(&format!("{item:?}"))),
                "the general help names {name}"
            );
        }
    }
    assert_one_meaning_per_key(Builds::from_script(SCRIPT), /*tabs*/ 3);
}

// Covers: going from one side straight to the other tells the panel left
// behind, so that Sessions doesn't keep its letters as commands.
// Owner: side panel host.
#[test]
fn a_panel_learns_that_the_other_side_took_the_keyboard() {
    let mut app = test_app();
    app.panels.register(Kind {
        name: Cow::Borrowed("Builds"),
        side: Side::Left,
        open: |_| docked(Builds::from_script(SCRIPT)),
    });
    app.toggle_panel("Builds");
    for (times, opens) in [(1, "a closed panel"), (2, "an open one")] {
        press(&mut app, KeyCode::Char('j'), KeyModifiers::ALT);
        let builds = app.window.docked::<Builds>().unwrap();
        assert_eq!(builds.focus_lost, times, "to {opens}");
        press(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    }
}

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use rho_a2ui::{Catalog, Express};
use rho_sdk::ToolCallId;

use super::*;
use crate::tui::{
    feed_image::DEFAULT_IMAGE_HEIGHT,
    surface::{render::surface_layout, tree::Button, SurfaceFocus, SurfaceView},
    tests::test_app,
    App,
};

/// An app that shows the surface `express` writes, with the keyboard on its
/// first control.
fn shown(express: &str) -> App {
    let mut app = test_app();
    call(&mut app, "first", express);
    app.handle_surface_focus_chord(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::ALT));
    app
}

fn call(app: &mut App, id: &str, express: &str) {
    let messages = Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()])
        .unwrap()
        .compile(express, "s")
        .unwrap();
    let id = ToolCallId::from_string(id).unwrap();
    app.show_surface(id, "s".into(), &messages, /*replayed*/ false);
}

async fn press(app: &mut App, keys: impl IntoIterator<Item = KeyCode>) {
    for code in keys {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        assert!(app.handle_surface_key(key).await, "{code:?}");
    }
}

async fn type_text(app: &mut App, text: &str) {
    press(app, text.chars().map(KeyCode::Char)).await;
}

fn view(app: &App) -> &SurfaceView {
    app.surfaces.view(app.history.entries(), "s").unwrap()
}

/// The component the keyboard is on.
fn focused(app: &App) -> Option<&str> {
    let (_, stop) = app.surfaces.focus.place()?;
    let stop = view(app).tree.focusables.get(stop)?;
    Some(&stop.target.component)
}

/// What the surface draws between its left and right rails.
fn drawn(app: &App, width: usize) -> Vec<String> {
    let layout = surface_layout(view(app), width, DEFAULT_IMAGE_HEIGHT);
    let lines = layout.lines.into_iter();
    lines
        .map(|line| line.to_string())
        .filter_map(|line| Some(line.strip_prefix('│')?.strip_suffix('│')?.to_owned()))
        .collect()
}

/// A list of `count` rows, where `row` writes the row at an index.
fn list(count: usize, row: impl Fn(usize) -> String) -> String {
    let ids: Vec<String> = (0..count).map(|at| format!("r{at}")).collect();
    let rows: Vec<String> = (0..count)
        .map(|at| format!("r{at} = {}", row(at)))
        .collect();
    let (ids, rows) = (ids.join(", "), rows.join("\n"));
    format!("root = Column([Text(\"Rows\"), rows])\nrows = List([{ids}])\n{rows}")
}

fn section(at: usize) -> String {
    let press = if at == 17 {
        "Restore everything"
    } else {
        "Keep"
    };
    format!(
        r#"Collapsible("branch-{at}", Column([Text("Details of {at}"), Text("Line two")]), actions=[Button(Text("{press}"), action=Event("keep"))])"#
    )
}

// Covers: only a long vertical list is searched, and never one that takes
// input, where a search could hide a question that is still open.
// Owner: pure model
#[test]
fn a_long_vertical_list_without_inputs_gets_a_search() {
    let texts = |count| list(count, |at| format!("Text(\"row {at}\")"));
    let mixed = |last: &str| {
        list(20, |at| match at {
            19 => last.to_owned(),
            at => format!("Text(\"row {at}\")"),
        })
    };
    let template = |count: usize| {
        let items: Vec<String> = (0..count).map(|at| format!("{{t: \"{at}\"}}")).collect();
        let items = items.join(", ");
        format!("$/items = [{items}]\nroot = List(_template($/items, row))\nrow = Text($t)")
    };
    let cases = [
        ("20 rows", texts(20), true),
        ("19 rows", texts(19), false),
        ("20 from data", template(20), true),
        ("19 from data", template(19), false),
        ("19 rows and a divider", mixed("Divider()"), false),
        ("a button", mixed(&section(19)), true),
        ("a column", texts(20).replace("List([", "Column(["), false),
        (
            "horizontal",
            texts(20).replace("r19])", "r19], direction=\"horizontal\")"),
            false,
        ),
        (
            "an input in closed content",
            mixed(r#"Collapsible("Notify?", CheckBox("Email", $/email))"#),
            false,
        ),
    ];
    for (name, express, searched) in cases {
        let app = shown(&express);
        assert_eq!(!view(&app).tree.lists.is_empty(), searched, "{name}");
    }
}

// Covers: a search finds every row whose words match, wherever the row says
// them, in the agent's order, and nothing by what the row doesn't show.
// Owner: pure model
#[tokio::test]
async fn a_search_finds_what_rows_say() {
    let express = list(20, |at| {
        match at {
        3 => r#"Collapsible("Parser", Text("Drops a **blank** line"), icon="error")"#.to_owned(),
        5 => r#"Collapsible("Router", Text("Parser input"), actions=[Button(Text("Retry"), action=Event("retry"))])"#.to_owned(),
        7 => r#"Tabs([{title: "Summary", child: Text("One")}, {title: "Log", child: Text("Panic")}])"#.to_owned(),
        9 => r#"Image("https://cdn.example.org/chart.png", "Load by hour")"#.to_owned(),
        at => format!("Text(\"row {at}\")"),
    }
    });
    let cases: [(&str, &[usize]); 9] = [
        ("PARSER", &[3, 5]),
        ("line parser", &[3]),
        ("  parser   retry ", &[5]),
        ("panic", &[7]),
        ("log", &[7]),
        ("hour", &[9]),
        ("example.org", &[]),
        ("error", &[]),
        ("row 11", &[11]),
    ];
    for (typed, rows) in cases {
        let mut app = shown(&express);
        type_text(&mut app, typed).await;
        assert_eq!(view(&app).searches[0].rows, rows, "{typed:?}");
    }
    let mut app = shown(&express);
    assert!(app.paste_into_surface("par\u{1b}ser\nretry"));
    assert_eq!(view(&app).searches[0].rows, [5], "pasted");
}

// Covers: a search only hides rows. What was open or answered in one is so
// again once it is back, and the keyboard never stops in a hidden row.
// Owner: reader's state across a search
#[tokio::test]
async fn a_hidden_row_keeps_what_was_open_and_answered() {
    let mut app = shown(&list(20, section));
    press(&mut app, [KeyCode::Tab, KeyCode::Enter]).await;
    let [group, button] = [1, 2].map(|stop| view(&app).tree.focusables[stop].target.clone());
    app.surfaces.store.answered("s", group, button);
    press(&mut app, [KeyCode::Up]).await;
    let before = (view(&app).tree.clone(), drawn(&app, 80));
    assert_eq!(
        before.0.focusables[1..3]
            .iter()
            .map(|stop| stop.control.clone())
            .collect::<Vec<_>>(),
        [
            Control::Collapsible { open: true },
            Control::Button(Button::Sent)
        ]
    );

    type_text(&mut app, "branch-17").await;
    let mut stops = Vec::new();
    for _ in 0..3 {
        press(&mut app, [KeyCode::Tab]).await;
        stops.push(focused(&app).unwrap().to_owned());
    }
    assert_eq!(stops[0], "r17");
    assert_eq!(stops[2], "rows");
    press(&mut app, [KeyCode::Esc]).await;

    assert_eq!((view(&app).tree.clone(), drawn(&app, 80)), before);
}

// Covers: an update must keep a search, show a new row that matches, and take
// the keyboard off a row that no longer does: Enter would press what nobody
// sees.
// Owner: keyboard focus across a search and an update
#[tokio::test]
async fn an_update_keeps_the_search_and_leaves_no_keyboard_on_a_hidden_row() {
    let mut app = shown(&list(20, section));
    type_text(&mut app, "branch-17").await;
    call(&mut app, "second", r#"r4 = Text("branch-17 again")"#);
    assert_eq!(view(&app).searches[0].rows, [4, 17]);
    assert_eq!(focused(&app), Some("rows"));

    press(&mut app, [KeyCode::Tab, KeyCode::Tab]).await;
    assert_eq!(focused(&app), Some("r17"));
    call(&mut app, "third", r#"r3 = Text("branch-17 too")"#);
    assert_eq!(focused(&app), Some("r17"));
    call(
        &mut app,
        "fourth",
        r#"r17 = Collapsible("Merged", Text("Gone"))"#,
    );
    assert_eq!(view(&app).searches[0].rows, [3, 4]);
    assert!(matches!(
        app.surfaces.focus,
        SurfaceFocus::Disarmed { pressed: None }
    ));
}

// Covers: what is below a list must not jump while someone types, whatever
// matches and whatever is open, and the buttons must not move sideways.
// Owner: pure layout
#[tokio::test]
async fn typing_changes_neither_the_height_nor_the_button_block() {
    for width in [40, 80] {
        let mut app = shown(&list(60, section));
        // Open the second row, and go back to the search.
        let keys = [
            KeyCode::Tab,
            KeyCode::Tab,
            KeyCode::Tab,
            KeyCode::Enter,
            KeyCode::Up,
            KeyCode::Up,
            KeyCode::Up,
        ];
        press(&mut app, keys).await;
        let buttons = |app: &App| {
            let rows = drawn(app, width);
            let row = rows.iter().find(|row| row.contains("[ Keep")).cloned();
            row.map(|row| (row.find('['), row.find(']')))
        };
        let (height, block) = (drawn(&app, width).len(), buttons(&app));
        for typed in ["b", "ranch-1", " two", "!", ""] {
            type_text(&mut app, typed).await;
            assert_eq!(drawn(&app, width).len(), height, "{typed:?} at {width}");
            if let Some(shown) = buttons(&app) {
                assert_eq!(Some(shown), block, "{typed:?} at {width}");
            }
        }
    }
}

// Covers: the row the keyboard is on must always be in the window, whole, and
// opening it must leave its title where it was.
// Owner: pure layout
#[tokio::test]
async fn the_window_follows_the_keyboard_and_opening_moves_nothing_above() {
    let line = |app: &App, text: &str| drawn(app, 80).iter().position(|row| row.contains(text));
    let mut app = shown(&list(60, section));
    for at in 0..60 {
        press(&mut app, [KeyCode::Tab]).await;
        let title = line(&app, &format!("▸ branch-{at} "));
        assert!(title.is_some(), "row {at}: {:#?}", drawn(&app, 80));
        press(&mut app, [KeyCode::Enter]).await;
        assert_eq!(line(&app, &format!("▾ branch-{at} ")), title, "row {at}");
        assert!(line(&app, &format!("Details of {at} ")).is_some());
        let layout = surface_layout(view(&app), 80, DEFAULT_IMAGE_HEIGHT);
        let details = format!("Details of {at} ");
        let shown = &layout.lines[layout.focus.unwrap()];
        assert!(shown.iter().any(|row| row.to_string().contains(&details)));
        press(&mut app, [KeyCode::Enter, KeyCode::Tab]).await;
    }

    let modal = |at| {
        format!("Modal(Text(\"plan-{at}\"), Column([Text(\"one\"), Divider(), Text(\"two\"), Text(\"three\")]))")
    };
    let mut app = shown(&list(20, modal));
    press(&mut app, [KeyCode::Up]).await;
    let title = line(&app, "▸ plan-19 ");
    assert!(title.is_some());
    press(&mut app, [KeyCode::Enter]).await;
    assert_eq!(line(&app, "▾ plan-19 "), title);
}

// Covers: dividers between rows are no rows: not counted, no stop, and gone
// while a search is typed.
// Owner: pure layout
#[tokio::test]
async fn dividers_belong_to_the_rows_below_them() {
    let divided = list(40, |at| match at % 2 {
        0 => format!("Text(\"row {at}\")"),
        _ => "Divider()".to_owned(),
    });
    let mut app = shown(&divided);
    let rules = |app: &App| {
        drawn(app, 80)
            .iter()
            .filter(|row| row.contains("───"))
            .count()
    };
    assert_eq!(view(&app).tree.lists[0].rows.len(), 20);
    assert_eq!(view(&app).tree.focusables.len(), 21);
    assert_eq!(rules(&app), 4);
    type_text(&mut app, "row").await;
    assert_eq!(rules(&app), 0);
}

// Covers: rows past what one surface draws must be told, not matched by a
// search that then has nothing to show for them.
// Owner: pure model
#[tokio::test]
async fn rows_that_are_cut_off_are_not_found() {
    let items: Vec<String> = (0..MAX_NODES + 5)
        .map(|at| format!("{{t: \"row {at}\"}}"))
        .collect();
    let items = items.join(", ");
    let mut app = shown(&format!(
        "$/items = [{items}]\nroot = List(_template($/items, row))\nrow = Text($t)"
    ));
    // The list itself is one of what the surface draws.
    assert_eq!(view(&app).tree.lists[0].cut, 6);
    type_text(&mut app, "row 2004").await;
    assert_eq!(view(&app).searches[0].rows, Vec::<usize>::new());
}

// Covers: Enter presses the control the keyboard is on, so a list must show
// that row however the keyboard came there, not the row it remembers.
// Owner: pure layout
#[tokio::test]
async fn the_window_shows_the_row_the_keyboard_is_on() {
    let mut app = shown(&list(19, section));
    press(&mut app, [KeyCode::Tab; 31]).await;
    let button = focused(&app).map(str::to_owned);
    let ids: Vec<String> = (0..20).map(|at| format!("r{at}")).collect();
    let update = format!("rows = List([{}])\nr19 = {}", ids.join(", "), section(19));
    call(&mut app, "second", &update);
    assert_eq!(view(&app).tree.lists.len(), 1);
    assert_eq!(focused(&app).map(str::to_owned), button);
    let before = drawn(&app, 80);
    assert!(before.iter().any(|row| row.contains("branch-15 ")));
    app.leave_surface();
    assert_eq!(drawn(&app, 80), before);

    // One component in two rows, twelve rows apart.
    let mut twice = list(24, |at| format!("Text(\"row {at}\")"));
    twice = twice.replace("r2, ", "same, ").replace("r14, ", "same, ") + "\nsame = Text(\"same\")";
    let twice = twice
        .lines()
        .filter(|line| !line.starts_with("r2 =") && !line.starts_with("r14 ="))
        .collect::<Vec<_>>()
        .join("\n");
    let mut app = shown(&twice);
    press(&mut app, [KeyCode::Tab; 15]).await;
    assert!(drawn(&app, 80).iter().any(|row| row.contains("› same")));
    assert!(drawn(&app, 80).iter().any(|row| row.contains("row 13")));
}

// Covers: every row without a control shows that the keyboard is on it, or Tab
// seems to do nothing.
// Owner: pure layout
#[tokio::test]
async fn a_row_without_a_control_shows_the_keyboard() {
    let rows = [
        "Text(\"alpha\")",
        "Card(Text(\"alpha\"))",
        "Row([Card(Text(\"alpha\")), Card(Text(\"beta\"))])",
        "Row([Icon(\"error\"), Text(\"alpha\")])",
        "Row([Divider(axis=\"vertical\"), Text(\"alpha\")])",
        "Text(\"\")",
    ];
    for row in rows {
        for width in [30, 80] {
            let mut app = shown(&list(20, |_| row.to_owned()));
            press(&mut app, [KeyCode::Tab; 3]).await;
            let marks: usize = drawn(&app, width)
                .iter()
                .map(|line| line.matches('›').count())
                .sum();
            assert_eq!(marks, 1, "{row} at {width}: {:#?}", drawn(&app, width));
        }
    }
}

// Covers: clearing the search of a list that has become short must not throw
// the keyboard off the surface, where typing would go to the composer; and
// Enter without a match must not go on to whatever is past the list.
// Owner: keyboard focus of a search
#[tokio::test]
async fn the_keyboard_stays_with_a_search() {
    let mut app = shown(&list(20, section));
    type_text(&mut app, "branch-1").await;
    let ids: Vec<String> = (0..19).map(|at| format!("r{at}")).collect();
    let update = format!("rows = List([{}])", ids.join(", "));
    call(&mut app, "second", &update);
    type_text(&mut app, "!").await;
    press(&mut app, [KeyCode::Enter]).await;
    assert_eq!(focused(&app), Some("rows"));
    press(&mut app, [KeyCode::Esc, KeyCode::Tab]).await;
    assert_eq!(focused(&app), Some("r0"));
}

// Covers: an update that leaves a list without a row to show must not crash
// the terminal, nor leave the keyboard on the search that went with the rows.
// Owner: pure model
#[tokio::test]
async fn a_list_without_rows_has_no_search() {
    let first = list(20, section).replace("Text(\"Rows\")", "before")
        + "\n$/items = [{t: \"one\"}]\nbefore = Column(_template($/items, item))\nitem = Text($t)";
    // The root, `before` and the list itself take the other three.
    let items = vec!["{t: \"\"}"; MAX_NODES - 3].join(", ");
    let full = format!("$/items = [{items}]");
    let updates = [
        ("no rows", "rows = List([])"),
        ("a divider", "rows = List([r0])\nr0 = Divider()"),
        ("a surface that is full at the list", &full),
    ];
    for (name, update) in updates {
        let mut app = shown(&first);
        type_text(&mut app, "branch").await;
        assert_eq!(focused(&app), Some("rows"), "{name}");
        call(&mut app, "second", update);
        drawn(&app, 80);
        assert_eq!(view(&app).tree.lists, [], "{name}");
        assert_eq!(focused(&app), None, "{name}");
    }
}

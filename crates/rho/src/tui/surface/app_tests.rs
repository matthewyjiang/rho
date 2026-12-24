use pretty_assertions::assert_eq;

use super::*;
use crate::tui::tests::test_app;

// Covers: a date field must keep text that is not ISO 8601 out of the data
// model the agent reads, and must not refuse a real date.
// Owner: pure parser
#[test]
fn date_time_field_takes_only_iso_8601() {
    let date = FieldKind::DateTime {
        date: true,
        time: false,
    };
    let time = FieldKind::DateTime {
        date: false,
        time: true,
    };
    let both = FieldKind::DateTime {
        date: true,
        time: true,
    };
    let cases = [
        (date, "", true),
        (date, "2026-01-31", true),
        (date, "2026-02-30", false),
        (date, "2026-1-31", false),
        (date, "2026-01-31T10:00", false),
        (time, "09:30", true),
        (time, "09:30:15", true),
        (time, "24:00", false),
        (time, "9:30", false),
        (both, "2026-01-31T09:30", true),
        (both, "2026-01-31T09:30:15", true),
        (both, "2026-01-31", false),
        (FieldKind::Short, "anything", true),
    ];
    for (kind, text, allowed) in cases {
        assert_eq!(kind.problem(text).is_none(), allowed, "{kind:?} {text:?}");
    }
}

// Covers: a request that opens while a surface has the keyboard is left with
// Esc, and the message box has the keyboard then, not the surface.
// Owner: keyboard focus policy across surface and request
#[tokio::test]
async fn esc_leaves_a_request_that_interrupted_a_surface() {
    let mut app = test_app();
    app.surfaces.focus = SurfaceFocus::Navigating {
        surface: "form".into(),
        index: 0,
    };
    let prompt = crate::tui::approval::ApprovalPrompt::of_daemon_ask(&rho_protocol::ApprovalAsk {
        source: rho_protocol::ApprovalSource::BuiltInTool {
            name: "read_file".into(),
        },
        operation: rho_protocol::Operation::ReadPath {
            path: "/workspace/file".into(),
            scope: rho_protocol::PathScope::Workspace,
        },
        reason: "approval required".into(),
    });
    let (reply, _decision) = tokio::sync::oneshot::channel();
    app.open_replying_approval(prompt, reply).await;
    let drawn = std::time::Instant::now();
    app.input_ui.mark_request_drawn(drawn);

    let esc = KeyEvent::new(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.settle_request_key(esc, drawn + std::time::Duration::from_secs(1)));

    assert!(matches!(app.input_ui.composer(), ComposerMode::Input));
    assert!(!app.surfaces.has_keyboard());
    assert!(app.input_ui.request_or_composer().is_request());
}

// Covers: an answer that new data takes away under the keyboard leaves it on
// the item's row, where the Enter meant for the answer must do nothing.
// Owner: keyboard focus policy between a surface and its lists
#[tokio::test]
async fn enter_meant_for_an_answer_that_went_away_does_nothing() {
    use rho_a2ui::{Catalog, Express};
    let mut app = test_app();
    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let layout = r#"$/items = [{id: "a", title: "A", state: "failed", ask: {text: "Go?", options: ["Yes"]}}]
root = Items($/items, "title", state="state", ask="ask", details=Text("more"), answer=Event("answer"))"#;
    let show = |app: &mut App, call: &str, notation: Vec<Value>| {
        let call = ToolCallId::from_string(call).unwrap();
        app.show_surface(call, "s".into(), &notation, /*replayed*/ false);
    };
    show(&mut app, "one", notation.compile(layout, "s").unwrap());
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let on = |app: &App| {
        let (surface, index) = app.surfaces.focus.place().unwrap();
        app.surfaces.store.control(surface, index).unwrap().control
    };
    app.handle_surface_focus_chord(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::ALT));
    app.handle_surface_key(key(KeyCode::Tab)).await;
    assert!(matches!(on(&app), Control::Answer { .. }));

    let changed = notation.compile(
        r#"$/items = [{id: "a", title: "A", state: "running"}]"#,
        "s",
    );
    show(&mut app, "two", changed.unwrap());
    assert_eq!(on(&app), Control::List);
    let open = |app: &App| {
        let tree = app.surfaces.store.tree("s").unwrap();
        format!("{:?}", tree.root).contains("open: true")
    };
    app.handle_surface_key(key(KeyCode::Enter)).await;
    assert!(!open(&app));
    app.handle_surface_key(key(KeyCode::Up)).await;
    app.handle_surface_key(key(KeyCode::Down)).await;
    app.handle_surface_key(key(KeyCode::Enter)).await;
    assert!(open(&app));
}

// Covers: a held Enter must not send the draft once its button took the
// answer or is gone, and a later press or the next message must get through.
// Owner: keyboard focus policy
#[tokio::test]
async fn a_press_meant_for_a_lost_control_is_ignored_until_the_key_is_let_go() {
    use crossterm::event::KeyCode::{Char, Enter};

    let start = Instant::now();
    let answered = SurfaceFocus::Disarmed {
        pressed: Some(start),
    };
    // Each key, by its time in milliseconds, and whether it is ignored.
    type Keys<'a> = &'a [(u64, KeyCode, bool)];
    let cases: [(&str, SurfaceFocus, Keys); 4] = [
        (
            "held",
            answered.clone(),
            &[(660, Enter, true), (690, Enter, true), (1_689, Enter, true)],
        ),
        ("pressed again", answered.clone(), &[(1_000, Enter, false)]),
        (
            "gone",
            SurfaceFocus::LOST,
            &[(5_000, Enter, true), (6_000, Enter, false)],
        ),
        (
            "gone, then typed a message",
            SurfaceFocus::LOST,
            &[(5_000, Char('h'), false), (5_100, Enter, false)],
        ),
    ];
    let mut app = test_app();
    for (name, focus, keys) in cases {
        app.surfaces.focus = focus;
        for &(millis, code, ignored) in keys {
            let key = KeyEvent::new(code, KeyModifiers::NONE);
            let now = start + std::time::Duration::from_millis(millis);
            assert_eq!(
                app.ignores_stale_press(key, now),
                ignored,
                "{name} at {millis}"
            );
        }
    }
}

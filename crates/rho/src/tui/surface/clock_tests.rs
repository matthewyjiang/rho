use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, Terminal};
use rho_a2ui::{Catalog, Express};
use rho_sdk::ToolCallId;

use super::*;
use crate::tui::tests::test_app;

const HOUR: Duration = Duration::from_secs(3600);

fn show(app: &mut App, express: &str) {
    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let call = ToolCallId::from_string("call").unwrap();
    let messages = notation.compile(express, "s").unwrap();
    app.show_surface(call, "s".into(), &messages, /*replayed*/ false);
}

fn screen(app: &mut App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let cells = terminal.backend().buffer().content().iter();
    cells.map(|cell| cell.symbol()).collect()
}

// Covers: a surface left open while nothing happens must not keep saying an
// age that has passed. The idle loop has to wake for it, and the rows the
// transcript has cached have to be drawn again.
// Owner: surface clock
#[tokio::test]
async fn ages_pass_while_nothing_else_happens() {
    let mut app = test_app();
    let at = Utc::now().to_rfc3339();
    show(
        &mut app,
        &format!(
            r#"$/items = [{{id: "a", title: "Freezer", at: "{at}"}}]
root = Items($/items, "title", age="at")"#
        ),
    );
    let told = Utc::now();
    assert!(screen(&mut app).contains(" now "));
    assert!(app.event_poll_timeout(HOUR) <= Duration::from_secs(60));

    assert!(!app.tell_surface_times(told));
    assert!(app.tell_surface_times(told + TimeDelta::minutes(5)));
    assert!(screen(&mut app).contains(" 5m "));
    assert!(!app.tell_surface_times(told + TimeDelta::minutes(5)));
}

// Covers: a surface without an age must not wake an idle terminal.
// Owner: surface clock
#[tokio::test]
async fn a_surface_without_an_age_wakes_nothing() {
    for express in [
        r#"root = Text("Hello")"#,
        r#"$/items = [{id: "a", title: "Freezer"}]
root = Items($/items, "title")"#,
    ] {
        let mut app = test_app();
        show(&mut app, express);
        assert_eq!(app.surface_times_due_in(Utc::now()), None, "{express}");
    }
}

use pretty_assertions::assert_eq;
use rho_protocol::{SessionReport, SessionReportData};

use crate::tui::{tests::test_app, Entry, PanelOverlay};

/// The hooks report of a session without hooks.
fn hooks_report(enabled: bool) -> SessionReportData {
    let report = serde_json::json!({
        "type": "hooks",
        "enabled": enabled,
        "files": [],
        "hooks": [],
        "recent_activity": [],
    });
    serde_json::from_value(report).unwrap()
}

// Covers: a report's answer opens its overlay only while the person still
// waits on that report. One they asked for before another, or before
// moving on to a prompt, arrives late and must not open over what they are
// doing now (#1818).
// Owner: daemon TUI report overlays.
#[test]
fn only_the_awaited_report_opens_its_overlay() {
    let hooks = hooks_report(/*enabled*/ false);
    let opened: Vec<_> = [
        Some(SessionReport::Hooks),
        Some(SessionReport::Context),
        None,
    ]
    .into_iter()
    .map(|awaited| {
        let mut app = test_app();
        app.awaited_daemon_report = awaited;
        app.show_daemon_report(SessionReport::Hooks, Ok(hooks.clone()));
        matches!(app.window.panel(), Some(PanelOverlay::Hooks(_)))
    })
    .collect();

    assert_eq!(opened, vec![true, false, false]);
}

// Covers: why `/hooks` could not reload the hooks shows only while the
// person still waits on the hooks report it precedes, as that report's
// overlay does.
// Owner: daemon TUI report overlays.
#[test]
fn a_refused_hooks_reload_shows_with_its_awaited_report() {
    let hooks = hooks_report(/*enabled*/ true);
    let shown: Vec<_> = [Some(SessionReport::Hooks), None]
        .into_iter()
        .map(|awaited| {
            let mut app = test_app();
            app.awaited_daemon_report = awaited;
            app.show_hooks_reload(Some("blocking hooks were added".into()));
            app.show_daemon_report(SessionReport::Hooks, Ok(hooks.clone()));
            let errors = app
                .chat
                .entries()
                .iter()
                .filter(|entry| matches!(entry, Entry::Error(_)))
                .count();
            let overlay = matches!(app.window.panel(), Some(PanelOverlay::Hooks(_)));
            (errors, overlay)
        })
        .collect();

    assert_eq!(shown, vec![(1, true), (0, false)]);
}

// Covers: opening `/hooks` again on the same broken file adds no second row;
// another reason does, and so does the same one after a reload that worked.
// Owner: daemon TUI report overlays.
#[test]
fn a_refused_hooks_reload_is_said_once_until_it_changes() {
    let mut app = test_app();
    let rows: Vec<_> = [Some("a"), Some("a"), Some("b"), None, Some("b")]
        .into_iter()
        .map(|refused| {
            app.awaited_daemon_report = Some(SessionReport::Hooks);
            app.show_hooks_reload(refused.map(str::to_owned));
            app.chat.entries().len()
        })
        .collect();

    assert_eq!(rows, vec![1, 1, 2, 2, 3]);
}

// Covers: `/info`'s read of a daemon session's compaction, which the daemon
// refuses during a turn, goes again exactly when a turn ended: opened in a
// turn, refused because one began after it was sent, or refused for a turn
// that already ended before the refusal arrived. A refusal with no turn
// ended since waits and never asks in a loop.
// Owner: daemon TUI report overlays.
#[test]
fn a_busy_compaction_read_asks_again_when_a_turn_ends() {
    use super::InfoCompactionRead::{Asked, AwaitingRest, Idle};
    let asked = Asked { turn_rested: false };
    let steps = [
        super::InfoCompactionRead::opened(/*in_turn*/ true),
        super::InfoCompactionRead::opened(/*in_turn*/ false),
        AwaitingRest.turn_rested(),
        asked.refused_as_busy(),
        asked.turn_rested(),
        Asked { turn_rested: true }.refused_as_busy(),
        Idle.turn_rested(),
        Idle.refused_as_busy(),
    ];

    assert_eq!(
        steps,
        [
            (AwaitingRest, false),
            (asked, true),
            (asked, true),
            (AwaitingRest, false),
            (Asked { turn_rested: true }, false),
            (asked, true),
            (Idle, false),
            (Idle, false),
        ]
    );
}

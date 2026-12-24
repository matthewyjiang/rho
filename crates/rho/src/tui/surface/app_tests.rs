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

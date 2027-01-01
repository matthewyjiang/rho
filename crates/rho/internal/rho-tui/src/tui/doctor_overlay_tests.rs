use pretty_assertions::assert_eq;
use rho_other_agents::devin_runtime::auth::DevinStatus;

use super::*;
use crate::doctor::DoctorCheckId;

fn text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn overlay(checks: Vec<DoctorCheck>) -> DoctorOverlay {
    DoctorOverlay {
        report: DoctorReport::from_checks(checks),
        panel: Default::default(),
        checking_started: Instant::now(),
    }
}

// Covers: /doctor must open a popup instead of inserting a transcript row or
// queuing a model turn, and must not leave probe tasks behind under the test
// gate.
// Owner: interactive TUI (unit seam; PTY covers the visible overlay)
#[tokio::test]
async fn opening_doctor_does_not_queue_model_context() {
    let mut app = super::super::tests::test_app();
    app.begin_provider_turn_ui();
    app.start_doctor_command().unwrap();

    assert!(app.pending.is_empty());
    assert!(matches!(
        app.input_ui.composer(),
        super::super::ComposerMode::Panel(super::super::PanelOverlay::Doctor(_))
    ));
    assert!(!app.tasks.has_pending());
    assert!(
        app.history
            .entries()
            .iter()
            .all(|entry| !matches!(entry, super::super::Entry::Error(_))),
        "doctor overlay must not dump a transcript error, got {:?}",
        app.history.entries()
    );
}

// Covers: cancelling must stop the probe task, not just forget the handle.
// Owner: interactive TUI (unit seam)
#[tokio::test]
async fn cancelling_doctor_probes_waits_for_task_to_stop() {
    let mut app = super::super::tests::test_app();
    let task_marker = std::sync::Arc::new(());
    let captured_marker = task_marker.clone();
    app.spawn_doctor_probe(DoctorProbeId::Devin, async move {
        let _marker = captured_marker;
        std::future::pending::<DoctorProbeOutcome>().await
    });

    app.cancel_doctor_command().await;

    assert!(!app.tasks.has_pending());
    assert_eq!(std::sync::Arc::strong_count(&task_marker), 1);
}

async fn apply_finished_probes(app: &mut super::super::App) -> bool {
    while !app.tasks.has_finished() {
        tokio::task::yield_now().await;
    }
    app.apply_finished_ui_tasks()
}

fn checking_devin_row() -> DoctorCheck {
    DoctorCheck::new(
        DoctorCheckId::Devin,
        "Devin",
        DoctorStatus::Checking,
        "checking",
    )
}

fn devin_row(app: &mut super::super::App) -> DoctorCheck {
    let overlay = app
        .doctor_overlay_mut()
        .expect("doctor overlay should stay open");
    overlay
        .report
        .checks()
        .find(|check| check.id == DoctorCheckId::Devin)
        .cloned()
        .expect("devin row")
}

// Covers: a finished probe replaces its Checking row and clears is_checking;
// a join error becomes a failure row instead of spinning forever.
// Owner: interactive TUI (unit seam; PTY cannot observe task join)
#[tokio::test]
async fn poll_applies_finished_probe_and_failed_join() {
    let mut app = super::super::tests::test_app();
    app.start_doctor_command().unwrap();
    app.doctor_overlay_mut()
        .unwrap()
        .report
        .replace_checks(vec![checking_devin_row()]);

    app.spawn_doctor_probe(DoctorProbeId::Devin, async {
        DoctorProbeOutcome::Devin(Ok(DevinStatus {
            version: "1.0".into(),
            signed_in: true,
        }))
    });
    assert!(apply_finished_probes(&mut app).await);
    assert!(!app.doctor_overlay_mut().unwrap().is_checking());
    let devin = devin_row(&mut app);
    assert_eq!(
        (devin.status, devin.hint.as_deref()),
        (DoctorStatus::Ok, None)
    );

    app.doctor_overlay_mut()
        .unwrap()
        .report
        .replace_checks(vec![checking_devin_row()]);
    app.spawn_doctor_probe(DoctorProbeId::Devin, async {
        panic!("probe task panicked");
    });
    assert!(apply_finished_probes(&mut app).await);
    let devin = devin_row(&mut app);
    assert_eq!(
        (devin.status, devin.summary.as_str()),
        (DoctorStatus::Info, "probe failed")
    );
}

// Covers: approval/questionnaire set_composer must abort live probes, not
// leave children running until shutdown. PTY cannot observe task lifetime.
// Owner: interactive TUI (unit seam)
#[tokio::test]
async fn replacing_doctor_overlay_aborts_probes() {
    let mut app = super::super::tests::test_app();
    app.start_doctor_command().unwrap();
    let task_marker = std::sync::Arc::new(());
    let captured_marker = task_marker.clone();
    app.spawn_doctor_probe(DoctorProbeId::Devin, async move {
        let _marker = captured_marker;
        std::future::pending::<DoctorProbeOutcome>().await
    });

    app.input_ui.set_composer(super::super::ComposerMode::Input);
    app.reconcile_overlays().await.unwrap();

    assert!(!app.tasks.has_pending());
    assert_eq!(std::sync::Arc::strong_count(&task_marker), 1);
}

// Covers: rows share one label column, a pending probe renders as a spinner
// row with a section spinner, and hints appear only under issues, wrapped to
// the panel width.
// Owner: pure layout
#[test]
fn body_lines_align_status_column_and_show_hints_under_issues() {
    let overlay = overlay(vec![
        DoctorCheck::new(
            DoctorCheckId::ProviderAuth {
                auth_mode: "api-key".into(),
            },
            "OpenAI API key",
            DoctorStatus::Ok,
            "authenticated",
        ),
        DoctorCheck::new(
            DoctorCheckId::ProviderAuth {
                auth_mode: "anthropic-api-key".into(),
            },
            "Anthropic API key",
            DoctorStatus::Warn,
            "missing",
        )
        .with_hint("run /login anthropic-api-key"),
        DoctorCheck::new(
            DoctorCheckId::ProviderEndpoint {
                provider: "ollama".into(),
            },
            "Ollama connection",
            DoctorStatus::Checking,
            "checking",
        ),
        DoctorCheck::new(
            DoctorCheckId::ConfigPath,
            "Configuration",
            DoctorStatus::Ok,
            "writable",
        )
        .with_hint("/home/dev/.rho/config.toml"),
    ]);

    let lines = overlay_body_lines(&overlay, 40, Some("⠋"))
        .iter()
        .map(text)
        .collect::<Vec<_>>();

    let row = |label: &str| {
        lines
            .iter()
            .position(|line| line.contains(label))
            .unwrap_or_else(|| panic!("missing {label} row: {lines:#?}"))
    };
    // Every check row starts its detail in the same column.
    let detail_columns = [
        ("OpenAI API key", "authenticated"),
        ("Anthropic API key", "missing"),
        ("Ollama connection", "checking"),
        ("Configuration", "writable"),
    ]
    .map(|(label, detail)| {
        let line = &lines[row(label)];
        display_width(&line[..line.rfind(detail).unwrap()])
    });
    assert!(
        detail_columns.iter().all(|&col| col == detail_columns[0]),
        "{lines:#?}"
    );
    // The pending probe row and its section header carry the spinner frame.
    let pending = row("Ollama connection");
    assert!(lines[pending].contains('⠋'), "{lines:#?}");
    assert!(lines[pending - 1].contains('⠋'), "{lines:#?}");
    // Hints render directly under issues only, never under healthy rows.
    assert!(
        lines[row("Anthropic API key") + 1].contains("run /login anthropic-api-key"),
        "{lines:#?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("/home/dev/.rho/config.toml")),
        "{lines:#?}"
    );
    assert!(
        lines.iter().all(|line| display_width(line) <= 40),
        "{lines:#?}"
    );
}

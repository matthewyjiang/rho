use std::time::Duration;

use pretty_assertions::assert_eq;
use ratatui::layout::Rect;
use rho_protocol::SessionId;

use super::{RailState, StartedSession, SubagentPanel, SubagentPointerTarget};
use crate::{
    subagent::{RunState, RunStatus},
    tools::agent::SubagentSnapshot,
};

fn snapshot(id: &str, agent_id: &str, state: RunState, elapsed_seconds: u64) -> SubagentSnapshot {
    SubagentSnapshot {
        prior_notices: Vec::new(),
        persistence: crate::session::SessionPersistence::Saved,
        id: id.to_owned(),
        agent_id: agent_id.to_owned(),
        title: None,
        elapsed: Duration::from_secs(elapsed_seconds),
        done: state.is_terminal(),
        status: RunStatus {
            state,
            last_activity: Some("read".into()),
            ..RunStatus::default()
        },
    }
}

// Covers: spinner agent count ignores finished, undelivered rows.
// Owner: pure unit (subagent count)
#[test]
fn count_excludes_finished_rows() {
    let mut panel = SubagentPanel::default();
    panel.ingest(vec![
        snapshot("live01", "worker", RunState::Running, 2),
        snapshot("done01", "explorer", RunState::Running, 3),
    ]);
    panel.ingest(vec![
        snapshot("live01", "worker", RunState::Running, 2),
        snapshot("done01", "explorer", RunState::Error, 3),
    ]);
    assert_eq!(panel.count(), 1);
    assert_eq!(panel.desired_height(), 2);
    assert!(panel.candidates().iter().all(|c| c.run_id == "live01"));
}

// Covers: overflow rows collapse into one summary row that opens the attach picker.
// Owner: pure unit (overflow pointer)
#[test]
fn subagent_overflow_summary_opens_attach_picker() {
    let mut panel = SubagentPanel::default();
    panel.ingest(vec![
        snapshot("aa0001", "worker", RunState::Running, 1),
        snapshot("aa0002", "explorer", RunState::Running, 1),
        snapshot("aa0003", "reviewer", RunState::Running, 1),
    ]);
    assert_eq!(panel.lines(80, 8, "attach", false).len(), 2);

    let area = Rect::new(0, 0, 80, 2);
    assert_eq!(
        panel.attach_target_at(area, 1, 1),
        Some(SubagentPointerTarget::OpenAttachPicker)
    );
    assert!(matches!(
        panel.attach_target_at(area, 1, 0),
        Some(SubagentPointerTarget::Run(_))
    ));
}

// Covers: finished, undelivered rows occupy height but are not attachable.
// Owner: pure unit (attach gating)
#[test]
fn finished_subagent_rows_are_not_clickable() {
    let mut panel = SubagentPanel::default();
    panel.ingest(vec![snapshot("aa0001", "worker", RunState::Running, 4)]);
    panel.ingest(vec![snapshot("aa0001", "worker", RunState::Ok, 4)]);
    let area = Rect::new(0, 0, 80, 1);
    assert_eq!(panel.attach_target_at(area, 1, 0), None);
    assert!(panel.candidates().is_empty());
}

// Covers: a session the followed session started is a rail row after the
// runs: it counts among the agents while its turn works or waits on a
// person, a click on it follows the session, and `/attach`, which opens
// runs, does not offer it; between turns it no longer counts.
// Owner: pure unit (agent rail rows)
#[test]
fn a_started_session_is_an_agent_rail_row() {
    let session = SessionId::new("5054a7c5-68a7-4d13-8a3e-0f6d944aa81b");
    let started = |state| StartedSession {
        session: session.clone(),
        agent: None,
        title: "Bench the parser".into(),
        state,
        elapsed: Some(Duration::from_secs(2)),
    };
    let mut panel = SubagentPanel::default();
    panel.ingest(vec![snapshot("aa0001", "worker", RunState::Running, 4)]);
    let area = Rect::new(0, 0, 80, 2);
    let seen = |panel: &mut SubagentPanel, state| {
        panel.ingest_sessions(vec![started(state)]);
        (
            panel.count(),
            panel.attach_target_at(area, 1, 1),
            panel
                .candidates()
                .into_iter()
                .map(|candidate| candidate.run_id)
                .collect::<Vec<_>>(),
        )
    };
    let followed = Some(SubagentPointerTarget::Session(session.clone()));
    let runs = vec!["aa0001".to_owned()];

    assert_eq!(
        [
            seen(&mut panel, RailState::Working),
            seen(&mut panel, RailState::NeedsInput),
            seen(&mut panel, RailState::Idle),
        ],
        [
            (2, followed.clone(), runs.clone()),
            (2, followed, runs.clone()),
            (1, None, runs),
        ]
    );
}

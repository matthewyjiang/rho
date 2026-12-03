use std::time::Duration;

use pretty_assertions::assert_eq;
use ratatui::layout::Rect;
use rho_protocol::SessionId;

use super::{AgentRail, AgentRailTarget, ChildTarget, RailState, StartedSession};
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
// Owner: pure unit (agent count)
#[test]
fn count_excludes_finished_rows() {
    let mut rail = AgentRail::default();
    rail.ingest_runs(vec![
        snapshot("live01", "worker", RunState::Running, 2),
        snapshot("done01", "explorer", RunState::Running, 3),
    ]);
    rail.ingest_runs(vec![
        snapshot("live01", "worker", RunState::Running, 2),
        snapshot("done01", "explorer", RunState::Error, 3),
    ]);
    assert_eq!(rail.count(), 1);
    assert_eq!(rail.desired_height(), 2);
    assert!(rail.candidates().iter().all(|c| c.run_id == "live01"));
}

// Covers: overflow rows collapse into one summary row that opens the attach picker.
// Owner: pure unit (overflow pointer)
#[test]
fn subagent_overflow_summary_opens_attach_picker() {
    let mut rail = AgentRail::default();
    rail.ingest_runs(vec![
        snapshot("aa0001", "worker", RunState::Running, 1),
        snapshot("aa0002", "explorer", RunState::Running, 1),
        snapshot("aa0003", "reviewer", RunState::Running, 1),
    ]);
    assert_eq!(rail.lines(80, 8, "attach", false).len(), 2);

    let area = Rect::new(0, 0, 80, 2);
    assert_eq!(
        rail.attach_target_at(area, 1, 1),
        Some(AgentRailTarget::OpenAttachPicker)
    );
    assert!(matches!(
        rail.attach_target_at(area, 1, 0),
        Some(AgentRailTarget::Child(ChildTarget::Run(_)))
    ));
}

// Covers: finished, undelivered rows occupy height but are not attachable.
// Owner: pure unit (attach gating)
#[test]
fn finished_subagent_rows_are_not_clickable() {
    let mut rail = AgentRail::default();
    rail.ingest_runs(vec![snapshot("aa0001", "worker", RunState::Running, 4)]);
    rail.ingest_runs(vec![snapshot("aa0001", "worker", RunState::Ok, 4)]);
    let area = Rect::new(0, 0, 80, 1);
    assert_eq!(rail.attach_target_at(area, 1, 0), None);
    assert!(rail.candidates().is_empty());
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
    let mut rail = AgentRail::default();
    rail.ingest_runs(vec![snapshot("aa0001", "worker", RunState::Running, 4)]);
    let area = Rect::new(0, 0, 80, 2);
    let seen = |rail: &mut AgentRail, state| {
        rail.ingest_sessions(vec![started(state)]);
        (
            rail.count(),
            rail.attach_target_at(area, 1, 1),
            rail.candidates()
                .into_iter()
                .map(|candidate| candidate.run_id)
                .collect::<Vec<_>>(),
        )
    };
    let followed = Some(AgentRailTarget::Child(ChildTarget::Session(
        session.clone(),
    )));
    let runs = vec!["aa0001".to_owned()];

    assert_eq!(
        [
            seen(&mut rail, RailState::Working),
            seen(&mut rail, RailState::NeedsInput),
            seen(&mut rail, RailState::Idle),
        ],
        [
            (2, followed.clone(), runs.clone()),
            (2, followed, runs.clone()),
            (1, None, runs),
        ]
    );
}

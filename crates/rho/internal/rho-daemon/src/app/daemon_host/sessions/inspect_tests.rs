use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, SessionReport, SessionReportParams};
use tempfile::TempDir;

use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        test_sessions::{load, Load},
        LoadedSession, Sessions,
    },
    wire::session_to_wire,
};
use rho_pull_requests::ScriptedForge;

// Covers: a client reads what fills a loaded session's context window; while
// a turn holds the session the daemon refuses rather than making the person wait for it.
// Owner: daemon session reports.
#[tokio::test]
async fn a_context_report_is_read_between_turns() {
    let (root, other_root, home) = (
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    );
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let in_turn = load(&sessions, &other_root, Load::Busy).await;
    let context = |session: &LoadedSession| {
        SessionReportParams::new(session_to_wire(session.id.clone()), SessionReport::Context)
    };

    let read = sessions
        .report(context(&session))
        .await
        .map(|answer| answer.report);
    let expected = session
        .engine
        .try_lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .as_rho()
        .unwrap()
        .context_report();
    let during_turn = sessions
        .report(context(&in_turn))
        .await
        .map(|_| ())
        .map_err(|error| error.code);

    assert_eq!(
        (read, during_turn),
        (
            Ok(wire::SessionReportData::Context(expected)),
            Err(wire::ErrorCode::SessionBusy.code())
        )
    );
}

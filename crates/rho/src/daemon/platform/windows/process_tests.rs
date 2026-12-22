use std::{ffi::OsString, time::Duration};

use super::{ctrl_break, ctrl_c, pipe::probe, Opened, PipeServer, StopRequests};

/// Failure bound for the request, which is there before the daemon listens.
const DEADLINE: Duration = Duration::from_secs(10);

// Covers: a request to stop that comes while the system can make no more
// pipes used to be lost, and the stop pipe closed for good. It is heard,
// and heard once: the daemon takes a second one as a request to exit at
// once.
// Owner: daemon::platform::windows (stop requests).
#[tokio::test]
async fn a_stop_is_heard_once_when_no_other_pipe_can_be_made() {
    let name = OsString::from(format!(
        r"\\.\pipe\rho-test-stop-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let mut stops = StopRequests {
        pipe: Some(PipeServer::create_only(&name).unwrap()),
        ctrl_c: ctrl_c().unwrap(),
        ctrl_break: ctrl_break().unwrap(),
    };
    assert!(matches!(probe(&name), Ok(Opened::Client(_))));

    let heard = tokio::time::timeout(DEADLINE, stops.recv()).await;
    let again = tokio::select! {
        biased;
        again = stops.recv() => Some(again),
        () = std::future::ready(()) => None,
    };

    assert_eq!((heard, again), (Ok("stop request"), None));
}

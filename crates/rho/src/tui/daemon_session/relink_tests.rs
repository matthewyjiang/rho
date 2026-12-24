use pretty_assertions::assert_eq;
use rho_protocol::{ClientError, ErrorCode, RpcError};

use super::refused;
use crate::tui::daemon_failure::DaemonFailure;

// Covers: a session whose daemon went away while it attached waits for the
// next one, while one a running daemon refused is not asked for again and
// again, each time with an error row.
// Owner: which failure of a reattach is final
#[test]
fn only_a_running_daemons_answer_refuses_a_session() {
    let answered = |code| {
        anyhow::Error::new(DaemonFailure::from(ClientError::Rpc {
            method: "rho/session/attach",
            error: RpcError::new(code, "no"),
        }))
    };
    let cases = [
        (answered(ErrorCode::SessionNotFound), true),
        (answered(ErrorCode::SessionOpenFailed), true),
        (answered(ErrorCode::DaemonStopping), false),
        (
            anyhow::Error::new(DaemonFailure::from(ClientError::Closed)),
            false,
        ),
        (anyhow::anyhow!("no daemon answered in time"), false),
    ];
    for (error, expected) in cases {
        assert_eq!(refused(&error), expected, "{error:#}");
    }
}

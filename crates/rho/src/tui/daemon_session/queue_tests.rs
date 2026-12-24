use rho_protocol::{ClientError, RpcError};

use super::*;

// Covers: a prompt the daemon may have saved before it went away goes under a
// new key when sent again, so it runs twice; one the daemon refused goes
// under the old key.
// Owner: sending a prompt again
#[test]
fn a_prompt_may_be_saved_unless_the_daemon_refused_it() {
    let refused = |code| ClientError::Rpc {
        method: "rho/session/prompt",
        error: RpcError::new(code, "refused"),
    };
    for (error, may_be_saved) in [
        (ClientError::Closed, true),
        (refused(ErrorCode::DaemonStopping), true),
        (refused(ErrorCode::SessionBusy), false),
    ] {
        let case = error.to_string();
        let error = DaemonFailure::from(error).into();
        assert_eq!(may_have_saved(&error), may_be_saved, "{case}");
    }
}

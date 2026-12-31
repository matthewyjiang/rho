use pretty_assertions::assert_eq;
use rho_protocol::{ClientError, ErrorCode, RpcError};

use super::DaemonFailure;

fn decode_error() -> serde_json::Error {
    serde_json::from_str::<u8>("x").unwrap_err()
}

// Covers: no failure a person reads names the protocol method or its code,
// however the request failed, also through anyhow's `{:#}`.
// Owner: pure error mapping.
#[test]
fn a_failure_never_names_the_method_or_the_code() {
    let method = "rho/session/hooks/reload";
    let refused = |code: ErrorCode, message: &str| ClientError::Rpc {
        method,
        error: RpcError::new(code, message),
    };
    let reason = "rho's hooks don't run inside Claude Code";
    let refusal = DaemonFailure::from(refused(ErrorCode::EngineUnsupported, reason));
    assert_eq!(
        (refusal.to_string(), refusal.error_code()),
        (reason.to_owned(), Some(ErrorCode::EngineUnsupported))
    );
    for error in [
        refused(ErrorCode::EngineUnsupported, reason),
        refused(
            ErrorCode::MethodNotFound,
            "unknown method rho/session/hooks/reload",
        ),
        ClientError::EncodeParams {
            method,
            source: decode_error(),
        },
        ClientError::DecodeResult {
            method,
            source: decode_error(),
        },
        ClientError::UnreadableHello(decode_error()),
    ] {
        let case = format!("{error:?}");
        let shown = format!(
            "{:#}",
            anyhow::Error::new(DaemonFailure::from(error)).context("could not reload hooks")
        );
        assert!(
            !shown.contains("rho/") && !shown.contains("(code"),
            "{case} shows as {shown}"
        );
    }
}

// Covers: a request the daemon may have done before it went away is taken for
// refused, so a prompt sent again runs twice, or a message taken out of the
// queue is lost.
// Owner: pure error mapping.
#[test]
fn only_a_daemon_that_goes_on_refuses_for_good() {
    let refused = |code| ClientError::Rpc {
        method: "rho/session/prompt",
        error: RpcError::new(code, "refused"),
    };
    for (error, for_good) in [
        (ClientError::Closed, false),
        (refused(ErrorCode::DaemonStopping), false),
        (refused(ErrorCode::SessionBusy), true),
    ] {
        let case = error.to_string();
        let failure = DaemonFailure::from(error);
        assert_eq!(
            (failure.refused_for_good(), failure.may_have_applied()),
            (for_good, !for_good),
            "{case}"
        );
    }
}

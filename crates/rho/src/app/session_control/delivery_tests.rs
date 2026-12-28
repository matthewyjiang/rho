use pretty_assertions::assert_eq;
use rho_protocol::{ClientError, ErrorCode, FrameError, RpcError, SessionId};

use crate::app::{
    daemon_client::DaemonError,
    session_control::{
        router::{Routed, Target},
        ControlError, MachineError,
    },
};

// Covers: a message whose answer was lost, as the connection broke or the
// linked machine's link dropped, may have arrived, and the error says so; one
// the daemon refused did not. A miss has an agent send
// its message twice, or look for one that never arrived.
// Owner: session control, a message's error.
#[test]
fn a_message_may_have_arrived_unless_the_daemon_refused_it() {
    let at = Routed {
        target: Target::Local,
        session: SessionId::new("0190f5e2-aaaa"),
    };
    let request = |error: ClientError| ControlError::Daemon(DaemonError::Request(error));
    let refused = |code: ErrorCode| {
        request(ClientError::Rpc {
            method: "rho/session/prompt",
            error: RpcError::new(code, "refused"),
        })
    };
    let malformed = serde_json::from_str::<u8>("{").unwrap_err();
    let cases = [
        ("the connection closed", request(ClientError::Closed), true),
        (
            "the connection broke",
            request(ClientError::Frame(FrameError::Io(
                std::io::ErrorKind::BrokenPipe.into(),
            ))),
            true,
        ),
        (
            "the answer can't be read",
            request(ClientError::DecodeResult {
                method: "rho/session/prompt",
                source: malformed,
            }),
            true,
        ),
        (
            "the link dropped",
            MachineError::Dropped {
                machine: "mac".into(),
                did: "took the message",
            }
            .into(),
            true,
        ),
        (
            "the daemon stopped before the turn began",
            refused(ErrorCode::DaemonStopping),
            true,
        ),
        (
            "the daemon failed on the way",
            refused(ErrorCode::InternalError),
            true,
        ),
        (
            "the turn ended before it began",
            refused(ErrorCode::TurnEnded),
            false,
        ),
        ("busy", refused(ErrorCode::SessionBusy), false),
        ("no turn takes it", refused(ErrorCode::NotSteerable), false),
        (
            "past the peer budget",
            refused(ErrorCode::PeerConversationLimit),
            false,
        ),
        (
            "no turn took it in time",
            ControlError::NotTaken {
                session: at.session.clone(),
                why: "busy".into(),
            },
            false,
        ),
    ];
    let read = |(name, error, _)| {
        let named = at.message_error(error);
        (name, matches!(named, ControlError::MaybeSent { .. }))
    };
    let expected = cases.each_ref().map(|(name, _, unknown)| (*name, *unknown));

    assert_eq!(cases.map(read), expected);
}

use pretty_assertions::assert_eq;
use rho_protocol::SessionId;

use super::claim_in;
use crate::tui::{
    session_states::{Call, Calling},
    UserWait,
};

fn asks(session: &str, request: u64) -> Calling {
    Calling {
        session: SessionId::new(session),
        name: session.to_owned(),
        call: Call::NeedsYou {
            request,
            wait: UserWait::Approval,
        },
    }
}

fn failed(session: &str, ended_at_ms: u64) -> Calling {
    Calling {
        call: Call::Failed { ended_at_ms },
        ..asks(session, 0)
    }
}

// Covers: of the TUIs that see one call, the first alone claims it; a newer
// call of the session is another; and a session that stopped calling is
// forgotten, so the file stays small and request ids may start over.
// Owner: the claims TUIs share
#[test]
fn one_tui_claims_a_call() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui/told-calls.json");
    let (a, b) = (asks("a", 1), failed("b", 7));
    let both = [a.clone(), b.clone()];
    let claims = [
        ("first", &a, &both[..], true),
        ("another TUI", &a, &both[..], false),
        ("another session", &b, &both[..], true),
        ("a newer request", &asks("a", 2), &both[..], true),
        ("its turn's end", &failed("a", 9), &both[..], true),
        ("once b was seen", &asks("a", 3), &both[..1], true),
        ("b again", &b, &both[..], true),
    ];
    for (case, call, calling, claimed) in claims {
        assert_eq!(claim_in(&path, call, calling).unwrap(), claimed, "{case}");
    }
}

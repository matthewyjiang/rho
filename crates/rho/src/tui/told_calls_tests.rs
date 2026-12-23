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
    let (newer, ended, newest) = (asks("a", 2), failed("a", 9), asks("a", 3));
    let claims: [(&str, &[&Calling], &[Calling], &[&Calling]); 6] = [
        ("first", &[&a], &both, &[&a]),
        ("another TUI, with one more", &[&a, &b], &both, &[&b]),
        ("a newer request", &[&newer], &both, &[&newer]),
        ("its turn's end", &[&ended], &both, &[&ended]),
        ("once b was seen", &[&newest], &both[..1], &[&newest]),
        ("b again", &[&b], &both, &[&b]),
    ];
    for (case, due, calling, claimed) in claims {
        let due: Vec<_> = due.iter().copied().cloned().collect();
        let claimed: Vec<_> = claimed.iter().copied().cloned().collect();
        assert_eq!(claim_in(&path, &due, calling).unwrap(), claimed, "{case}");
    }
}

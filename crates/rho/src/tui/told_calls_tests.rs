use pretty_assertions::assert_eq;
use rho_protocol::SessionId;

use super::claim_in;
use crate::tui::{
    session_states::{Call, Calling},
    UserWait,
};

fn asks(session: &str, requests: &[u64]) -> Calling {
    Calling {
        session: SessionId::new(session),
        name: session.to_owned(),
        counted: true,
        call: Call::NeedsYou {
            requests: requests.to_vec(),
            wait: UserWait::Approval,
        },
    }
}

fn failed(session: &str, ended_at_ms: u64) -> Calling {
    Calling {
        call: Call::Failed { ended_at_ms },
        ..asks(session, &[])
    }
}

// Covers: of the TUIs that see one call, the first alone claims it; another
// request of its session is another, though older; and a session that stopped
// calling is forgotten, so the file stays small and request ids may start
// over.
// Owner: the claims TUIs share
#[test]
fn one_tui_claims_a_call() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui/told-calls.json");
    let (a, b) = (asks("a", &[4]), failed("b", 7));
    let both = [a.clone(), b.clone()];
    let returned = asks("a", &[3]);
    let (newer, ended, newest) = (asks("a", &[4, 5]), failed("a", 9), asks("a", &[6]));
    // What is due, all that call, and what this claims.
    type Case<'a> = (&'a str, &'a [&'a Calling], &'a [Calling], &'a [&'a Calling]);
    let claims: [Case; 8] = [
        ("first", &[&a], &both, &[&a]),
        ("another TUI, with one more", &[&a, &b], &both, &[&b]),
        ("a newer request", &[&newer], &both, &[&newer]),
        ("one of them answered", &[&a], &both, &[]),
        ("an older one came back", &[&returned], &both, &[&returned]),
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

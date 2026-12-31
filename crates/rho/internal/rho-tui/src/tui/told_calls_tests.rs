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
        newest_at_ms: None,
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
// over. What waits on its surfaces is told once for each time one began to,
// though the session did not call meanwhile, and its turn's end not besides.
// Owner: the claims TUIs share
#[test]
fn one_tui_claims_a_call() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui/told-calls.json");
    let (a, b) = (asks("a", &[4]), failed("b", 7));
    let both = [a.clone(), b.clone()];
    let returned = asks("a", &[3]);
    let (newer, ended, newest) = (asks("a", &[4, 5]), failed("a", 9), asks("a", &[6]));
    let board = |newest_at_ms| Calling {
        newest_at_ms: Some(newest_at_ms),
        ..asks("b", &[])
    };
    let (waits, another) = (board(1), board(2));
    let (also_ended, last_ended) = (failed("b", 8), failed("b", 9));
    let chat = Calling {
        counted: false,
        call: Call::Done {
            ended_at_ms: 10,
            for_person: true,
        },
        ..asks("chat", &[])
    };
    let unread = [chat.clone()];
    // What is due, all that call, and what this claims.
    type Case<'a> = (&'a str, &'a [&'a Calling], &'a [Calling], &'a [&'a Calling]);
    let claims: [Case; 15] = [
        ("bot message", &[&chat], &unread, &[&chat]),
        (
            "another call during a silent turn",
            &[&returned],
            &both,
            &[&returned],
        ),
        ("same unread message", &[&chat], &unread, &[]),
        ("first", &[&a], &both, &[&a]),
        ("another TUI, with one more", &[&a, &b], &both, &[&b]),
        ("a newer request", &[&newer], &both, &[&newer]),
        ("one of them answered", &[&a], &both, &[]),
        ("an older one came back", &[&returned], &both, &[&returned]),
        ("its turn's end", &[&ended], &both, &[&ended]),
        ("once b was seen", &[&newest], &both[..1], &[&newest]),
        ("b again", &[&b], &both, &[&b]),
        (
            "something waits on b, whose turn ended",
            &[&waits, &also_ended],
            &both,
            &[&waits],
        ),
        ("once b was acted on", &[&newer], &both[..1], &[&newer]),
        (
            "it waits again after the turn",
            &[&waits, &last_ended],
            &both,
            &[&last_ended],
        ),
        ("another waits on b", &[&another], &both, &[&another]),
    ];
    for (case, due, calling, claimed) in claims {
        let due: Vec<_> = due.iter().copied().cloned().collect();
        let claimed: Vec<_> = claimed.iter().copied().cloned().collect();
        assert_eq!(claim_in(&path, &due, calling).unwrap(), claimed, "{case}");
    }
}

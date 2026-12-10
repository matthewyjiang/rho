use std::collections::HashSet;

use pretty_assertions::assert_eq;

use super::*;

fn session(id: &str) -> Addressed {
    Addressed::Here(rho_sdk::SessionId::from_string(id).unwrap())
}

fn server(id: usize) -> Holder {
    Holder::Local(format!("{id}-server"))
}

// Covers: many short-lived holders, as stdio servers that each drove a
// session and exited, leave nothing once their turns ended and another
// holder's admission pruned; a holder whose session still runs keeps it;
// and one that added a session after the prune looked keeps every one, as
// the prune's view of what runs may miss its new turn.
// Owner: the session cap's table (session-control core).
#[test]
fn ended_holders_leave_the_table_and_a_holder_that_just_added_stays() {
    let mut driven = Driven::default();
    for id in 0..100 {
        driven.add(&server(id), session(&format!("ended-{id}")));
    }
    driven.add(&server(100), session("running"));
    driven.add(&server(101), session("ended-101"));
    let admitting = Holder::Token("bot".into());
    let seen = driven.others(&admitting);
    // Between the look and the read of what runs, 101 starts a turn.
    driven.add(&server(101), session("just-started"));
    let running = HashSet::from([session("running")]);

    driven.prune(seen, &running);

    assert_eq!(
        (
            driven.holders(),
            driven.of(&server(100)),
            driven.of(&server(101)),
            driven.of(&server(0)),
        ),
        (
            2,
            HashSet::from([session("running")]),
            HashSet::from([session("ended-101"), session("just-started")]),
            HashSet::new(),
        )
    );
}

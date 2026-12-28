use std::collections::{HashMap, HashSet};

use pretty_assertions::assert_eq;

use super::*;

fn session(id: &str) -> Addressed {
    Addressed::Here(rho_sdk::SessionId::from_string(id).unwrap())
}

fn server(id: usize) -> Holder {
    Holder::Local(format!("{id}-server"))
}

fn drive(driven: &mut Driven, holder: &Holder, id: &str) {
    let session = session(id);
    driven.start(holder, Some(&session), None).unwrap();
    driven.finish(holder, Some(&session), Some(session.clone()));
}

// Covers: many short-lived holders, as stdio servers that each drove a
// session and exited, leave nothing once their turns ended and an admission
// pruned; a session that still runs stays, and so does one started after the
// prune looked, as its view of what runs may miss the new turn.
// Owner: the session cap's table (session-control core).
#[test]
fn ended_sessions_leave_the_table_and_ones_just_started_stay() {
    let mut driven = Driven::default();
    for id in 0..100 {
        drive(&mut driven, &server(id), &format!("ended-{id}"));
    }
    drive(&mut driven, &server(100), "running");
    drive(&mut driven, &server(101), "ended-101");
    drive(&mut driven, &server(102), "again");
    let seen = driven.seen(None);
    // Between the look and the read of what runs, two turns start and one
    // is about to.
    drive(&mut driven, &server(101), "just-started");
    drive(&mut driven, &server(102), "again");
    driven.start(&server(0), None, None).unwrap();

    driven.prune(&seen, &HashSet::from([session("running")]));

    assert_eq!(
        driven.counts(),
        HashMap::from([
            (server(100), 1),
            (server(101), 1),
            (server(102), 1),
            (server(0), 1)
        ])
    );
}

// Covers: a holder's starts under way at the same time each take a slot, so
// two cannot both take the last; a session it drives takes none again; and a
// start that fails gives its slot back.
// Owner: the session cap's table (session-control core).
#[test]
fn starts_side_by_side_stay_within_the_cap() {
    let mut driven = Driven::default();
    let (holder, a, b) = (server(0), session("a"), session("b"));
    let limit = Some(2);

    let first = driven.start(&holder, Some(&a), limit);
    let new = driven.start(&holder, None, limit);
    let over = driven.start(&holder, Some(&b), limit);
    let again = driven.start(&holder, Some(&a), limit);
    driven.finish(&holder, None, /*started*/ None);
    let freed = driven.start(&holder, Some(&b), limit);

    assert_eq!(
        (first, new, over, again, freed),
        (Ok(()), Ok(()), Err(3), Ok(()), Ok(()))
    );
}

use std::{cell::Cell, collections::HashSet};

use futures_util::FutureExt as _;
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

fn there(id: &str) -> Addressed {
    let machine = rho_protocol::DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap();
    let session = rho_protocol::SessionId::new(id);
    Addressed::There(rho_protocol::SessionAddress { machine, session })
}

/// `admit` with `running` as what runs, and whether it asked for that.
fn admitted(
    driven: &Mutex<Driven>,
    holder: &Holder,
    adding: Option<&Addressed>,
    limit: Option<u32>,
    running: &HashSet<Addressed>,
) -> (Admission, bool) {
    let asked = Cell::new(false);
    let admission = admit(driven, holder, adding, limit, |recorded| {
        asked.set(true);
        std::future::ready(Ok::<_, std::convert::Infallible>(&recorded & running))
    });
    let Ok(admission) = admission.now_or_never().unwrap();
    (admission, asked.get())
}

// Covers: asking what runs reads the daemon's whole job list, for every
// prompt an agent sends another. The cap must do without where its record
// settles it, and must still refuse at the limit, count a machine it cannot
// ask, forget sessions that ended, and ask a machine it drives sessions on.
// Owner: the session cap's table (session-control core).
#[test]
fn the_cap_asks_what_runs_only_when_its_record_does_not_settle_it() {
    use Admission::{Asked, Refused, Unasked};

    let (a, b, c, far) = (session("a"), session("b"), session("c"), there("far"));
    let refused = |limit, asked| (Refused { limit, asked }, true);
    // What the holder drove, what of it runs, what it prompts (`None` for a
    // new session), its limit.
    let cases = [
        (vec![], vec![], None, Some(2), (Unasked, false)),
        (vec![&a], vec![&a], None, Some(2), (Unasked, false)),
        (vec![&a, &b], vec![&a, &b], None, Some(2), refused(2, 3)),
        (vec![&a, &b], vec![&a, &b], Some(&c), Some(2), refused(2, 3)),
        (vec![&a, &b], vec![&a, &b], Some(&a), Some(2), (Asked, true)),
        (vec![&a, &b], vec![&b], None, Some(2), (Asked, true)),
        (vec![&a, &b], vec![&b], Some(&a), Some(2), (Asked, true)),
        // Another machine's session runs as far as `running` says, which
        // names all of a machine that cannot be asked.
        (vec![&a, &far], vec![&a, &far], None, Some(2), refused(2, 3)),
        (vec![&a, &far], vec![&a], None, Some(2), (Asked, true)),
        // Even where the record settles the cap: a start must not go to a
        // machine that went quiet.
        (vec![&far], vec![&far], None, Some(10), (Asked, true)),
        (vec![&far], vec![&far], Some(&c), None, (Asked, true)),
        (vec![], vec![], None, Some(0), refused(0, 1)),
        (
            vec![&a, &b, &c],
            vec![&a, &b, &c],
            None,
            None,
            (Unasked, false),
        ),
    ];
    for (drove, running, adding, limit, expected) in cases {
        let driven = Mutex::new(Driven::default());
        for session in &drove {
            lock(&driven).add(&server(0), (*session).clone());
        }
        // Another holder's sessions are not this one's to count.
        lock(&driven).add(&server(1), session("another's"));
        let runs = running.iter().copied().cloned().collect();
        assert_eq!(
            admitted(&driven, &server(0), adding, limit, &runs),
            expected,
            "drove {drove:?}, {running:?} run, adding {adding:?}, limit {limit:?}"
        );
    }
}

// Covers: a daemon runs for weeks and its agents prompt thousands of
// sessions. With no cap, or below it, nothing asks what runs, so the record
// must clean itself up, of one holder's ended sessions as of many holders'.
// Owner: the session cap's table (session-control core).
#[test]
fn a_record_that_no_cap_asks_about_stays_in_proportion_to_what_runs() {
    let turns = 5 * CLEAN_UP_FROM;
    for holders in [1, turns] {
        let driven = Mutex::new(Driven::default());
        let (mut most, mut asked) = (0, 0);
        for turn in 0..turns {
            let holder = server(turn % holders);
            let (admission, _) = admitted(&driven, &holder, None, None, &HashSet::new());
            if admission == Admission::Asked {
                asked += 1;
                let seen = lock(&driven).others(&holder);
                lock(&driven).prune(seen, &HashSet::new());
            }
            lock(&driven).add(&holder, session(&format!("turn-{turn}")));
            most = most.max(lock(&driven).recorded());
        }
        assert_eq!((most, asked), (CLEAN_UP_FROM, 4), "{holders} holders");
    }
}

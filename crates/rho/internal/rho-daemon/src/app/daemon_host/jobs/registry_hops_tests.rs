use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::app::daemon_host::jobs::{JobId, JobRecord, JobRegistry, JobStore};
use rho_sessions::app::session_address::Addressed;

/// One of the sessions a case's steps name: `Lead` started A and C, and
/// `Top` started `Lead`; nobody here started B.
#[derive(Clone, Copy, Debug)]
enum Side {
    A,
    B,
    C,
    Lead,
    Top,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// The first sends the second a hop.
    Hop(Side, Side),
    /// A person writes to this session.
    Person(Side),
    /// The first session writes to the second.
    Wrote(Side, Side),
    /// The daemon ends, and the next one starts over its records.
    Restart,
}

// Covers: each conversation's hops, kept on the job of the session that sent
// them: a conversation between two of the daemon's sessions counts both
// sides, a message to either side from a person, or from the session that
// started that side, starts that side's conversations over and no other, one
// from a session further up or from a peer starts none over, and a restart
// keeps the count. A miss lets two sessions ping-pong past the budget by
// taking turns, or after a restart, or refuses a pair a person or their
// lead just wrote to.
// Owner: daemon job registry, the peer conversation budget.
#[test]
fn a_conversations_hops_are_kept_until_a_person_or_a_starter_writes_to_a_side() {
    use Side::{Lead, Top, A, B, C};
    use Step::{Hop, Person, Restart, Wrote};
    // The steps, then the hops between A and B, and A and C.
    let cases = [
        (
            "both sides count",
            vec![Hop(A, B), Hop(B, A), Hop(A, B)],
            [3, 0],
        ),
        (
            "a person's prompt to the prompted side starts its conversations over",
            vec![Hop(A, B), Hop(B, A), Hop(A, C), Person(B)],
            [0, 1],
        ),
        (
            "a person's prompt to the prompting side starts all of its over",
            vec![Hop(A, B), Hop(B, A), Hop(A, C), Person(A)],
            [0, 0],
        ),
        (
            "a side's starter writing to it starts all of its over",
            vec![Hop(A, B), Hop(B, A), Hop(A, C), Wrote(Lead, A)],
            [0, 0],
        ),
        (
            "the starter of the other side starts only that side's over",
            vec![Hop(A, B), Hop(A, C), Hop(C, A), Wrote(Lead, C)],
            [1, 0],
        ),
        (
            "a session further up, a peer, and one that started neither start none over",
            vec![
                Hop(A, B),
                Hop(A, C),
                Wrote(Top, A),
                Wrote(B, A),
                Wrote(Lead, B),
            ],
            [1, 1],
        ),
        (
            "a restart keeps the count",
            vec![Hop(A, B), Hop(B, A), Hop(A, C), Restart],
            [2, 1],
        ),
    ];

    for (name, steps, expected) in cases {
        let home = TempDir::new().unwrap();
        let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
        let sessions = [(); 5].map(|()| rho_sdk::SessionId::new());
        let mut jobs = sessions.clone().map(|session| {
            JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session)
        });
        for (started, starter) in [(A, Lead), (C, Lead), (Lead, Top)] {
            jobs[started as usize].parent = Some(jobs[starter as usize].id.clone());
        }
        let ids = jobs.clone().map(|job| job.id);
        let mut registry = open();
        for job in jobs {
            registry.register(job).unwrap();
        }
        let side = |side: Side| {
            let index = side as usize;
            (&ids[index], Addressed::Here(sessions[index].clone()))
        };
        for step in steps {
            match step {
                Hop(from, to) => registry.count_hop(side(from).0, &side(to).1),
                Person(prompted) => {
                    let (job, session) = side(prompted);
                    registry.person_wrote(job, &session);
                }
                Wrote(from, to) => {
                    let (job, session) = side(to);
                    registry.session_wrote(job, &session, &side(from).1);
                }
                Restart => {
                    drop(registry);
                    registry = open();
                }
            }
        }
        let (a_job, a) = side(A);
        let between = |other: Side| {
            let (job, session) = side(other);
            registry.hops_between((a_job, &a), (job, &session))
        };

        assert_eq!([between(B), between(C)], expected, "{name}");
    }
}

// Covers: a session and one it started, either way round, started one
// another; two sessions one session started, and two unrelated ones, did
// not. A miss counts a lead's prompts to its own worker against the peer
// budget, or lets two siblings ping-pong unchecked.
// Owner: daemon job registry, the peer conversation budget.
#[test]
fn only_a_session_and_one_it_started_started_one_another() {
    let home = TempDir::new().unwrap();
    let registry = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let session = || {
        JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        )
    };
    let starter = session();
    let started = |parent: &JobRecord| JobRecord {
        parent: Some(parent.id.clone()),
        ..session()
    };
    let (worker, sibling, stranger) = (started(&starter), started(&starter), session());
    let [starter, worker, sibling, stranger] = [starter, worker, sibling, stranger].map(|record| {
        let id = record.id.clone();
        registry.register(record).unwrap();
        id
    });

    let pairs = [
        (&starter, &worker),
        (&worker, &starter),
        (&worker, &sibling),
        (&starter, &stranger),
    ];
    assert_eq!(
        pairs.map(|(one, other)| registry.started_one_another(one, other)),
        [true, true, false, false]
    );
}

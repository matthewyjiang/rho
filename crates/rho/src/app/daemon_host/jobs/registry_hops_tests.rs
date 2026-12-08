use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::app::{
    daemon_host::jobs::{JobId, JobRecord, JobRegistry, JobStore},
    mesh::addressed::Addressed,
};

/// One of the sessions a case's steps name: three of the daemon's own, and
/// one of another machine's, which has no job here.
#[derive(Clone, Copy, Debug)]
enum Side {
    A,
    B,
    C,
    Remote,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// The first sends the second a hop.
    Hop(Side, Side),
    /// A person prompts this session.
    Person(Side),
    /// The daemon ends, and the next one starts over its records.
    Restart,
}

// Covers: each conversation's hops, kept on the job of the session that sent
// them: a conversation between two of the daemon's sessions counts both
// sides, one with another machine's session counts the side sent from here,
// a person's prompt to either side starts that conversation over and no
// other, and a restart keeps the count. A miss lets two sessions ping-pong
// past the budget by taking turns, or after a restart, or refuses a pair a
// person just spoke to.
// Owner: daemon job registry, the peer conversation budget.
#[test]
fn a_conversations_hops_are_kept_until_a_person_prompts_either_side() {
    use Side::{Remote, A, B, C};
    use Step::{Hop, Person, Restart};
    // The steps, then the hops between A and B, A and C, and A and Remote.
    let cases = [
        (
            "both sides count",
            vec![Hop(A, B), Hop(B, A), Hop(A, B)],
            [3, 0, 0],
        ),
        (
            "another machine's side is its own",
            vec![Hop(A, Remote), Hop(A, Remote)],
            [0, 0, 2],
        ),
        (
            "a person's prompt to the prompted side starts its conversations over",
            vec![Hop(A, B), Hop(B, A), Hop(A, C), Person(B)],
            [0, 1, 0],
        ),
        (
            "a person's prompt to the prompting side starts all of its over",
            vec![Hop(A, B), Hop(B, A), Hop(A, C), Hop(A, Remote), Person(A)],
            [0, 0, 0],
        ),
        (
            "a restart keeps the count",
            vec![Hop(A, B), Hop(B, A), Hop(A, Remote), Restart],
            [2, 0, 1],
        ),
    ];

    for (name, steps, expected) in cases {
        let home = TempDir::new().unwrap();
        let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
        let sessions = [(); 3].map(|()| rho_sdk::SessionId::new());
        let jobs = sessions.clone().map(|session| {
            JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session)
        });
        let machine = rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        let session = rho_protocol::SessionId::new(rho_sdk::SessionId::new().as_str());
        let remote = Addressed::There(rho_protocol::SessionAddress::new(machine, session));
        let ids = jobs.clone().map(|job| job.id);
        let mut registry = open();
        for job in jobs {
            registry.register(job).unwrap();
        }
        let side = |side: Side| match side {
            A => (Some(&ids[0]), Addressed::Here(sessions[0].clone())),
            B => (Some(&ids[1]), Addressed::Here(sessions[1].clone())),
            C => (Some(&ids[2]), Addressed::Here(sessions[2].clone())),
            Remote => (None, remote.clone()),
        };
        for step in steps {
            match step {
                Hop(from, to) => {
                    let (Some(from), _) = side(from) else {
                        panic!("{name}: only the daemon's own sessions send hops here");
                    };
                    registry.count_hop(from, &side(to).1);
                }
                Person(prompted) => {
                    let (Some(job), session) = side(prompted) else {
                        panic!("{name}: a person prompts the daemon's own sessions");
                    };
                    registry.person_prompted(job, &session);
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
            registry.hops_between((a_job.unwrap(), &a), (job, &session))
        };

        assert_eq!(
            [between(B), between(C), between(Remote)],
            expected,
            "{name}"
        );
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

//! When the list asks for pull requests again.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use rho_protocol::{BranchLookup, BranchPullRequest, SessionId, SessionPullRequests};

use super::{Answered, ListedPullRequests};

// Covers: a branch the daemon has not looked up yet is asked for again soon,
// and not on each poll; once it is known, no more for minutes; and a session
// new to the list is asked for alone.
// Owner: when the list asks, pure
#[test]
fn a_branch_still_looked_up_is_asked_for_again_soon() {
    let ids = [SessionId::new("a"), SessionId::new("b")];
    let set = |lookup| {
        let branch = BranchPullRequest::new(Some("fix".into()), lookup, None);
        SessionPullRequests::new(Some(branch), Vec::new())
    };
    let answer = |sets| Answered {
        sets,
        ..Answered::default()
    };
    let start = Instant::now();
    let at = |secs| start + Duration::from_secs(secs);
    let mut listed = ListedPullRequests::new(Duration::from_secs(300));

    assert_eq!(listed.due(ids.iter(), at(0)), ids);
    listed.answered(answer(HashMap::from([
        (ids[0].clone(), set(BranchLookup::Looking)),
        (ids[1].clone(), set(BranchLookup::None)),
    ])));
    assert_eq!(listed.due(ids.iter(), at(1)), Vec::<SessionId>::new());
    assert_eq!(listed.due(ids.iter(), at(5)), [ids[0].clone()]);
    listed.answered(answer(HashMap::from([(
        ids[0].clone(),
        set(BranchLookup::None),
    )])));
    assert_eq!(listed.due(ids.iter(), at(60)), Vec::<SessionId>::new());

    let new = SessionId::new("c");
    assert_eq!(listed.due(ids.iter().chain([&new]), at(61)), [new]);
}

// Covers: a session the daemon could not look up once loses the pull requests
// known of it, or one it never had counts as known.
// Owner: what the list holds, pure
#[test]
fn a_session_left_out_keeps_what_is_known_of_it() {
    let ids = [SessionId::new("a"), SessionId::new("b")];
    let set = SessionPullRequests::default();
    let mut listed = ListedPullRequests::new(Duration::from_secs(300));
    listed.answered(Answered {
        sets: HashMap::from([(ids[0].clone(), set.clone())]),
        left_out: vec![ids[1].clone()],
        ..Answered::default()
    });
    listed.answered(Answered {
        left_out: ids.to_vec(),
        ..Answered::default()
    });
    assert_eq!(listed.sets.get(&ids[0]), Some(&set));
    assert_eq!(ids.map(|id| listed.is_missing(&id)), [false, true]);
}

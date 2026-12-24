//! When the list asks for pull requests again.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use rho_protocol::{BranchLookup, BranchPullRequest, SessionId, SessionPullRequests};

use super::ListedPullRequests;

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
    let start = Instant::now();
    let at = |secs| start + Duration::from_secs(secs);
    let mut listed = ListedPullRequests::default();

    assert_eq!(listed.due(ids.iter(), at(0)), ids);
    listed.answered(HashMap::from([
        (ids[0].clone(), set(BranchLookup::Looking)),
        (ids[1].clone(), set(BranchLookup::None)),
    ]));
    assert_eq!(listed.due(ids.iter(), at(1)), Vec::<SessionId>::new());
    assert_eq!(listed.due(ids.iter(), at(5)), [ids[0].clone()]);
    listed.answered(HashMap::from([(ids[0].clone(), set(BranchLookup::None))]));
    assert_eq!(listed.due(ids.iter(), at(60)), Vec::<SessionId>::new());

    let new = SessionId::new("c");
    assert_eq!(listed.due(ids.iter().chain([&new]), at(61)), [new]);
}

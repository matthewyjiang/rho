use std::collections::{HashMap, HashSet};

use pretty_assertions::assert_eq;
use rho_protocol::{
    BranchLookup, BranchPullRequest, LinkedPullRequest, PullRequestId, PullRequestLinkOrigin,
    PullRequestMergeable, PullRequestReview, PullRequestRollup, PullRequestState,
    PullRequestSummary, SessionId, SessionPullRequests,
};

use super::{gather, rows, Key, Listing, Naming, Rank, Row};
use crate::tui::pull_request_view::tree::{Member, Tree};

fn id(number: u32) -> PullRequestId {
    PullRequestId::new("git.example.com", "team", "parcel", number)
}

fn link(number: u32, origin: PullRequestLinkOrigin, linked_at: u64) -> LinkedPullRequest {
    LinkedPullRequest::new(
        id(number),
        format!("https://x.y/{number}"),
        origin,
        linked_at,
    )
}

/// A top session with two workstreams, the first with a worker.
fn tree() -> Tree {
    let member = |session: &str, depth, stream| Member {
        session: SessionId::new(session),
        title: session.into(),
        folder: "/w".into(),
        depth,
        stream,
    };
    Tree {
        members: vec![
            member("top", 0, None),
            member("one", 1, Some(1)),
            member("worker", 2, Some(1)),
            member("two", 1, Some(3)),
        ],
        leads: Vec::new(),
    }
}

// Covers: a pull request several sessions link shows more than once, or
// under one that has nothing to do with it.
// Owner: pure logic.
#[test]
fn a_shared_pull_request_shows_once_under_whose_it_is() {
    use PullRequestLinkOrigin::{Agent, Branch};
    // The links of each session, and whose the pull request is.
    let cases = [
        // Whose branch it is.
        (vec![("two", Branch, 9), ("worker", Agent, 1)], "two"),
        // Else the deepest.
        (
            vec![("top", Agent, 1), ("one", Agent, 2), ("worker", Agent, 3)],
            "worker",
        ),
        // Else the first to link it.
        (vec![("one", Agent, 5), ("two", Agent, 4)], "two"),
    ];
    let tree = tree();
    for (links, owner) in cases {
        let sets: HashMap<_, _> = links
            .into_iter()
            .map(|(session, origin, at)| {
                let set = SessionPullRequests::new(None, vec![link(12, origin, at)]);
                (SessionId::new(session), set)
            })
            .collect();
        let found: Vec<_> = gather(&tree, &sets)
            .iter()
            .map(|listing| tree.members[listing.owner].title.clone())
            .collect();
        assert_eq!(found, [owner]);
    }

    // Checked out, and linked by nobody there.
    let summary = PullRequestSummary::new(
        id(12),
        "Fix",
        "https://x.y/12",
        PullRequestState::Open,
        PullRequestRollup::Passing,
        "aaaa",
        "2026",
    );
    let mut read = link(12, Agent, 1);
    read.summary = Some(summary.clone());
    let lookup = BranchLookup::Found {
        pull_request: Box::new(summary),
    };
    let branch = Some(BranchPullRequest::new(Some("fix".into()), lookup, None));
    let sets = HashMap::from([
        (
            SessionId::new("top"),
            SessionPullRequests::new(branch, Vec::new()),
        ),
        (
            SessionId::new("worker"),
            SessionPullRequests::new(None, vec![link(12, Agent, 1)]),
        ),
    ]);
    assert_eq!(gather(&tree, &sets)[0].owner, 0);

    // Under the worker, which has not read it, it stands as the top read it.
    let sets = HashMap::from([
        (
            SessionId::new("top"),
            SessionPullRequests::new(None, vec![read]),
        ),
        (
            SessionId::new("worker"),
            SessionPullRequests::new(None, vec![link(12, Agent, 1)]),
        ),
    ]);
    let found = gather(&tree, &sets);
    assert_eq!((found[0].owner, found[0].rank), (2, Rank::Passed));
}

// Covers: one that conflicts or misses a review counts as ready, a draft
// does, or either is said before the forge has worked it out.
// Owner: pure logic.
#[test]
fn says_conflicts_and_ready_only_of_what_the_forge_worked_out() {
    use PullRequestMergeable::{Clean, Conflicting, Undetermined};
    use PullRequestReview::{Approved, ChangesRequested, Required};
    use PullRequestRollup::{Failing, Passing, Pending};
    use PullRequestState::{Draft, Merged, Open};
    let cases = [
        (Open, Passing, Some((Clean, Approved)), Rank::Ready),
        (
            Open,
            Passing,
            Some((Clean, PullRequestReview::None)),
            Rank::Ready,
        ),
        (
            Open,
            PullRequestRollup::None,
            Some((Clean, Approved)),
            Rank::Ready,
        ),
        (Open, Passing, Some((Clean, Required)), Rank::Passed),
        (Open, Passing, Some((Clean, ChangesRequested)), Rank::Passed),
        (Open, Passing, Some((Undetermined, Approved)), Rank::Passed),
        (Open, Passing, None, Rank::Passed),
        (Open, Pending, Some((Clean, Approved)), Rank::Running),
        (
            Open,
            Pending,
            Some((Conflicting, Approved)),
            Rank::Conflicts,
        ),
        (Open, Failing, Some((Conflicting, Approved)), Rank::Failing),
        (Draft, Passing, Some((Clean, Approved)), Rank::Draft),
        (Draft, Passing, Some((Conflicting, Approved)), Rank::Draft),
        (Merged, Passing, None, Rank::Merged),
    ];
    for (state, rollup, merge, expected) in cases {
        let mut summary = PullRequestSummary::new(
            id(12),
            "Fix",
            "https://x.y/12",
            state,
            rollup,
            "aaaa",
            "2026",
        );
        (summary.mergeable, summary.review) = merge.unzip();
        assert_eq!(
            Rank::of(Some(&summary), None),
            expected,
            "{state:?} {rollup:?} {merge:?}"
        );
    }
}

// Covers: one that needs work is below one that does not, an ended one is
// among those open, or a fold hides or shows the wrong ones.
// Owner: pure logic.
#[test]
fn rows_go_by_what_presses_and_fold_the_rest() {
    let listing = |number, rank, owner| Listing {
        id: id(number),
        title: String::new(),
        rank,
        owner,
    };
    let listings = vec![
        listing(1, Rank::Merged, 2),
        listing(2, Rank::Draft, 1),
        listing(3, Rank::Running, 3),
        listing(4, Rank::Passed, 1),
        listing(5, Rank::FailingDraft, 0),
        listing(6, Rank::Closed, 1),
        listing(7, Rank::Failing, 3),
        listing(8, Rank::Merged, 3),
        listing(9, Rank::Ready, 3),
        listing(10, Rank::Conflicts, 1),
    ];
    let one = Key::Ended(SessionId::new("one"));
    let say = |tree: &Tree, open: &HashSet<Key>| -> Vec<String> {
        rows(tree, listings.clone(), open)
            .iter()
            .map(|row| match row {
                Row::PullRequest(listing) => format!("{}", listing.id.number),
                Row::Drafts { count, .. } => format!("drafts {count}"),
                Row::Ended {
                    stream,
                    merged,
                    closed,
                    ..
                } => format!("{stream:?} {merged} {closed}"),
            })
            .collect()
    };
    assert_eq!(
        say(&tree(), &HashSet::new()),
        [
            "7",
            "10",
            "5",
            "9",
            "4",
            "3",
            "drafts 1",
            "Some(1) 1 1",
            "Some(3) 1 0"
        ]
    );
    assert_eq!(
        say(&tree(), &HashSet::from([Key::Drafts, one])),
        [
            "7",
            "10",
            "5",
            "9",
            "4",
            "3",
            "drafts 1",
            "2",
            "Some(1) 1 1",
            "1",
            "6",
            "Some(3) 1 0"
        ]
    );
    // An orchestrator's workers are no workstreams.
    let mut flat = tree();
    for member in &mut flat.members[1..] {
        member.depth = 1;
    }
    assert_eq!(
        say(&flat, &HashSet::new()),
        ["7", "10", "5", "9", "4", "3", "drafts 1", "None 2 1"]
    );
}

// Covers: a row names a repository where all have the same, or leaves out
// what tells two apart.
// Owner: pure logic.
#[test]
fn names_as_much_of_the_repository_as_tells_them_apart() {
    let of = |owner: &str, name: &str| Listing {
        id: PullRequestId::new("git.example.com", owner, name, 7),
        title: String::new(),
        rank: Rank::Open,
        owner: 0,
    };
    for (listings, name) in [
        (vec![of("team", "a"), of("team", "a")], "#7"),
        (vec![of("team", "a"), of("team", "b")], "a #7"),
        (vec![of("team", "a"), of("fork", "a")], "team/a #7"),
    ] {
        assert_eq!(Naming::of(&listings).name(&listings[0].id), name);
    }
}

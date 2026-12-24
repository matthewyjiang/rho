use pretty_assertions::assert_eq;
use rho_protocol::{
    BranchLookup, BranchPullRequest, HostPath, PullRequestId, PullRequestRollup, PullRequestState,
    PullRequestSummary, RepoPullRequest, SessionPullRequests,
};

use super::one_of_repos;

fn found(number: u32, state: PullRequestState) -> BranchPullRequest {
    let summary = PullRequestSummary::new(
        PullRequestId::new("git.example.com", "team", "parcel", number),
        "Fix",
        format!("https://x.y/{number}"),
        state,
        PullRequestRollup::Passing,
        "aaaa",
        "2026",
    );
    let lookup = BranchLookup::Found {
        pull_request: Box::new(summary),
    };
    BranchPullRequest::new(Some("fix".into()), lookup, None)
}

// Covers: a merged pull request stands for the folder while another of its
// repositories has an open one.
// Owner: pure logic.
#[test]
fn an_open_one_stands_for_the_folder() {
    use PullRequestState::{Draft, Merged, Open};
    for (states, shown) in [
        (&[Merged, Open, Draft][..], Some(1)),
        (&[Merged, Merged], Some(0)),
        (&[], None),
    ] {
        let repos = (0..)
            .zip(states)
            .map(|(number, state)| {
                RepoPullRequest::new(HostPath::new(format!("/{number}")), found(number, *state))
            })
            .collect();
        let set = SessionPullRequests::default().with_repos(
            repos, /*repos_left_out*/ 0, /*repos_cut_short*/ false,
        );
        let one = one_of_repos(&set).map(|(_, pr)| pr.id.number);
        assert_eq!(one, shown, "{states:?}");
    }
}

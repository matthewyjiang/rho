use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use crossterm::event::Event;
use pretty_assertions::assert_eq;
use rho_protocol::{
    BranchLookup, BranchPullRequest, LinkedPullRequest, PullRequestDetail, PullRequestId,
    PullRequestLinkOrigin, PullRequestMergeable, PullRequestReview, PullRequestRollup,
    PullRequestState, PullRequestSummary, PullRequestTarget, PullRequestTrouble,
    SessionPullRequests,
};

use super::{
    command_may_change_pr, tone, Answer, Ask, Asked, Interest, Mark, PullRequests, Subject,
    LIST_EVERY, LOOKING_EVERY, SHOW_EVERY,
};
use crate::tui::statusline::{CwdExtra, CwdExtraTone};

fn id(number: u32) -> PullRequestId {
    PullRequestId::new("git.example.com", "team", "parcel", number)
}

fn url(number: u32) -> String {
    format!("https://git.example.com/team/parcel/pulls/{number}")
}

fn summary(number: u32, state: PullRequestState, rollup: PullRequestRollup) -> PullRequestSummary {
    PullRequestSummary::new(
        id(number),
        "Fix",
        url(number),
        state,
        rollup,
        "8f2c",
        "2026",
    )
}

fn looked_up(lookup: BranchLookup) -> Option<BranchPullRequest> {
    Some(BranchPullRequest::new(Some("fix".into()), lookup, None))
}

fn found(number: u32) -> Option<BranchPullRequest> {
    looked_up(BranchLookup::Found {
        pull_request: Box::new(summary(
            number,
            PullRequestState::Open,
            PullRequestRollup::Pending,
        )),
    })
}

fn link(number: u32, linked_at: u64) -> LinkedPullRequest {
    LinkedPullRequest::new(
        id(number),
        url(number),
        PullRequestLinkOrigin::Agent,
        linked_at,
    )
}

fn shows(number: u32) -> Mark {
    Mark::Show(CwdExtra::new(format!(" #{number}"), CwdExtraTone::Dim))
}

// Covers: ready and failing are said only of what the daemon read: a
// conflict or an objection beats passing checks, and an open pull request
// whose detail is missing or of an older summary is not called ready.
// Owner: pull request tone policy
#[test]
fn tone_says_only_what_was_read() {
    use CwdExtraTone::{Accent, Dim, Error, Plain, Success};
    use PullRequestMergeable::{Clean, Conflicting, Undetermined};
    use PullRequestReview as Review;
    use PullRequestRollup::{Failing, None as NoChecks, Passing, Pending};
    use PullRequestState::{Closed, Draft, Merged, Open};
    let cases = [
        (Open, Passing, Some((Review::Approved, Clean)), Success),
        (Open, NoChecks, Some((Review::None, Clean)), Success),
        (Open, Passing, Some((Review::Required, Clean)), Dim),
        (Open, Passing, Some((Review::Approved, Undetermined)), Dim),
        (Open, Passing, Some((Review::Approved, Conflicting)), Error),
        (
            Open,
            Passing,
            Some((Review::ChangesRequested, Clean)),
            Error,
        ),
        (Open, Passing, None, Dim),
        (Open, Pending, Some((Review::Approved, Clean)), Dim),
        (Open, Failing, None, Error),
        (Draft, Passing, Some((Review::None, Clean)), Dim),
        (Draft, Failing, None, Error),
        (Merged, Failing, None, Accent),
        (Closed, Failing, None, Plain),
    ];
    for (state, rollup, read, expected) in cases {
        let pr = summary(12, state, rollup);
        let detail = read.map(|(review, mergeable)| {
            let mut detail = PullRequestDetail::new(pr.clone(), 0);
            detail.review = review;
            detail.mergeable = mergeable;
            detail
        });
        assert_eq!(
            tone(&pr, detail.as_ref()),
            expected,
            "{state:?} {rollup:?} {read:?}"
        );
    }

    let mut old = PullRequestDetail::new(summary(12, Open, Pending), 0);
    old.review = Review::Approved;
    old.mergeable = Clean;
    assert_eq!(tone(&summary(12, Open, Passing), Some(&old)), Dim);
}

// Covers: the branch's pull request wins over linked ones, the newest link
// stands in for it, and a set that says nothing of the branch checked out
// leaves the number as it is.
// Owner: pull request choice policy
#[test]
fn marks_the_branch_then_the_newest_link() {
    let links = || vec![link(15, 20), link(13, 10)];
    let cases = [
        (found(12), links(), Some("fix"), shows(12)),
        (
            looked_up(BranchLookup::None),
            links(),
            Some("fix"),
            shows(15),
        ),
        (
            looked_up(BranchLookup::None),
            Vec::new(),
            Some("fix"),
            Mark::Clear,
        ),
        (
            looked_up(BranchLookup::Looking),
            links(),
            Some("fix"),
            Mark::Keep,
        ),
        (None, links(), Some("fix"), Mark::Keep),
        (found(12), links(), Some("other"), Mark::Keep),
        (
            Some(BranchPullRequest::new(None, BranchLookup::NotGit, None)),
            links(),
            None,
            shows(15),
        ),
    ];
    for (branch, linked, checked_out, expected) in cases {
        let pull_requests = PullRequests {
            set: SessionPullRequests::new(branch, linked),
            ..PullRequests::default()
        };
        assert_eq!(
            pull_requests.mark(checked_out),
            expected,
            "{:?} on {checked_out:?}",
            pull_requests.set
        );
    }
}

// Covers: only a terminal that said it has the focus gets the frequent
// read, of the pull request shown, and each ask comes round at its own pace.
// Owner: pull request ask policy
#[test]
fn asks_closely_only_with_the_focus() {
    let subject = || Subject::Folder(PathBuf::from("/work"));
    let shown = |target| Ask {
        subject: subject(),
        interest: Interest::Shown(target),
    };
    let listed = Ask {
        subject: subject(),
        interest: Interest::Listed,
    };
    let mut pull_requests = PullRequests::default();
    assert_eq!(pull_requests.ask(subject(), Some("fix")), listed);

    pull_requests.observe_focus(&Event::FocusGained);
    let branch = shown(PullRequestTarget::Branch);
    assert_eq!(pull_requests.ask(subject(), Some("fix")), branch);
    pull_requests.replaced(SessionPullRequests::new(
        looked_up(BranchLookup::None),
        vec![link(15, 20)],
    ));
    assert_eq!(
        pull_requests.ask(subject(), Some("fix")),
        shown(PullRequestTarget::Linked {
            pull_request: url(15)
        })
    );

    pull_requests.observe_focus(&Event::FocusLost);
    assert_eq!(pull_requests.ask(subject(), Some("fix")), listed);

    let now = Instant::now();
    let after = |pull_requests: &mut PullRequests, ask: &Ask| {
        pull_requests.asked = Some((ask.clone(), now));
        pull_requests.due_in(ask, now)
    };
    assert_eq!(after(&mut pull_requests, &listed), LIST_EVERY);
    assert_eq!(pull_requests.due_in(&branch, now), Duration::ZERO);
    assert_eq!(after(&mut pull_requests, &branch), SHOW_EVERY);
    pull_requests.set.branch = looked_up(BranchLookup::Looking);
    assert_eq!(after(&mut pull_requests, &listed), LOOKING_EVERY);
    // Paused or failing reads are not asked for faster.
    pull_requests.set.branch.as_mut().unwrap().trouble = Some(PullRequestTrouble::NotInstalled);
    assert_eq!(after(&mut pull_requests, &listed), LIST_EVERY);
}

// Covers: an answer asked for before an event does not undo it.
// Owner: pull request state
#[test]
fn an_event_outlives_an_earlier_ask() {
    let event = SessionPullRequests::new(found(12), Vec::new());
    let mut pull_requests = PullRequests::default();
    let stale = Asked {
        events: pull_requests.events,
        answer: Some(Answer {
            set: SessionPullRequests::default(),
            detail: None,
        }),
    };
    pull_requests.replaced(event.clone());
    pull_requests.answered(stale);
    assert_eq!(pull_requests.set, event);
}

#[test]
fn command_may_change_pr_detects_gh_pr_and_git_push() {
    // Covers: gh pr / git push after flags and wrappers refetch; other git/gh do not
    // Owner: pull request asks
    let cases = [
        ("gh pr create --title x", true),
        ("gh --repo o/r pr create", true),
        ("gh --hostname github.com pr merge", true),
        ("/usr/bin/gh pr merge", true),
        ("sudo gh pr create", true),
        ("FOO=1 gh pr view", true),
        ("cd src && gh pr create", true),
        ("git push origin HEAD", true),
        ("git -C repo push", true),
        ("git --no-pager push", true),
        ("git.exe push", true),
        ("git.ExE push", true),
        (r"C:\Git\cmd\git.EXE push", true),
        ("gh issue create", false),
        ("git commit -m ready", false),
        ("git --no-pager status", false),
        ("git status", false),
        ("ls", false),
    ];
    for (command, expected) in cases {
        assert_eq!(command_may_change_pr(command), expected, "{command}");
    }
}

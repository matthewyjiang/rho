use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use crossterm::event::{Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use pretty_assertions::assert_eq;
use rho_protocol::{
    BranchLookup, BranchPullRequest, HostPath, LinkedPullRequest, PullRequestDetail, PullRequestId,
    PullRequestLinkOrigin, PullRequestMergeable, PullRequestRead, PullRequestReview,
    PullRequestRollup, PullRequestState, PullRequestSummary, PullRequestTrouble, RepoPullRequest,
    SessionPullRequests,
};

use super::{
    command_may_change_pr, tone, Answer, Ask, Asked, Focus, Interest, Mark, Outcome, PullRequests,
    Subject, LIST_EVERY, LOOKING_EVERY, SHOW_EVERY, USED_FOR,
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

fn looking(trouble: PullRequestTrouble) -> Option<BranchPullRequest> {
    let mut branch = looked_up(BranchLookup::Looking);
    branch.as_mut().unwrap().trouble = Some(trouble);
    branch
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
// whose detail is missing or of an older commit is not called ready.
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

    let mut read = PullRequestDetail::new(summary(12, Open, Passing), 0);
    read.review = Review::Approved;
    read.mergeable = Clean;
    let mut listed = summary(12, Open, Passing);
    listed.updated_at = "2027".into();
    assert_eq!(tone(&listed, Some(&read)), Success, "a later summary");
    listed.head_oid = "1d7b".into();
    assert_eq!(tone(&listed, Some(&read)), Dim, "a new commit");
    listed.head_oid = String::new();
    read.summary.head_oid = String::new();
    assert_eq!(tone(&listed, Some(&read)), Dim, "commits not known");
    listed.updated_at = read.summary.updated_at.clone();
    assert_eq!(tone(&listed, Some(&read)), Success, "nothing changed");
}

// Covers: the branch's pull request wins over linked ones, the newest link
// stands in for it, then the pull request of a repository the folder holds,
// named by its repository; and a set that says nothing of the branch checked
// out leaves the number as it is.
// Owner: pull request choice policy
#[test]
fn marks_the_branch_then_the_newest_link() {
    let links = || vec![link(15, 20), link(13, 10)];
    let named = |number| {
        let text = format!(" parcel #{number}");
        Mark::Show(CwdExtra::new(text, CwdExtraTone::Dim))
    };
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
        (
            looking(PullRequestTrouble::NotInstalled {
                host: "git.example.com".into(),
            }),
            links(),
            Some("fix"),
            shows(15),
        ),
        (
            looking(PullRequestTrouble::NotInstalled {
                host: "git.example.com".into(),
            }),
            Vec::new(),
            Some("fix"),
            Mark::Keep,
        ),
        (
            looking(PullRequestTrouble::Paused {
                host: "git.example.com".into(),
                remaining: 50,
                floor: 50,
                resets_at: 0,
            }),
            links(),
            Some("fix"),
            Mark::Keep,
        ),
        (
            Some(BranchPullRequest::new(None, BranchLookup::NotGit, None)),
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
            named(15),
        ),
    ];
    let cases = cases.map(|(branch, linked, checked_out, expected)| {
        let set = SessionPullRequests::new(branch, linked);
        (set, checked_out, expected)
    });
    let in_folder = |linked| {
        let not_git = BranchPullRequest::new(None, BranchLookup::NotGit, None);
        let repo = RepoPullRequest::new(HostPath::new("/w/parcel"), found(12).unwrap());
        SessionPullRequests::new(Some(not_git), linked).with_repos(
            vec![repo],
            /*repos_left_out*/ 0,
            /*repos_cut_short*/ false,
        )
    };
    let holding = [
        (in_folder(links()), None, named(15)),
        (in_folder(Vec::new()), None, named(12)),
    ];
    for (set, checked_out, expected) in cases.into_iter().chain(holding) {
        let pull_requests = PullRequests {
            set,
            ..PullRequests::new(Focus::Lost)
        };
        assert_eq!(
            pull_requests.mark(checked_out),
            expected,
            "{:?} on {checked_out:?}",
            pull_requests.set
        );
    }
}

// Covers: a terminal that reports its focus gets the frequent read by that
// alone; one that never does gets it for a while after launch, a key or a
// click, and not once it was left alone. A fresh read is one either way.
// Owner: pull request ask policy
#[test]
fn asks_closely_while_looked_at() {
    use Interest::{Listed, Shown};
    let launch = Instant::now();
    let left_alone = launch + USED_FOR;
    let key = Event::Key(crossterm::event::KeyEvent::new(
        KeyCode::Char('a'),
        KeyModifiers::NONE,
    ));
    let mouse = |kind| {
        Event::Mouse(MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        })
    };
    let cases = [
        (None, launch, Shown),
        (None, left_alone - Duration::from_millis(1), Shown),
        (None, left_alone, Listed),
        (Some(key.clone()), left_alone, Shown),
        (Some(key.clone()), left_alone + USED_FOR, Listed),
        (
            Some(mouse(MouseEventKind::Down(MouseButton::Left))),
            left_alone,
            Shown,
        ),
        // The pointer may only pass over it.
        (Some(mouse(MouseEventKind::Moved)), left_alone, Listed),
        (Some(Event::FocusGained), left_alone + USED_FOR, Shown),
        (Some(Event::FocusLost), launch, Listed),
    ];
    let asks = |pull_requests: &PullRequests, now| {
        pull_requests
            .ask(Subject::Folder(PathBuf::from("/work")), now)
            .interest
    };
    for (event, now, expected) in cases {
        let mut pull_requests = PullRequests::new(Focus::Unreported { used: launch });
        if let Some(event) = &event {
            pull_requests.observe(event, left_alone);
        }
        assert_eq!(
            asks(&pull_requests, now),
            expected,
            "{event:?} {:?} after launch",
            now - launch
        );
    }

    let mut pull_requests = PullRequests::new(Focus::Lost);
    pull_requests.observe(&key, launch);
    assert_eq!(asks(&pull_requests, launch), Listed, "a key without focus");
    for (owed, expected) in [
        (Some(PullRequestRead::Cached), Listed),
        (Some(PullRequestRead::Fresh), Shown),
    ] {
        pull_requests.owed = owed;
        assert_eq!(asks(&pull_requests, launch), expected, "{owed:?} owed");
    }
}

// Covers: each ask comes round at its own pace, and at once when it changes.
// Owner: pull request ask policy
#[test]
fn asks_again_at_the_pace_of_the_ask() {
    let ask = |interest| Ask {
        subject: Subject::Folder(PathBuf::from("/work")),
        interest,
    };
    let (listed, shown) = (ask(Interest::Listed), ask(Interest::Shown));
    let mut pull_requests = PullRequests::new(Focus::Lost);
    let now = Instant::now();
    let after = |pull_requests: &mut PullRequests, ask: &Ask| {
        pull_requests.asked = Some((ask.clone(), now));
        pull_requests.due_in(ask, now)
    };
    assert_eq!(after(&mut pull_requests, &listed), LIST_EVERY);
    assert_eq!(pull_requests.due_in(&shown, now), Duration::ZERO);
    assert_eq!(after(&mut pull_requests, &shown), SHOW_EVERY);
    pull_requests.set.branch = looked_up(BranchLookup::Looking);
    assert_eq!(after(&mut pull_requests, &listed), LOOKING_EVERY);
    // Paused or failing reads are not asked for faster.
    pull_requests.set.branch = looking(PullRequestTrouble::NotInstalled {
        host: "git.example.com".into(),
    });
    assert_eq!(after(&mut pull_requests, &listed), LIST_EVERY);
}

// Covers: an answer asked for before an event does not undo it, and the
// detail the event outdated is asked for again.
// Owner: pull request state
#[test]
fn an_event_outlives_an_earlier_ask() {
    let event = SessionPullRequests::new(found(12), Vec::new());
    let mut pull_requests = PullRequests::new(Focus::Gained);
    let stale = Asked {
        changes: pull_requests.changes,
        outcome: Outcome::Answered(Answer {
            set: SessionPullRequests::default(),
            detail: None,
        }),
    };
    pull_requests.replaced(event.clone());
    pull_requests.ended(stale, Some("fix"), Instant::now());
    assert_eq!(
        (pull_requests.set, pull_requests.owed),
        (event, Some(PullRequestRead::Cached))
    );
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

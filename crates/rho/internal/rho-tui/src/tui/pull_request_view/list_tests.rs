use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use rho_protocol::{
    BranchLookup, BranchPullRequest, HostPath, LinkedPullRequest, PullRequestId,
    PullRequestLinkOrigin, PullRequestRollup, PullRequestState, PullRequestSummary,
    PullRequestTrouble, RepoPullRequest, SessionId, SessionPullRequests,
};

use super::{List, ListKey};
use crate::tui::{
    listed_pull_requests::Answered,
    pull_request_view::tree::{Member, Tree},
};

fn id(number: u32) -> PullRequestId {
    PullRequestId::new("git.example.com", "team", "parcel", number)
}

fn set(pull_requests: &[(u32, PullRequestState, PullRequestRollup)]) -> SessionPullRequests {
    let linked = pull_requests.iter().map(|&(number, state, rollup)| {
        let url = format!("https://x.y/{number}");
        let origin = PullRequestLinkOrigin::Agent;
        let mut link = LinkedPullRequest::new(id(number), &url, origin, /*linked_at*/ 1);
        link.summary = Some(PullRequestSummary::new(
            id(number),
            "Fix",
            url,
            state,
            rollup,
            "aaaa",
            "2026",
        ));
        link
    });
    SessionPullRequests::new(None, linked.collect())
}

/// The list of a session `top` that started `child`.
fn list() -> List {
    let member = |session: &str, depth, stream| Member {
        session: SessionId::new(session),
        title: session.into(),
        folder: "/w".into(),
        depth,
        stream,
    };
    let tree = Tree {
        members: vec![member("top", 0, None), member("child", 1, Some(1))],
        leads: Vec::new(),
    };
    List::new(tree, SessionPullRequests::default())
}

fn answer(list: &mut List, sets: Vec<(&str, SessionPullRequests)>) {
    let sets: HashMap<_, _> = sets
        .into_iter()
        .map(|(session, set)| (SessionId::new(session), set))
        .collect();
    list.answered(Answered {
        sets,
        ..Answered::default()
    });
}

fn press(list: &mut List, code: KeyCode) -> ListKey {
    list.key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// The pull request `Enter` opens.
fn opens(list: &mut List) -> Option<u32> {
    match press(list, KeyCode::Enter) {
        ListKey::Open(id, _) => Some(id.number),
        ListKey::Handled | ListKey::Unhandled => None,
    }
}

// Covers: Enter on a list nobody moved in opens the one that was on top
// before a later read put another there; or a row someone went to loses the
// selection as the order changes, or goes out of sight.
// Owner: pure logic.
#[test]
fn selects_the_first_row_until_someone_chooses_another() {
    use PullRequestRollup::{Failing, Passing, Pending};
    use PullRequestState::Open;
    let mut list = list();
    answer(
        &mut list,
        vec![("top", set(&[(1, Open, Passing), (2, Open, Pending)]))],
    );
    answer(&mut list, vec![("child", set(&[(3, Open, Failing)]))]);
    assert_eq!(opens(&mut list), Some(3));
    assert!(!list.take_moved(), "the first row is where it was");

    press(&mut list, KeyCode::Down);
    answer(
        &mut list,
        vec![("top", set(&[(1, Open, Pending), (2, Open, Failing)]))],
    );
    assert_eq!(opens(&mut list), Some(1));
    assert!(list.take_moved());
}

// Covers: going back to the list after `/pr <number>` selects another row
// where that one is folded away, or after a search for spaces alone.
// Owner: pure logic.
#[test]
fn selecting_one_takes_it_out_of_its_fold() {
    use PullRequestRollup::Passing;
    use PullRequestState::{Draft, Merged, Open};
    for state in [Draft, Merged] {
        let mut list = list();
        answer(
            &mut list,
            vec![("top", set(&[(1, Open, Passing), (2, state, Passing)]))],
        );
        press(&mut list, KeyCode::Char(' '));
        list.select(&id(2));
        assert_eq!(opens(&mut list), Some(2), "{state:?}");
    }
}

// Covers: a list with no rows says there are none before that is known, or
// says neither that a lookup failed nor why it will not go on.
// Owner: pure logic.
#[test]
fn a_list_with_no_rows_says_why_once_nothing_is_looked_up() {
    let failed = || {
        Some(PullRequestTrouble::Failed {
            message: "signed out".into(),
        })
    };
    let holding = |lookup, trouble| {
        let not_git = BranchPullRequest::new(None, BranchLookup::NotGit, None);
        let branch = BranchPullRequest::new(Some("fix".into()), lookup, trouble);
        let repo = RepoPullRequest::new(HostPath::new("/w/a"), branch);
        SessionPullRequests::new(Some(not_git), Vec::new()).with_repos(
            vec![repo],
            /*repos_left_out*/ 12,
            /*repos_cut_short*/ false,
        )
    };
    let looking = || holding(BranchLookup::Looking, None);
    let none = || holding(BranchLookup::None, None);
    let troubled = || holding(BranchLookup::Looking, failed());
    // The top session's set, that of its child if it has one and is read,
    // whether it loads, and whether it says why the lookup failed.
    for (top, child, loading, says_why) in [
        (SessionPullRequests::default(), None, true, false),
        (looking(), None, true, false),
        (none(), None, false, false),
        (troubled(), None, false, true),
        (none(), Some(None), true, false),
        (
            SessionPullRequests::default(),
            Some(Some(none())),
            true,
            false,
        ),
        (none(), Some(Some(none())), false, false),
        (none(), Some(Some(troubled())), false, true),
    ] {
        let mut tree = list().tree;
        if child.is_none() {
            tree.members.truncate(1);
            // Its only other is a lead, whose work is not listed.
            tree.leads = vec!["lead".into()];
        }
        let case = format!("{top:?} {child:?}");
        let has_child = child.is_some();
        let mut list = List::new(tree, top.clone());
        if has_child {
            answer(&mut list, vec![("top", top)]);
        }
        if let Some(Some(child)) = child {
            answer(&mut list, vec![("child", child)]);
        }
        assert_eq!(list.is_loading(), loading, "{case}");
        let text = list.no_rows_text(/*now*/ 0);
        assert_eq!(text.contains("signed out"), says_why, "{case}: {text}");

        assert!(list.stopped("it ended"), "{case}");
        assert!(!list.stopped("it ended"), "{case}: told twice");
        let text = list.no_rows_text(/*now*/ 0);
        assert_eq!(text.contains("it ended"), loading, "{case}: {text}");
    }
}

// Covers: the list is taken for all of it though the daemon leaves some
// repositories out, or counts those of a folder once for each session in it.
// Owner: pure logic.
#[test]
fn counts_the_repositories_left_out_once_for_each_folder() {
    // The sessions work in `/w`, and were read a moment apart.
    let set = |left_out| {
        SessionPullRequests::default().with_repos(
            Vec::new(),
            left_out,
            /*repos_cut_short*/ false,
        )
    };
    let mut list = list();
    answer(&mut list, vec![("top", set(12)), ("child", set(11))]);
    assert_eq!(list.repos_left_out(), 12);
    list.tree.members[1].folder = "/v".into();
    assert_eq!(list.repos_left_out(), 23);
}

// Covers: a row goes on saying what another session that links the pull
// request last read, after a newer read of it.
// Owner: pure logic.
#[test]
fn a_read_for_one_session_counts_for_all_that_link_it() {
    use PullRequestRollup::{Failing, Passing, Pending};
    use PullRequestState::Open;
    let mut list = list();
    let running = || set(&[(1, Open, Pending)]);
    let mut top = running();
    top.linked.extend(set(&[(2, Open, Passing)]).linked);
    answer(&mut list, vec![("top", top), ("child", running())]);
    assert_eq!(opens(&mut list), Some(2));

    // Alone, or as an answer for some of the sessions.
    let failing = || set(&[(1, Open, Failing)]);
    list.show_set(&SessionId::new("child"), failing());
    press(&mut list, KeyCode::Home);
    assert_eq!(opens(&mut list), Some(1));

    answer(
        &mut list,
        vec![("top", set(&[(1, Open, Pending), (2, Open, Passing)]))],
    );
    press(&mut list, KeyCode::Home);
    assert_eq!(opens(&mut list), Some(2));
    answer(&mut list, vec![("child", failing())]);
    press(&mut list, KeyCode::Home);
    assert_eq!(opens(&mut list), Some(1));
}

// Covers: the end of a long search, where one types, is off the panel.
// Owner: pure logic.
#[test]
fn a_long_search_shows_its_end() {
    let mut list = list();
    list.paste(&"keep typed text out of requests ".repeat(5));
    list.paste("END");
    for width in [49, 69, 109] {
        let lines = list.pinned_lines(width, /*said*/ None);
        let search = lines.last().unwrap();
        assert!(search.width() <= width, "{search}");
        assert!(search.to_string().contains("END"), "{search}");
    }
}

// Covers: a search for what a row says of a pull request misses some that say
// it, as a failing draft says both.
// Owner: pure logic.
#[test]
fn finds_a_failing_draft_by_either_word() {
    use PullRequestRollup::{Failing, Passing};
    use PullRequestState::{Draft, Open};
    for (search, expected) in [("draft", 2), ("failing", 2), ("passed", 1)] {
        let mut list = list();
        answer(
            &mut list,
            vec![("top", set(&[(1, Open, Passing), (2, Draft, Failing)]))],
        );
        list.paste(search);
        assert_eq!(list.rows().len(), 1, "{search}");
        assert_eq!(opens(&mut list), Some(expected), "{search}");
    }
}

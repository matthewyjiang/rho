use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use rho_protocol::{
    LinkedPullRequest, PullRequestId, PullRequestLinkOrigin, PullRequestRollup, PullRequestState,
    PullRequestSummary, SessionId, SessionPullRequests,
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
        depth,
        stream,
    };
    List::new(Tree {
        members: vec![member("top", 0, None), member("child", 1, Some(1))],
        leads: Vec::new(),
    })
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

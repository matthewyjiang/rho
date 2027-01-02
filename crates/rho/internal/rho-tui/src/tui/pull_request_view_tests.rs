use std::time::{Duration, Instant};

use crossterm::event::KeyCode;
use pretty_assertions::assert_eq;
use ratatui::style::Style;
use rho_protocol::{
    BranchLookup, BranchPullRequest, HostPath, LinkedPullRequest, PullRequestActionKind,
    PullRequestCheck, PullRequestCheckStatus, PullRequestDetail, PullRequestId,
    PullRequestLinkOrigin, PullRequestMergeMethod, PullRequestMergeable, PullRequestPost,
    PullRequestRepoHead, PullRequestReview, PullRequestRollup, PullRequestState,
    PullRequestSummary, PullRequestTarget, PullRequestVerdict, RepoPullRequest, SessionId,
    SessionPullRequests,
};

use super::{
    act::{Act, Ended},
    body::{reviewers, strip_line, without_comments},
    listed::listed,
    prompt::{Asked, Confirm, Enter, Linker, Mode},
    tree::{Member, Tree},
    CommentDrafts, PullRequestView, Scope, AT_A_GLANCE,
};
use crate::tui::{
    panels::{
        tests::{assert_one_meaning_per_key, pressing},
        View,
    },
    pull_requests::{Answer, Sent, Subject},
    tests::test_app,
    Theme,
};

fn id(number: u32) -> PullRequestId {
    PullRequestId::new("git.example.com", "team", "parcel", number)
}

fn summary(number: u32, head_oid: &str) -> PullRequestSummary {
    PullRequestSummary::new(
        id(number),
        "Fix",
        format!("https://git.example.com/team/parcel/pulls/{number}"),
        PullRequestState::Open,
        PullRequestRollup::Passing,
        head_oid,
        "2026",
    )
}

fn link(number: u32) -> LinkedPullRequest {
    LinkedPullRequest::new(
        id(number),
        format!("https://git.example.com/team/parcel/pulls/{number}"),
        PullRequestLinkOrigin::Agent,
        /*linked_at*/ 1,
    )
}

fn member(session: &str, depth: usize) -> Member {
    Member {
        session: SessionId::new(session),
        title: session.into(),
        folder: "/w".into(),
        depth,
        stream: None,
    }
}

fn set(branch: PullRequestSummary, linked: Vec<LinkedPullRequest>) -> SessionPullRequests {
    let lookup = BranchLookup::Found {
        pull_request: Box::new(branch),
    };
    SessionPullRequests::new(
        Some(BranchPullRequest::new(Some("fix".into()), lookup, None)),
        linked,
    )
}

// Covers: an Enter typed before the merge question could be read answers it,
// or one of a burst that began before it.
// Owner: pure logic; the clock is the test's.
#[test]
fn enter_answers_only_after_a_pause() {
    let start = Instant::now();
    let hold = Confirm::new(id(12), Asked::Unlink(Vec::new()), start)
        .opens_in(start)
        .unwrap();
    let almost = hold - Duration::from_millis(1);
    // Enters, each after the one before by so long, and what they do.
    let cases: [&[(Duration, Enter)]; 3] = [
        &[(hold, Enter::Confirms)],
        &[(Duration::ZERO, Enter::TooEarly), (hold, Enter::Confirms)],
        &[
            (almost, Enter::TooEarly),
            (almost, Enter::TooEarly),
            (hold, Enter::Confirms),
        ],
    ];
    for enters in cases {
        let mut confirm = Confirm::new(id(12), Asked::Unlink(Vec::new()), start);
        let mut now = start;
        let mut answers = Vec::new();
        for (after, _) in enters {
            now += *after;
            confirm.tick(now);
            answers.push((*after, confirm.enter(now)));
        }
        assert_eq!(answers, enters);
    }
}

// Covers: the merge question stays open after a push, so Enter merges a
// commit nobody looked at, or a read that found nothing new closes it.
// Owner: pure logic; the daemon's refusal is the PTY scenario's.
#[test]
fn a_new_commit_closes_the_merge_question() {
    let across = |other: &str| {
        let mut summary = summary(12, "aaaa");
        summary.repos = [("app", "aaaa"), ("client", other)]
            .map(|(name, head)| PullRequestRepoHead::new("team", name, head))
            .to_vec();
        summary.seen = Some(other.to_owned());
        summary
    };
    for (saw, now, stays) in [
        (summary(12, "aaaa"), summary(12, "aaaa"), true),
        (summary(12, "aaaa"), summary(12, ""), true),
        (summary(12, "aaaa"), summary(12, "bbbb"), false),
        (across("cccc"), across("cccc"), true),
        (across("cccc"), across("dddd"), false),
    ] {
        let mut detail = PullRequestDetail::new(saw.clone(), /*read_at*/ 1);
        detail.actions = vec![PullRequestActionKind::Merge];
        detail.merge_methods = vec![PullRequestMergeMethod::Squash];
        let mut view = PullRequestView::new(
            set(saw.clone(), Vec::new()),
            Some(id(12)),
            CommentDrafts::default(),
            /*under_way*/ None,
        );
        view.show_detail(Box::new(detail));
        view.ask_to_merge(Instant::now());
        assert!(matches!(view.mode, Mode::Confirm(_)));

        view.show_set(set(now.clone(), Vec::new()));
        assert_eq!(
            matches!(view.mode, Mode::Confirm(_)),
            stays,
            "{saw:?}, then {now:?}"
        );
    }
}

// Covers: an act that ends after the TUI moved to another session shows the
// old session's pull requests as the new one's.
// Owner: app state; the PTY fixture can't hold an act across a switch without
// a timed forge.
#[tokio::test]
async fn an_act_of_another_session_leaves_the_pull_requests_alone() {
    let mut app = test_app();
    let held = app.pull_requests.set().clone();
    app.apply_pull_request_act(Ok(Box::new(Ended {
        act: Act::Link("#15".into()),
        subject: Subject::Session(SessionId::new("left")),
        told: app.pull_requests.told(),
        said: Ok("linked #15".into()),
        answer: Some(Answer::of(set(summary(12, "aaaa"), vec![link(15)]))),
        linked: Some(id(15)),
    })));
    assert_eq!(app.pull_requests.set(), &held);
}

// Covers: a pull request another client unlinks while an act runs is back
// once the act ends; or what the act answers is lost to a set only read while
// it ran, which no event corrects before the first prompt.
// Owner: app state; as above.
#[tokio::test]
async fn only_a_set_told_of_since_outdoes_what_an_act_answers() {
    let before = || set(summary(12, "aaaa"), Vec::new());
    let after = || set(summary(12, "aaaa"), vec![link(15)]);
    for (told_of, expected) in [(true, before()), (false, after())] {
        let mut app = test_app();
        let sent = Sent::Act {
            told: app.pull_requests.told(),
        };
        if told_of {
            app.show_daemon_pull_requests(before());
        } else {
            let changes = app.pull_requests.changes();
            app.take_pull_requests(Answer::of(before()), Sent::Ask { changes });
        }
        app.take_pull_requests(Answer::of(after()), sent);
        assert_eq!(app.pull_requests.set(), &expected, "told of: {told_of}");
    }
}

// Covers: `/pr` shows the session's own pull requests alone, for as long as it
// is open, when the first read of the jobs fails.
// Owner: pure logic; the PTY fixture's daemon can't fail one read.
#[test]
fn lists_the_family_once_the_jobs_can_be_read() {
    let mut view = PullRequestView::new(
        set(summary(12, "aaaa"), Vec::new()),
        Some(id(12)),
        CommentDrafts::default(),
        /*under_way*/ None,
    );
    view.scope = Scope::Deciding(/*tree*/ None);
    view.show_tree(Err("the daemon is not connected".into()));
    assert!(view.follows_jobs());
    let mut view = pressing(view, KeyCode::Enter);
    view.show_tree(Ok(Tree {
        members: vec![member("top", 0), member("child", 1)],
        leads: Vec::new(),
    }));
    assert!(view.list().is_some());
}

// Covers: a session alone with more pull requests than the row of numbers
// shows makes one go through them, or one with a few gets a list; or it is
// decided before the folder's repositories were looked up.
// Owner: pure logic; the PTY scenarios have one case of each.
#[test]
fn lists_more_than_a_few_once_they_are_known() {
    let found = |number| BranchLookup::Found {
        pull_request: Box::new(summary(number, "aaaa")),
    };
    let few = u32::try_from(AT_A_GLANCE).unwrap();
    let all = |count| (0..count).map(found).collect::<Vec<_>>();
    let and_looking = |count| [all(count), vec![BranchLookup::Looking]].concat();
    // The lookups, the repositories left out, and whether it lists them, none
    // while it does not know.
    for (lookups, left_out, lists) in [
        (all(few), 0, Some(false)),
        (all(few + 1), 0, Some(true)),
        (and_looking(few), 0, None),
        // Whatever it finds, they are few.
        (and_looking(1), 0, Some(false)),
        (and_looking(few + 1), 0, Some(true)),
        (vec![BranchLookup::None], 0, Some(false)),
        (vec![BranchLookup::None], 12, Some(true)),
    ] {
        let repos = (0..)
            .zip(&lookups)
            .map(|(at, lookup)| {
                let branch = BranchPullRequest::new(Some("fix".into()), lookup.clone(), None);
                RepoPullRequest::new(HostPath::new(format!("/w/{at}")), branch)
            })
            .collect();
        let not_git = BranchPullRequest::new(None, BranchLookup::NotGit, None);
        let set = SessionPullRequests::new(Some(not_git), Vec::new())
            .with_repos(repos, left_out, /*repos_cut_short*/ false);
        let drafts = CommentDrafts::default();
        let mut view =
            PullRequestView::new(set, /*shown*/ None, drafts, /*under_way*/ None);
        view.scope = Scope::Deciding(/*tree*/ None);
        view.show_tree(Ok(Tree {
            members: vec![Member {
                session: SessionId::new("top"),
                title: "top".into(),
                folder: "/w".into(),
                depth: 0,
                stream: None,
            }],
            leads: Vec::new(),
        }));
        let decided = match view.scope {
            Scope::Deciding(_) => None,
            Scope::Own => Some(false),
            Scope::Family(_) => Some(true),
        };
        assert_eq!(decided, lists, "{lookups:?}, {left_out} left out");
    }
}

// Covers: the row of numbers has no room in the panel for as many as are not
// listed.
// Owner: pure logic.
#[test]
fn the_row_of_numbers_shows_as_many_as_are_not_listed() {
    let ids: Vec<_> = (10_000..)
        .take(AT_A_GLANCE)
        .map(|number| PullRequestId::new("x.y", "a-long-organisation", "a-long-repository", number))
        .collect();
    let numbers: Vec<_> = ids.iter().map(|id| (id, Style::default())).collect();
    for shown in 0..ids.len() {
        let line = strip_line(&numbers, shown, /*width*/ 41);
        let text: String = line.spans.iter().map(|span| &*span.content).collect();
        for id in &ids {
            assert!(text.contains(&format!("#{}", id.number)), "{text:?}");
        }
    }
}

// Covers: a terminal nobody looks at asks the forge about the pull request
// that takes the place of one unlinked elsewhere, or that it just linked.
// Owner: pure logic, injected clock.
#[test]
fn reads_the_next_one_only_while_looked_at() {
    let now = Instant::now();
    let mut view = PullRequestView::new(
        set(summary(12, "aaaa"), vec![link(15)]),
        Some(id(15)),
        CommentDrafts::default(),
        /*under_way*/ None,
    );
    let shown = view.shown.clone();
    view.show_set(set(summary(12, "aaaa"), Vec::new()));
    // Another was read last, or none yet, as after `/pr <number>`.
    for asked in [Some((shown, now)), None] {
        view.asked = asked;
        assert_eq!(view.show_due_in(/*looked_at*/ false, now), None);
        assert_eq!(
            view.show_due_in(/*looked_at*/ true, now),
            Some(Duration::ZERO)
        );
    }
}

// Covers: letters typed into a comment act on another pull request, once the
// one commented on was unlinked meanwhile.
// Owner: pure logic; the event's moment is not a PTY scenario's to choose.
#[test]
fn typing_does_not_act_on_the_pull_request_that_takes_its_place() {
    let mut detail = PullRequestDetail::new(summary(12, "aaaa"), /*read_at*/ 1);
    detail.actions = vec![PullRequestActionKind::Draft];
    let mut linked = PullRequestDetail::new(summary(15, "bbbb"), /*read_at*/ 1);
    linked.actions = vec![PullRequestActionKind::Comment];
    let mut view = PullRequestView::new(
        set(summary(12, "aaaa"), vec![link(15)]),
        Some(id(15)),
        CommentDrafts::default(),
        /*under_way*/ None,
    );
    view.show_detail(Box::new(detail));
    view.show_detail(Box::new(linked));
    let mut view = pressing(view, KeyCode::Char('c'));
    assert!(matches!(view.mode, Mode::Comment { .. }));

    view.show_set(set(summary(12, "aaaa"), Vec::new()));
    let mut view = pressing(view, KeyCode::Char('r'));
    assert_eq!(
        (view.shown.clone(), view.wanted.take()),
        (Some(id(12)), None)
    );

    // Not for good.
    view.tick(Instant::now() + Duration::from_secs(60));
    assert!(pressing(view, KeyCode::Char('r')).wanted.is_some());
}

// Covers: a question closes unanswered on a key for another choice where there
// is none, or on a paste.
// Owner: pull request panel.
#[test]
fn a_question_stays_open_without_another_choice() {
    let mut detail = PullRequestDetail::new(summary(12, "aaaa"), /*read_at*/ 1);
    detail.actions = vec![PullRequestActionKind::Merge];
    detail.merge_methods = vec![PullRequestMergeMethod::Squash];
    let mut view = PullRequestView::new(
        set(summary(12, "aaaa"), Vec::new()),
        Some(id(12)),
        CommentDrafts::default(),
        /*under_way*/ None,
    );
    view.show_detail(Box::new(detail));
    let mut view = pressing(view, KeyCode::Char('m'));
    view.paste("text");
    for key in [KeyCode::Tab, KeyCode::BackTab] {
        view = pressing(view, key);
    }
    assert!(matches!(view.mode, Mode::Confirm(_)));
    assert!(matches!(
        pressing(view, KeyCode::Char('x')).mode,
        Mode::Browse
    ));
}

// Covers: a key does two things in the list, on one pull request, in a comment
// or in a question, or does what the panel's own keys do.
// Owner: pull request panel.
#[test]
fn each_key_has_one_meaning_in_every_state() {
    let view = || {
        let mut detail = PullRequestDetail::new(summary(12, "aaaa"), /*read_at*/ 1);
        detail.actions = vec![
            PullRequestActionKind::Merge,
            PullRequestActionKind::Comment,
            PullRequestActionKind::Draft,
        ];
        detail.merge_methods = vec![
            PullRequestMergeMethod::Squash,
            PullRequestMergeMethod::Merge,
        ];
        let mut view = PullRequestView::new(
            set(summary(12, "aaaa"), vec![link(12), link(15)]),
            Some(id(12)),
            CommentDrafts::default(),
            /*under_way*/ None,
        );
        view.show_detail(Box::new(detail));
        view
    };
    for asks in [None, Some('m'), Some('c'), Some('u')] {
        let mut view = view();
        if let Some(key) = asks {
            view = pressing(view, KeyCode::Char(key));
            assert!(!matches!(view.mode, Mode::Browse), "{key}");
            view.tick(Instant::now() + Duration::from_secs(60));
        }
        let view = assert_one_meaning_per_key(view, /*tabs*/ 4);
        assert!(matches!(pressing(view, KeyCode::Esc).mode, Mode::Browse));
    }

    let mut view = view();
    view.scope = Scope::Deciding(/*tree*/ None);
    let mut view = assert_one_meaning_per_key(view, /*tabs*/ 4);
    view.show_tree(Ok(Tree {
        members: vec![member("top", 0), member("child", 1)],
        leads: Vec::new(),
    }));
    view.show_set_of(
        &SessionId::new("top"),
        set(summary(12, "aaaa"), vec![link(15)]),
    );
    let view = assert_one_meaning_per_key(view, /*tabs*/ 4);
    assert!(view.list().is_some());
}

// Covers: the second line of a paste that comes as single keys sends the
// comment, or Shift+Enter does.
// Owner: app state; a PTY can't hold the time between two keys.
#[tokio::test]
async fn a_comment_takes_more_than_one_line() {
    use crossterm::event::{KeyEvent, KeyModifiers};
    let mut detail = PullRequestDetail::new(summary(12, "aaaa"), /*read_at*/ 1);
    detail.actions = vec![PullRequestActionKind::Comment];
    let mut view = PullRequestView::new(
        set(summary(12, "aaaa"), Vec::new()),
        Some(id(12)),
        CommentDrafts::default(),
        /*under_way*/ None,
    );
    view.show_detail(Box::new(detail));
    view.begin_comment();
    let mut app = test_app();
    app.open_panel_as("PR", view);
    let now = Instant::now();
    let keys = [
        KeyCode::Char('a'),
        KeyCode::Char('b'),
        KeyCode::Enter,
        KeyCode::Char('c'),
    ];
    for key in keys {
        assert!(app.handle_paste_burst_key_at(KeyEvent::new(key, KeyModifiers::NONE), now));
    }
    app.flush_pending_paste_burst();
    app.handle_dock_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    app.handle_dock_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    let view = app.pull_request_view_mut().unwrap();
    let Mode::Comment { text, .. } = &view.mode else {
        panic!("sent");
    };
    assert_eq!(text.text(), "ab\nc\nd");
}

// Covers: a narrow terminal hides from the merge question what stands against
// merging, or the question leaves out the review.
// Owner: pure logic.
#[test]
fn the_merge_question_names_all_that_stands_against_it_at_any_width() {
    let mut detail = PullRequestDetail::new(summary(12, "aaaa"), /*read_at*/ 1);
    let statuses = [
        PullRequestCheckStatus::Failed,
        PullRequestCheckStatus::Running,
        PullRequestCheckStatus::Cancelled,
    ];
    detail.checks = statuses
        .map(|status| PullRequestCheck::new("test", None, status, None, None))
        .to_vec();
    detail.mergeable = PullRequestMergeable::Conflicting;
    detail.review = PullRequestReview::ChangesRequested;
    let against = [Theme::error(), Theme::warning()];
    let what = Asked::Merge {
        saw: Box::new(detail.summary.clone()),
        methods: vec![PullRequestMergeMethod::Merge],
    };
    let confirm = Confirm::new(id(12), what, Instant::now());
    for width in [30, 52, 70, 110] {
        let lines = confirm.lines(Some(&detail), width);
        assert!(lines.iter().all(|line| line.width() <= width), "{width}");
        let named = lines
            .iter()
            .flat_map(|line| &line.spans)
            .filter(|span| against.contains(&span.style))
            .count();
        assert_eq!(named, statuses.len() + 2, "{width}");
    }
}

// Covers: a long session title pushes the end of the question, or the number,
// off a narrow panel.
// Owner: pure logic.
#[test]
fn the_unlink_question_fits_whatever_the_title() {
    let long = "Play videos with FFmpeg 4 to 9 on more Linux systems ".repeat(4);
    for title in [long, "视频播放".repeat(20)] {
        let from = Linker {
            session: Some(SessionId::new("child")),
            title,
            url: String::new(),
            watched: false,
        };
        let confirm = Confirm::new(id(12345), Asked::Unlink(vec![from]), Instant::now());
        for width in [50, 70, 110] {
            let lines = confirm.lines(/*detail*/ None, width);
            let text = lines[0].to_string();
            assert_eq!(lines.len(), 1, "{text}");
            assert!(lines[0].width() <= width, "{text}");
            assert!(text.contains("#12345") && text.ends_with('?'), "{text}");
        }
    }
}

// Covers: the branch's pull request shows twice once it is linked too, or
// can then not be unlinked.
// Owner: pure logic.
#[test]
fn lists_each_pull_request_once_the_branch_first() {
    let set = set(summary(12, "aaaa"), vec![link(15), link(12), link(9)]);
    let found: Vec<_> = listed(&set)
        .iter()
        .map(|one| (one.id.number, one.link.is_some()))
        .collect();
    assert_eq!(found, [(12, true), (15, true), (9, true)]);
}

// Covers: the pull request of a repository the folder holds is asked for as
// the folder's own, shows twice once it is linked, or comes before what the
// session links itself.
// Owner: pure logic.
#[test]
fn asks_for_each_pull_request_where_it_is_checked_out() {
    let repo = |folder: &str, number| {
        let lookup = BranchLookup::Found {
            pull_request: Box::new(summary(number, "aaaa")),
        };
        let branch = BranchPullRequest::new(Some("fix".into()), lookup, None);
        RepoPullRequest::new(HostPath::new(folder), branch)
    };
    let not_git = BranchPullRequest::new(None, BranchLookup::NotGit, None);
    let set = SessionPullRequests::new(Some(not_git), vec![link(15), link(9)]).with_repos(
        vec![repo("/w/a", 12), repo("/w/b", 9), repo("/w/c", 12)],
        /*repos_left_out*/ 0,
        /*repos_cut_short*/ false,
    );
    let mut view = PullRequestView::new(
        set,
        Some(id(15)),
        CommentDrafts::default(),
        /*under_way*/ None,
    );
    let mut targets = Vec::new();
    for _ in 0..3 {
        targets.push((view.shown.clone().unwrap().number, view.target()));
        view = pressing(view, KeyCode::Tab);
    }
    let linked = |number| PullRequestTarget::Linked {
        pull_request: link(number).url,
    };
    let of_repo = PullRequestTarget::Repo {
        folder: HostPath::new("/w/a"),
    };
    assert_eq!(targets, [(15, linked(15)), (9, linked(9)), (12, of_repo)]);
    // Around, after the last.
    assert_eq!(view.shown, Some(id(15)));
}

// Covers: a reviewer who changed their mind is named for the verdict they
// took back, or a later plain comment takes back an approval.
// Owner: pure logic.
#[test]
fn names_reviewers_by_their_last_verdict() {
    use PullRequestVerdict::{Approved, ChangesRequested, Commented, Dismissed};
    let mut detail = PullRequestDetail::new(summary(12, "aaaa"), /*read_at*/ 1);
    detail.review = PullRequestReview::Approved;
    detail.posts = [
        ("ana", Some(ChangesRequested)),
        ("ben", Some(Approved)),
        ("cleo", Some(Approved)),
        ("ana", Some(Approved)),
        ("ben", Some(Commented)),
        ("cleo", Some(Dismissed)),
        ("dan", None),
    ]
    .into_iter()
    .map(|(author, verdict)| {
        let mut post = PullRequestPost::new("1", author, /*at*/ 0, "", "");
        post.verdict = verdict;
        post
    })
    .collect();
    assert_eq!(reviewers(&detail), ["ben", "ana"]);
}

// Covers: template and bot comments fill the description, or code that shows
// one loses it.
// Owner: pure logic.
#[test]
fn leaves_out_html_comments_but_not_in_code() {
    for (text, kept) in [
        ("a\n<!-- one\ntwo -->\nb", "a\nb"),
        ("<!-- one --> a", " a"),
        ("<!-- one --><!-- two -->\nb", "b"),
        (
            "```\n<!-- code -->\n```\n<!-- x -->\nb",
            "```\n<!-- code -->\n```\nb",
        ),
        ("says `<!-- x -->` here", "says `<!-- x -->` here"),
        ("a\n<!-- never closed\nb", "a\n"),
    ] {
        assert_eq!(without_comments(text), kept, "{text:?}");
    }
}

// Covers: the shown number is cut off when many are linked, or they leave no
// room to say which repository it is of.
// Owner: pure logic.
#[test]
fn the_shown_number_always_fits() {
    let ids: Vec<_> = (100..130).map(id).collect();
    let numbers: Vec<_> = ids.iter().map(|id| (id, Style::default())).collect();
    // At 25, three numbers fill the row.
    for width in [20, 25, 40, 58, 138] {
        for (shown, id) in ids.iter().enumerate() {
            let line = strip_line(&numbers, shown, width);
            let text: String = line.spans.iter().map(|span| &*span.content).collect();
            assert!(line.width() <= width, "{width}: {text:?}");
            assert!(
                text.contains(&format!("→ #{}", id.number)),
                "{width}: {text:?}"
            );
            // Its start at least, where not all of it fits.
            assert!(text.contains(" team"), "{width}: {text:?}");
        }
    }
}

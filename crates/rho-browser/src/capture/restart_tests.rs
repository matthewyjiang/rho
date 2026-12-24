use super::*;
use pretty_assertions::assert_eq;

/// Makes requests in `session`, all but those in `held` ending at once,
/// until a restart is due, and returns how many it took.
fn until_due(restarts: &mut Restarts, session: &SessionId, held: &[usize]) -> usize {
    (1..)
        .find(|number| {
            let id = format!("{session} {number}");
            restarts.began(&id, session);
            if !held.contains(number) {
                restarts.ended(&id);
            }
            restarts.is_due(session)
        })
        .unwrap()
}

// Covers: a page that polls for hours growing the browser without limit, also
// while it holds a stream open; a restart cutting into a request when a quiet
// moment was to come; and one page, frame or worker holding up another.
// Owner: browser capture
#[test]
fn a_restart_waits_for_a_quiet_moment_but_not_forever() {
    let (page, worker) = (SessionId::from("page"), SessionId::from("worker"));
    let mut restarts = Restarts::default();
    assert_eq!(until_due(&mut restarts, &page, &[]), RESTART_AFTER);
    restarts.restarted(&page);
    assert_eq!(until_due(&mut restarts, &page, &[1]), RESTART_AT_LATEST);
    assert_eq!(until_due(&mut restarts, &worker, &[]), RESTART_AFTER);

    // What was held open at one restart does not hold up the next.
    restarts.restarted(&page);
    assert_eq!(restarts.forget_under_way(&page, /*kept*/ None), ["page 1"]);
    // The worker takes over a request the page began.
    restarts.began("script", &page);
    restarts.went_on("script", &worker);
    assert_eq!(until_due(&mut restarts, &page, &[]), RESTART_AFTER - 1);
}

// Covers: a restart throwing away the bodies of the page shown now, for the
// requests of pages before it.
// Owner: browser capture
#[test]
fn requests_of_earlier_documents_do_not_count() {
    let page = SessionId::from("page");
    let mut restarts = Restarts::default();
    for number in 1..RESTART_AFTER {
        let id = number.to_string();
        restarts.began(&id, &page);
        restarts.ended(&id);
    }
    restarts.new_document(&page);
    assert_eq!(until_due(&mut restarts, &page, &[]), RESTART_AFTER);
}

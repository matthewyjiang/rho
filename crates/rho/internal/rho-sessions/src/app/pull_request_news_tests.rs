use super::{omitted, prompt, section, News, MODEL_NOTIFICATION_BYTES};
use pretty_assertions::assert_eq;

// Covers: news that tells a session nothing wakes to use
// `watch_pull_request`, which it doesn't have.
// Owner: news rendering.
#[test]
fn news_tells_no_session_that_cannot_watch_to_watch() {
    for all in News::ended_cases() {
        let names = [true, false].map(|may_watch| {
            let news = prompt(&all, /*dropped*/ 0, may_watch);
            // Its name is part of the other's, which either session has.
            let news = news.replace("unwatch_pull_request", "");
            news.contains("watch_pull_request")
        });
        assert_eq!(names, [true, false], "{all:?}");
    }
}

// Covers: a full queue's wake stays within budget and says what it left out.
// Owner: news rendering.
#[test]
fn many_updates_fit_the_budget_and_count_what_is_left_out() {
    let all = News::many_updates();

    let model = prompt(&all, /*dropped*/ 0, /*may_watch*/ true);

    assert!(
        model.len() <= MODEL_NOTIFICATION_BYTES,
        "{}-byte wake exceeded the {MODEL_NOTIFICATION_BYTES}-byte budget",
        model.len()
    );
    let shown = all
        .iter()
        .take_while(|news| model.contains(&section(news, /*may_watch*/ true)))
        .count();
    assert!((1..all.len()).contains(&shown), "{shown} of 60 shown");
    assert!(
        model.contains(&omitted(all.len() - shown)),
        "the wake doesn't say {} updates were left out",
        all.len() - shown
    );
}

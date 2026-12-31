use pretty_assertions::assert_eq;

use super::*;

// Covers: a message the daemon refuses once the list closed is not lost with
// the list, and one it refuses before goes to the list alone.
// Owner: pure routing; a PTY cannot time a refusal against the closing list.
#[test]
fn a_refusal_after_the_list_closed_keeps_the_message() {
    let refused = || Update::NotSent {
        session: SessionId::new("one"),
        text: "typed".into(),
        why: "refused".into(),
    };
    let (updates, mut list) = mpsc::unbounded_channel();
    let mut leftovers = Leftovers::default();

    leftovers.outlet().deliver(refused(), &updates);
    assert!(matches!(list.try_recv(), Ok(Update::NotSent { .. })));
    assert_eq!(leftovers.take(), []);

    drop(list);
    leftovers.outlet().deliver(refused(), &updates);
    assert_eq!(
        leftovers.take(),
        [Leftover {
            why: Some("refused".into()),
            typed: Some((Recipient::Session(SessionId::new("one")), "typed".into())),
        }]
    );
}

// Covers: quitting keeps the text of a request the daemon has not answered,
// and not that of one it has.
// Owner: pure request lifetime; a PTY cannot hold the daemon's answer back.
#[tokio::test(start_paused = true)]
async fn quitting_keeps_the_text_of_an_unanswered_request() {
    let mut leftovers = Leftovers::default();
    let outlet = leftovers.outlet();
    let message = |text: &str| Leftover::message(SessionId::new("one"), text.into());
    let answered = outlet.under_way(message("sent"));
    outlet.spawn(async move { answered.answered() });
    let unanswered = outlet.under_way(message("typed"));
    outlet.spawn(async move {
        std::future::pending::<()>().await;
        unanswered.answered();
    });

    leftovers.settle().await;

    assert_eq!(leftovers.take(), [message("typed")]);
}

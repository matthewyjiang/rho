use std::sync::atomic::Ordering;

use pretty_assertions::assert_eq;

use super::{super::test_support::Fake, *};
use crate::app::bot::{removal::Part, test_support::CHANNEL};

fn id(session: &str) -> SessionId {
    SessionId::from_string(session).unwrap()
}

// Covers: a turn that ends in silence unnoticed, one that is reminded again
// and again or after its answer, and a count of them that is wrong
// Owner: runtime contract
#[tokio::test]
async fn a_silent_turn_is_reminded_once() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let chat = bots.chat_session(&id("chat"));
    let session = bots.session_in(BotPlace::Chat, &id("chat"));
    let count = || {
        let tally = &bots.0.reminded.chat;
        let count = |count: &std::sync::atomic::AtomicU64| count.load(Ordering::Relaxed);
        (count(&tally.needed), count(&tally.failed))
    };

    assert!(chat.say(" \n").is_err());
    assert!(chat.reminder().is_some());
    chat.say("Hello").unwrap();
    assert!(chat.reminder().is_none());
    assert_eq!(count(), (1, 0));

    session.turn_began(Asker::Owner);
    assert!(session.reminder().is_some());
    assert_eq!(count(), (2, 0));
    assert!(session.reminder().is_none() && session.reminder().is_none());
    assert_eq!(count(), (2, 1));
}

// Covers: a chat that can't be opened again after its session was deleted,
// or that a bot added later inherits, and a deleted session of another place
// that takes the chat with it
// Owner: runtime contract
#[tokio::test]
async fn a_chat_lasts_until_it_or_the_bot_is_deleted() {
    let fake = Fake::start().await;
    let bots = fake.bots();
    assert_eq!(bots.chat(), Err(Refused::NoBot));
    bots.add("Pip", Default::default()).unwrap();
    assert_eq!(bots.chat(), Ok(None));
    let chat = bots.session_in(BotPlace::Chat, &id("first"));
    assert!(!chat.is_current());
    bots.set_chat(&id("first")).unwrap();
    assert!(chat.is_current());
    // As the next daemon finds it.
    let bots = fake.bots();
    bots.forget_session(&id("other"));
    assert_eq!(bots.chat(), Ok(Some("first".to_owned())));
    bots.forget_session(&id("first"));
    assert_eq!(bots.chat(), Ok(None));
    bots.set_chat(&id("second")).unwrap();
    fake.remove(&bots, Part::Whole).await;
    bots.add("Pop", Default::default()).unwrap();
    assert_eq!(bots.chat(), Ok(None));
}

// Covers: a chat that can't find what was said in its channels, or is told of
// channels it doesn't have
// Owner: runtime contract
#[tokio::test]
async fn it_knows_the_session_of_each_channel() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let chat = bots.chat_session(&id("chat"));
    let says = |what: &str| chat.host_prompt(&SeenFiles::default()).text.contains(what);
    assert!(says("Lunar") && !says("0e1f-talk"));
    bots.set_session(CHANNEL, "0e1f-talk").unwrap();
    assert!(says("0e1f-talk"));
    // Deleted by hand, it is found no more.
    bots.forget_session(&id("0e1f-talk"));
    assert!(says("Lunar") && !says("0e1f-talk"));
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    assert!(!says("Lunar"));
}

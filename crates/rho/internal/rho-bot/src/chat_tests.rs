use super::*;
use crate::{
    test_support::{Fake, CHANNEL},
    Part,
};
use pretty_assertions::assert_eq;
use std::sync::atomic::Ordering;
fn id(session: &str) -> SessionId {
    SessionId::from_string(session).unwrap()
}

// Covers: a turn that ends in silence unnoticed, one that is reminded again
// and again or after its answer, and silence after a reminder taken for the
// answer to what its owner wrote since
// Owner: runtime contract
#[tokio::test]
async fn a_silent_turn_is_reminded_once() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let chat = bots.chat_session(&id("chat"));
    let session = BotSession::Chat(chat.clone());
    let count = || bots.0.reminded.chat.load(Ordering::Relaxed);

    chat.owner_joined();
    assert!(chat.say(" \n").is_err());
    assert!(chat.reminder().is_some());
    chat.reminded();
    chat.say("Hello").unwrap();
    assert!(chat.reminder().is_none());
    assert_eq!(count(), 1);

    session.turn_began(Asker::Owner);
    chat.owner_joined();
    assert!(session.reminder().is_some());
    session.reminded();
    assert!(session.reminder().is_none());
    assert_eq!(count(), 2);

    // They wrote again while the reminder was on its way.
    chat.owner_joined();
    assert!(session.reminder().is_some());
    chat.owner_joined();
    session.reminded();
    assert!(session.reminder().is_some());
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
    bots.add(&rho_protocol::BotAddParams::new(
        "Pip",
        rho_protocol::BotFace::default(),
    ))
    .unwrap();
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
    bots.add(&rho_protocol::BotAddParams::new(
        "Pop",
        rho_protocol::BotFace::default(),
    ))
    .unwrap();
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
    let says = |what: &str| chat.turn_text(&SeenFiles::default()).contains(what);
    assert!(says("Lunar") && !says("0e1f-talk"));
    bots.set_session(CHANNEL, "0e1f-talk").unwrap();
    assert!(says("0e1f-talk"));
    // Deleted by hand, it is found no more.
    bots.forget_session(&id("0e1f-talk"));
    assert!(says("Lunar") && !says("0e1f-talk"));
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    assert!(!says("Lunar"));
}

// Covers: a reaction demands an answer or swallows one due for a message;
// a bot reacts twice, to a surface, or to a previous turn.
// Owner: private chat turn
#[tokio::test]
async fn reactions_answer_only_the_latest_written_message() {
    use rho_protocol::{PromptAbout, SearchLocation, ToolCallId};
    let fake = Fake::start().await;
    let chat = fake.in_channel().await.chat_session(&id("chat"));
    let reaction = PromptAbout::reaction(
        SearchLocation::ToolCall {
            id: ToolCallId::new("post"),
        },
        "Ready?",
        "👍",
    );
    chat.owner_prompt(Some(&reaction));
    assert!(chat.reminder().is_none());
    chat.owner_joined();
    assert!(chat.react("👍").is_err());
    chat.owner_prompt(None);
    chat.owner_prompt(Some(&reaction));
    assert!(chat.react(":custom:123").is_err());
    assert!(chat.reminder().is_some());
    chat.react("👍").unwrap();
    assert!(chat.take_told());
    assert!(chat.reminder().is_none());
    assert!(chat.react("😂").is_err());
    chat.owner_prompt(None);
    chat.react("😂").unwrap();
    BotSession::Chat(chat.clone()).turn_began(Asker::Other);
    assert!(chat.react("😂").is_err());
}

// Covers: shortening a quote can split a character or lose the original's id.
// Owner: private chat quotes
#[test]
fn long_quotes_keep_whole_characters_and_name_the_original() {
    use rho_protocol::{PromptAbout, SearchLocation, ToolCallId};
    let original = "🦀".repeat(8_000);
    let reaction = PromptAbout::reaction(
        SearchLocation::ToolCall {
            id: ToolCallId::new("call_123"),
        },
        format!("{original}oops"),
        "👍",
    );
    let crate::AboutText::Reaction { model, display } = crate::AboutText::of(&reaction).unwrap()
    else {
        panic!()
    };
    assert_eq!(display.matches('🦀').count(), 80);
    assert!(display.contains("🦀…"));
    assert!(model.contains(&original));
    assert!(model.contains("call_123"));
    assert!(!model.contains("oops"));
}

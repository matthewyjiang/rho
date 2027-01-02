use pretty_assertions::assert_eq;

use super::{
    super::test_support::{Fake, CHANNEL},
    *,
};

// Covers: news lost as Rho restarts, told twice, told by another bot of the
// same channel, or left over from a session that no longer answers there.
// Owner: bot record
#[tokio::test]
async fn news_waits_for_its_own_bots_chat_over_a_restart() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let registry = crate::BotRegistry::new(bots.clone());
    let other = registry
        .create(&rho_protocol::BotAddParams::new(
            "Robin",
            rho_protocol::BotFace::default(),
        ))
        .unwrap();
    fake.another_in_channel(&other).await;
    let (chat, talk) = (SessionId::new(), SessionId::new());
    for bot in [&bots, &other] {
        bot.set_chat(&chat).unwrap();
        bot.set_session(CHANNEL, talk.as_str()).unwrap();
    }
    let brings = |read, messages| Brings {
        place: CHANNEL,
        read: DiscordId(read),
        messages,
        chat_moved: false,
    };
    for (from, read) in [("msg-first-0123abcd", 201), ("second", 202)] {
        bots.brought(CHANNEL, &talk, MessageId::new(from), &brings(read, 2));
    }
    assert!(other.chat_news(&chat).is_empty());
    // Rho ends during the turn: the next one must not read, and count, them again.
    let bots = fake.bots();
    bots.no_turn_runs();
    let talks = bots.state().record.discord().unwrap().channels[&CHANNEL]
        .talk
        .clone();
    assert_eq!(talks.unwrap().read[&CHANNEL], DiscordId(202));
    assert!(bots.chat_news(&SessionId::new()).is_empty());
    let line = "[Rho] 4 new messages in \"#agents\" since you last talked here, from 0123abcd";
    assert_eq!(bots.chat_news(&chat), [line]);
    assert!(bots.chat_news(&chat).is_empty());
    bots.brought(CHANNEL, &talk, MessageId::new("third"), &brings(203, 1));
    bots.set_session(CHANNEL, SessionId::new().as_str())
        .unwrap();
    assert!(bots.chat_news(&chat).is_empty());
}

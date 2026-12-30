use pretty_assertions::assert_eq;
use rho_gateways::discord::gateway::{Ended, Event};
use rho_gateways::discord::ids::{ChannelId, ServerId};
use rho_protocol::{BotConnection, BotLevel};
use serde_json::{json, Value};
use tokio::time::timeout;

use super::super::{
    owed::TurnWas,
    record::Level,
    service::Refused,
    test_support::{ask, take_all, thread, Fake, CHANNEL, JOHN, OTHER, OWNER, TRIPWIRE},
};

// Covers: an @ lost or taken twice when the connection brings it while the
// history is still to be read
// Owner: runtime contract
#[tokio::test]
async fn what_comes_before_the_history_is_read_counts_once_and_after_it() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    fake.at(201, JOHN, CHANNEL);
    fake.connect(&bots);
    let both = fake.at(202, JOHN, CHANNEL);
    let late = fake.at(203, OWNER, CHANNEL);
    bots.hear(both);
    assert_eq!(take_all(&bots), []);
    fake.read(&bots).await;
    // The history had this one too.
    bots.hear(late);
    let asked = bots.changed();
    bots.hear(fake.at(204, JOHN, CHANNEL));
    timeout(TRIPWIRE, asked).await.unwrap();
    let asks = [
        ask(204, /*thread*/ None, JOHN, Level::Ask),
        ask(203, /*thread*/ None, OWNER, Level::Work),
    ];
    assert_eq!(take_all(&bots), asks);
}

// Covers: an @ in a thread told as the channel's or not at all, and one in
// a channel nobody added kept
// Owner: runtime contract
#[tokio::test]
async fn threads_count_with_their_channel_and_other_channels_not() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let of_channel = serde_json::from_value(thread(300, 300, "")).unwrap();
    bots.hear(Event::Threads(vec![of_channel]));
    for (id, place) in [(301, ChannelId(300)), (302, OTHER), (303, ChannelId(999))] {
        bots.hear(fake.at(id, OWNER, place));
    }
    let asks = [ask(301, Some(ChannelId(300)), OWNER, Level::Work)];
    assert_eq!(take_all(&bots), asks);
    let kept = std::fs::read_to_string(fake.file()).unwrap();
    assert!(!kept.contains("look"));
    let record = serde_json::from_str(&kept).unwrap();
    assert!(!has_ignored_message_id(&record));
}

fn has_ignored_message_id(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            matches!(key.as_str(), "302" | "303") || has_ignored_message_id(value)
        }),
        Value::Array(items) => items.iter().any(has_ignored_message_id),
        Value::String(id) => matches!(id.as_str(), "302" | "303"),
        Value::Number(id) => matches!(id.as_u64(), Some(302 | 303)),
        Value::Null | Value::Bool(_) => false,
    }
}

// Covers: the @s of a channel whose history the bot may not read lost, piled
// up without end, or not answered once it may, and the channel shown as gone
// Owner: runtime contract
#[tokio::test]
async fn without_the_history_the_asks_wait_until_it_can_be_read() {
    // As it answers, or as Rho starts.
    for restarts in [false, true] {
        let fake = Fake::start().await;
        let mut bots = fake.in_channel().await;
        fake.world().no_history = true;
        if restarts {
            bots = fake.bots();
            fake.connect(&bots);
            fake.read(&bots).await;
        }
        for id in 201..=203 {
            fake.asks(&bots, id);
        }
        if let Some(ask) = bots.next_ask(CHANNEL).unwrap() {
            assert!(bots.read_ask(CHANNEL, &ask).await.unwrap().is_none());
        }
        let shown = bots.shown().bot.unwrap().discord.unwrap();
        let [channel] = &shown.channels[..] else {
            panic!("{shown:?}");
        };
        let lacks = Some("Read Message History".to_owned());
        assert_eq!((channel.missing, &channel.lacks), (false, &lacks));
        assert_eq!(bots.channels_to_answer(), []);
        let heard = |heard: &Vec<_>| heard.len();
        let heard = bots.state().live.reading[&CHANNEL]
            .heard
            .as_ref()
            .map(heard);
        assert!(heard.is_none_or(|heard| heard == 1), "{heard:?}");

        fake.world().no_history = false;
        let changed = bots.changed();
        bots.hear(Event::ServerChanged(ServerId(50)));
        fake.read(&bots).await;
        timeout(TRIPWIRE, changed).await.unwrap();
        assert_eq!(bots.channels_to_answer(), [CHANNEL]);
        assert_eq!(
            take_all(&bots),
            [ask(203, /*thread*/ None, JOHN, Level::Ask)]
        );
    }
}

// Covers: an asker who never hears that his turn came to nothing, as the bot
// could not reply when it ended
// Owner: runtime contract
#[tokio::test]
async fn what_is_owed_waits_until_the_bot_can_reply() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    fake.turn_on(&bots, fake.at(201, JOHN, CHANNEL), "session");
    fake.world().no_history = true;
    bots.turn_was(CHANNEL, TurnWas::Finished);
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(bots.channels_to_answer(), []);

    fake.world().no_history = false;
    bots.hear(Event::ServerChanged(ServerId(50)));
    fake.read(&bots).await;
    assert_eq!(bots.channels_to_answer(), [CHANNEL]);
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(fake.said(), ["No answer."]);
}

// Covers: a bot that may not write in a channel, which nothing there can
// tell, shown as if it could, or as if it couldn't once it can
// Owner: runtime contract
#[tokio::test]
async fn a_channel_it_may_not_write_in_shows_what_it_lacks() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let lacks = || {
        let shown = bots.shown().bot.unwrap().discord.unwrap().channels;
        shown[0].lacks.clone()
    };
    let refused = |id| {
        fake.turn_on(&bots, fake.at(id, JOHN, CHANNEL), "session");
        bots.turn_was(CHANNEL, TurnWas::Finished);
        fake.world().refuses = Some(50013);
        bots.say_owed(CHANNEL)
    };
    refused(201).await.unwrap();
    assert_eq!(lacks().as_deref(), Some("Send Messages"));
    bots.hear(Event::ServerChanged(ServerId(50)));
    fake.read(&bots).await;
    assert_eq!(lacks(), None);

    refused(202).await.unwrap();
    assert_eq!(lacks().as_deref(), Some("Send Messages"));
    fake.world().refuses = None;
    fake.turn_on(&bots, fake.at(203, JOHN, CHANNEL), "session");
    bots.turn_was(CHANNEL, TurnWas::Finished);
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(lacks(), None);
}

// Covers: a command that waited until the bot is connected told that it is
// not, as its channel's server is still to come
// Owner: runtime contract
#[tokio::test]
async fn it_is_shown_connected_once_a_level_can_be_raised() {
    let fake = Fake::start().await;
    drop(fake.in_channel().await);
    let bots = fake.bots();
    let connection = || bots.shown().bot.unwrap().discord.unwrap().connection;
    let raise = || bots.set_level(CHANNEL, JOHN, BotLevel::Work);
    bots.hear(Event::Ready);
    assert_eq!(raise().await, Err(Refused::NotConnected));
    assert_eq!(connection(), BotConnection::Connecting);
    bots.hear(fake.server());
    assert_eq!(connection(), BotConnection::Connected);
    assert_eq!(raise().await, Ok(()));
}

// Covers: a former owner of the app keeping his level, also for what he
// wrote before, the new one in a session that knows what he did, and a bot
// signed in on for a team or an unknown owner
// Owner: runtime contract
#[tokio::test]
async fn a_new_sign_in_goes_by_who_owns_the_app_now() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.hear(fake.at(201, OWNER, CHANNEL));
    bots.hear(fake.at(202, JOHN, CHANNEL));
    bots.set_session(CHANNEL, "the former owner's").unwrap();

    // Rho starts again, and the app is John's by now.
    let bots = fake.bots();
    fake.world().app["owner"] = json!({ "id": JOHN, "username": "john" });
    assert_eq!(bots.next_ask(CHANNEL), Ok(None));
    let asked = bots.changed();
    let api = bots.api().await.unwrap();
    bots.read_app(&api).await.unwrap();
    assert_eq!(bots.session_of(CHANNEL), Ok(None));
    fake.connect(&bots);
    timeout(TRIPWIRE, asked).await.unwrap();
    assert_eq!(
        take_all(&bots),
        [ask(202, /*thread*/ None, JOHN, Level::Ask)]
    );
    fake.read(&bots).await;
    bots.hear(fake.at(203, OWNER, CHANNEL));
    bots.hear(fake.at(204, JOHN, CHANNEL));
    assert_eq!(
        take_all(&bots),
        [ask(204, /*thread*/ None, JOHN, Level::Work)]
    );

    let saved = std::fs::read(fake.file()).unwrap();
    fake.world().down = Some(500);
    let ended = bots.connect(&api, &mut None).await;
    assert!(matches!(ended, Ended::Lost(_)), "{ended:?}");
    fake.world().down = None;
    fake.world().app["team"] = json!({ "id": "4" });
    let ended = bots.connect(&api, &mut None).await;
    assert_eq!(ended, Ended::Refused(Refused::Team.to_string()));
    assert_eq!(std::fs::read(fake.file()).unwrap(), saved);
}

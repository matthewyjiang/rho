use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_protocol::{Bot, BotLevel, BotState, SecretValue};
use rho_providers::credentials::CredentialStore as _;
use serde_json::json;
use tokio::time::timeout;

use super::{
    super::{
        discord::gateway::Event,
        record::{Level, Record},
        service::{Live, Refused},
        test_support::{app, ask, take_all, Fake, CHANNEL, JOHN, OWNER, TOKEN, TRIPWIRE},
    },
    TOKEN as ACCOUNT,
};

// Covers: a token kept, or the bot this machine has lost, when another
// can't be added
// Owner: runtime contract
#[tokio::test]
async fn a_bot_that_is_refused_changes_nothing() {
    let fake = Fake::start().await;
    let bots = fake.bots();
    let add = async |token: &str| bots.add(&SecretValue::new(token)).await;
    assert_eq!(add("wrong").await, Err(Refused::BadToken));
    assert_eq!(add("two words").await, Err(Refused::NotAToken));
    fake.world().app["team"] = json!({ "id": "4" });
    assert_eq!(add(TOKEN).await, Err(Refused::Team));
    assert_eq!(fake.credentials.get_secret(ACCOUNT).unwrap(), None);
    assert!(!fake.file().exists());

    fake.world().app = app("9");
    add(TOKEN).await.unwrap();
    // It reads what messages say from now on.
    assert_eq!(fake.world().app["flags"], 1 << 19);
    let saved = std::fs::read(fake.file()).unwrap();
    fake.world().app = app("10");
    let another = Refused::AnotherBot("matt-rho".to_owned());
    assert_eq!(add(TOKEN).await, Err(another));
    assert_eq!(std::fs::read(fake.file()).unwrap(), saved);
}

// Covers: a new token for the same app dropping its channels, and a removed
// bot leaving its token behind
// Owner: runtime contract
#[tokio::test]
async fn the_same_app_keeps_its_channels_until_it_is_removed() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let before = std::fs::read(fake.file()).unwrap();
    bots.add(&SecretValue::new(TOKEN)).await.unwrap();
    assert_eq!(std::fs::read(fake.file()).unwrap(), before);
    bots.remove().await.unwrap();
    assert_eq!(fake.credentials.get_secret(ACCOUNT).unwrap(), None);
    assert_eq!(bots.api().await.err(), Some(Refused::NoBot));
}

// Covers: a bot that isn't on Discord shown as none or as one there, tried
// again and again, or never to be put there
// Owner: runtime contract
#[tokio::test]
async fn a_bot_need_not_be_on_discord() {
    let fake = Fake::start().await;
    std::fs::write(fake.file(), r#"{"bot":{"name":"rho"}}"#).unwrap();
    let bots = fake.bots();
    assert_eq!(bots.shown(), BotState::new(Some(Bot::new("rho", None))));
    // Ends once nothing is left to connect.
    timeout(TRIPWIRE, bots.stay_connected()).await.unwrap();
    let refused = Some(Refused::NotOnDiscord);
    assert_eq!(bots.channels().await.err(), refused);
    assert_eq!(bots.add_channel(CHANNEL).await.err(), refused);
    assert_eq!(bots.remove_channel(CHANNEL).err(), refused);
    assert_eq!(bots.writers(CHANNEL).await.err(), refused);
    let level = bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await;
    assert_eq!(level.err(), refused);
    let can_read = bots.set_can_read(CHANNEL, "/".as_ref(), /*allowed*/ false);
    assert_eq!(can_read.err(), refused);

    let added = bots.add(&SecretValue::new(TOKEN)).await.unwrap();
    assert!(added.bot.unwrap().discord.is_some());
    bots.remove().await.unwrap();
    assert_eq!(bots.shown(), BotState::new(None));
}

// Covers: a revoked level given back, or a channel no longer heard, by a
// raise that Discord or another client crosses
// Owner: runtime contract
#[tokio::test]
async fn a_raise_that_is_crossed_changes_nothing() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let raise = async || bots.set_level(CHANNEL, JOHN, BotLevel::Work).await;
    let revoking = bots.clone();
    fake.world().meanwhile = Some(Box::new(move || {
        let bot = |record: &mut Record, _: &Live| {
            let channels = &mut record.discord_mut()?.channels;
            channels.get_mut(&CHANNEL).unwrap().accounts.clear();
            Ok(())
        };
        revoking.change(bot).unwrap();
    }));
    assert_eq!(raise().await, Err(Refused::LevelChanged));
    bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await.unwrap();

    // It goes on hearing the channel by reading its history again.
    let behind = &bots.0.behind;
    let _ = behind.notified().now_or_never();
    fake.world().down = Some(500);
    assert!(matches!(raise().await, Err(Refused::Discord(_))));
    fake.world().down = None;
    timeout(TRIPWIRE, behind.notified()).await.unwrap();
    fake.read(&bots).await;

    // A new session begins: what came just before it may be in neither.
    let (ending, server) = (bots.clone(), fake.server());
    fake.at(201, OWNER, CHANNEL);
    fake.world().meanwhile = Some(Box::new(move || {
        ending.hear(Event::Ready);
        ending.hear(server);
    }));
    assert_eq!(raise().await, Err(Refused::NotConnected));
    fake.read(&bots).await;
    assert_eq!(
        take_all(&bots),
        [ask(201, /*thread*/ None, OWNER, Level::Work)]
    );
}

// Covers: an @ written before its writer was given a level counting with
// that level, because Rho read it only later
// Owner: runtime contract
#[tokio::test]
async fn a_raised_level_counts_from_the_next_at() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    // The connection lost them.
    fake.at(201, JOHN, CHANNEL);
    fake.at(202, OWNER, CHANNEL);
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    let asks = [
        ask(201, /*thread*/ None, JOHN, Level::Ask),
        ask(202, /*thread*/ None, OWNER, Level::Work),
    ];
    assert_eq!(take_all(&bots), asks);
    bots.hear(fake.at(203, JOHN, CHANNEL));
    assert_eq!(
        take_all(&bots),
        [ask(203, /*thread*/ None, JOHN, Level::Work)]
    );
    bots.set_level(CHANNEL, JOHN, BotLevel::None).await.unwrap();
    bots.hear(fake.at(204, JOHN, CHANNEL));
    assert_eq!(take_all(&bots), []);
    // Discord brings again, or late, what the history had before the raise.
    let old = fake.at(205, JOHN, CHANNEL);
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    bots.hear(old);
    assert_eq!(take_all(&bots), []);
    let owner = bots.set_level(CHANNEL, OWNER, BotLevel::None).await;
    assert_eq!(owner, Err(Refused::Owner));
}

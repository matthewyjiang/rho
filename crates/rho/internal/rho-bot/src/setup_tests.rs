use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_gateways::discord::gateway::Event;
use rho_protocol::{Bot, BotFace, BotLevel, BotState, SecretValue};
use serde_json::json;
use tokio::time::timeout;

use super::super::{
    record::{Level, Record},
    removal::Part,
    service::{Live, Refused},
    shown::NAME_CHARS,
    test_support::{app, ask, take_all, Fake, BOT, CHANNEL, JOHN, OWNER, TOKEN, TRIPWIRE},
    BotRegistry,
};

// Covers: a token kept, or the bot this machine has lost, when another
// can't be added
// Owner: runtime contract
#[tokio::test]
async fn a_bot_that_is_refused_changes_nothing() {
    let fake = Fake::start().await;
    let bots = fake.bots();
    let add = async |token: &str| bots.add_discord(&SecretValue::new(token)).await;
    assert_eq!(add("wrong").await, Err(Refused::BadToken));
    assert_eq!(add("two words").await, Err(Refused::NotAToken));
    fake.world().app["team"] = json!({ "id": "4" });
    assert_eq!(add(TOKEN).await, Err(Refused::Team));
    assert!(fake.world().profile_changes.is_empty());
    assert!(!fake.has_token());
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
// bot that still signs in
// Owner: runtime contract
#[tokio::test]
async fn the_same_app_keeps_its_channels_until_it_is_removed() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let before = std::fs::read(fake.file()).unwrap();
    bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
    assert_eq!(std::fs::read(fake.file()).unwrap(), before);
    fake.remove(&bots, Part::Whole).await;
    assert_eq!(bots.api().await.err(), Some(Refused::NoBot));
}

// Covers: a bot that isn't on Discord shown as none or as one there, tried
// again and again, or never to be put there
// Owner: runtime contract
#[tokio::test]
async fn a_bot_need_not_be_on_discord() {
    let fake = Fake::start().await;
    std::fs::write(fake.file(), r#"{"bot":{"name":"rho","face":"cat"}}"#).unwrap();
    let bots = fake.bots();
    assert_eq!(
        bots.shown(),
        BotState::new(
            Some(Bot::new("rho", BotFace::Cat, None, None)),
            /*removal_waits*/ None
        )
    );
    // Ends once nothing is left to connect.
    timeout(TRIPWIRE, bots.stay_connected()).await.unwrap();
    let refused = Some(Refused::NotOnDiscord);
    assert_eq!(bots.channels().await.err(), refused);
    assert_eq!(bots.add_channel(CHANNEL).await.err(), refused);
    let removed = bots.begin_removal(Part::Channel(CHANNEL)).await;
    assert_eq!(removed.err(), refused);
    assert_eq!(bots.writers(CHANNEL).await.err(), refused);
    let level = bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await;
    assert_eq!(level.err(), refused);
    let can_read = bots.set_can_read(CHANNEL, "/".as_ref(), /*allowed*/ false);
    assert_eq!(can_read.err(), refused);

    let added = bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
    assert!(added.bot.unwrap().discord.is_some());
    fake.remove(&bots, Part::Whole).await;
    assert_eq!(bots.shown(), BotState::default());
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

// Covers: a bot nobody can name or draw, a second one in place of the first,
// or the name its person gave it lost to the one it has on Discord
// Owner: runtime contract
#[tokio::test]
async fn a_bot_is_what_its_person_makes_it() {
    let fake = Fake::start().await;
    let bots = fake.bots();
    assert_eq!(
        bots.add(&rho_protocol::BotAddParams::new(" ", BotFace::Cat)),
        Err(Refused::NoName)
    );
    let long = "a".repeat(NAME_CHARS + 1);
    let too_long = Refused::LongName(NAME_CHARS + 1);
    assert_eq!(
        bots.add(&rho_protocol::BotAddParams::new(&long, BotFace::Cat)),
        Err(too_long)
    );
    let unknown = Err(Refused::UnknownFace);
    assert_eq!(
        bots.add(&rho_protocol::BotAddParams::new("Pip", BotFace::Unknown)),
        unknown
    );
    assert_eq!(
        bots.set(&rho_protocol::BotSetParams::new(Some("Pip".into()), None)),
        Err(Refused::NoBot)
    );
    assert!(!fake.file().exists());

    bots.add(&rho_protocol::BotAddParams::new(" Pip ", BotFace::Cat))
        .unwrap();
    let another = Err(Refused::AnotherBot("Pip".to_owned()));
    assert_eq!(
        bots.add(&rho_protocol::BotAddParams::new("Pop", BotFace::Cat)),
        another
    );
    bots.set(&rho_protocol::BotSetParams::new(None, Some(BotFace::Cloud)))
        .unwrap();
    let refused = bots.set(&rho_protocol::BotSetParams::new(
        Some("Pop".into()),
        Some(BotFace::Unknown),
    ));
    assert_eq!(refused, Err(Refused::UnknownFace));
    bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
    bots.read_app(&bots.api().await.unwrap()).await.unwrap();
    let bot = fake.bots().shown().bot.unwrap();
    assert_eq!((bot.name.as_str(), bot.face), ("Pip", BotFace::Cloud));
    assert!(bot.discord.is_some());
}

// Covers: losing a custom look on reload or sending its fallback face to Discord.
// Owner: bot records and sign-in
#[tokio::test]
async fn custom_look_survives_rename_and_sign_in_until_a_face_replaces_it() {
    let fake = Fake::start().await;
    let mut add = rho_protocol::BotAddParams::new("Kit", BotFace::Bunny);
    add.look = Some(
        serde_json::from_value(json!({
            "shape":"cat", "material":"metal", "body":"#123456", "eyes":"#ffffff", "depth":6
        }))
        .unwrap(),
    );
    fake.bots().add(&add).unwrap();
    let bots = fake.bots();
    bots.set(&rho_protocol::BotSetParams::new(Some("Pip".into()), None))
        .unwrap();
    bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
    assert!(fake.world().profile_changes.is_empty());
    let saved = fake.bots().shown().bot.unwrap();
    assert_eq!(
        (saved.name.as_str(), saved.face, saved.look),
        ("Pip", BotFace::Cat, add.look)
    );
    bots.set(&rho_protocol::BotSetParams::new(None, Some(BotFace::Cat)))
        .unwrap();
    assert_eq!(fake.bots().shown().bot.unwrap().look, None);
}

// Covers: a rename adding a look to an old record or erasing a future one.
// Owner: bot persistence
#[tokio::test]
async fn rename_preserves_old_and_future_records() {
    for (look, drawable) in [
        (None, false),
        (Some(json!(["cat", "soft", "#111111", "#ffffff", 6])), false),
        (
            Some(
                json!({"shape":"cat", "material":"soft", "body":"#111111", "eyes":"#ffffff", "depth":6, "pattern":"stripes"}),
            ),
            true,
        ),
        (
            Some(
                json!({"shape":"cat", "material":"soft", "body":"#111111", "eyes":"#ffffff", "depth":9}),
            ),
            false,
        ),
    ] {
        let fake = Fake::start().await;
        let mut bot = json!({"name":"Kit", "face":"cat"});
        if let Some(look) = look {
            bot["look"] = look;
        }
        std::fs::write(fake.file(), json!({"bot":bot}).to_string()).unwrap();
        let bots = fake.bots();
        let shown = bots.shown().bot.unwrap();
        assert_eq!((shown.face, shown.look.is_some()), (BotFace::Cat, drawable));
        bots.set(&rho_protocol::BotSetParams::new(Some("Pip".into()), None))
            .unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
        bot["name"] = json!("Pip");
        assert_eq!(saved["bot"], bot);
    }
}

// Covers: a successful Discord setup leaving a bot without a picture
// Owner: runtime contract
#[tokio::test]
async fn setup_fills_an_empty_discord_picture() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    for (face, name) in [
        (None, "chat"),
        (Some(BotFace::Cat), "cat"),
        (Some(BotFace::Bunny), "bunny"),
        (Some(BotFace::Cloud), "cloud"),
        (Some(BotFace::Shield), "shield"),
        (Some(BotFace::Sprout), "sprout"),
    ] {
        let fake = Fake::start().await;
        let registry = BotRegistry::new(fake.bots());
        let token = SecretValue::new(TOKEN);
        let bots = if let Some(face) = face {
            let bot = registry
                .create(&rho_protocol::BotAddParams::new("rho", face))
                .unwrap();
            bot.add_discord(&token).await.unwrap();
            bot
        } else {
            registry.create_discord(&token).await.unwrap()
        };
        assert_eq!(fake.world().profile_changes.len(), 1);
        bots.add_discord(&token).await.unwrap();
        let world = fake.world();
        let [change] = world.profile_changes.as_slice() else {
            panic!("expected one picture for {name}, got {:?}", world.asked);
        };
        assert_eq!(change.as_object().unwrap().len(), 1);
        let url = change["avatar"].as_str().unwrap();
        let png = STANDARD
            .decode(url.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let path = format!("src/faces/{name}.png");
        assert_eq!(png, std::fs::read(path).unwrap());
    }
}

// Covers: replacing an existing picture or changing an unconfirmed account
// Owner: runtime contract
#[tokio::test]
async fn setup_needs_a_confirmed_empty_profile() {
    for profile in [
        json!([BOT, true, null]),
        json!({ "id": BOT, "bot": true, "avatar": "custom" }),
        json!({ "id": BOT, "bot": true }),
        json!({ "id": BOT, "bot": true, "avatar": false }),
        json!({ "id": BOT, "bot": false, "avatar": null }),
        json!({ "id": BOT, "avatar": null }),
        json!({ "id": JOHN, "bot": true, "avatar": null }),
    ] {
        let fake = Fake::start().await;
        fake.world().profile = profile;
        fake.bots()
            .add_discord(&SecretValue::new(TOKEN))
            .await
            .unwrap();
        assert!(fake.world().profile_changes.is_empty());
    }
}

// Covers: Discord refusing a picture costing the bot its connection
// Owner: runtime contract
#[tokio::test]
async fn setup_keeps_the_bot_if_discord_refuses_the_picture() {
    let fake = Fake::start().await;
    fake.world().refuses = Some(50013);
    let bots = fake.bots();
    bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
    assert_eq!(fake.world().profile_changes.len(), 1);
    assert!(fake.has_token());
    assert!(bots.api().await.is_ok());
}

// Covers: updating Discord before the new bot has a registered address
// Owner: runtime contract
#[tokio::test]
async fn an_unregistered_bot_cannot_change_the_profile() {
    let fake = Fake::start().await;
    let result = fake
        .bots()
        .sign_in(&SecretValue::new(TOKEN), /*creating*/ true, || {
            Err(Refused::ApplicationInUse)
        })
        .await;
    assert_eq!(result, Err(Refused::ApplicationInUse));
    assert!(fake.world().profile_changes.is_empty());
}

// Covers: a stalled Discord profile request blocking setup and removal
// Owner: runtime contract
#[tokio::test]
async fn a_stalled_profile_cannot_hold_the_sign_in_lock() {
    let fake = Fake::start().await;
    let (started, waiting) = tokio::sync::oneshot::channel();
    fake.world().stall_profile = Some(started);
    let bots = fake.bots();
    let token = SecretValue::new(TOKEN);
    let mut setup = std::pin::pin!(bots.add_discord(&token));
    tokio::select! {
        result = &mut setup => panic!("no profile check: {result:?}"),
        ready = waiting => ready.unwrap(),
    }
    let mut remove = std::pin::pin!(bots.begin_removal(Part::Discord));
    assert!(remove.as_mut().now_or_never().is_none());
    tokio::time::pause();
    timeout(std::time::Duration::from_secs(6), setup)
        .await
        .unwrap()
        .unwrap();
    remove.await.unwrap();
    assert!(fake.world().profile_changes.is_empty());
}

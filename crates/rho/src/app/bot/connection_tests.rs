use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::time::timeout;

use super::super::{
    discord::gateway::{Ended, Event},
    ids::ChannelId,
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
        ask(204, None, JOHN, Level::Ask),
        ask(203, None, OWNER, Level::Work),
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
    assert!(!kept.contains("302") && !kept.contains("look"));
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
    assert_eq!(take_all(&bots), []);
    let asked = bots.changed();
    let api = bots.api().await.unwrap();
    bots.read_app(&api).await.unwrap();
    assert_eq!(bots.session_of(CHANNEL), Ok(None));
    fake.connect(&bots);
    timeout(TRIPWIRE, asked).await.unwrap();
    assert_eq!(take_all(&bots), [ask(202, None, JOHN, Level::Ask)]);
    fake.read(&bots).await;
    bots.hear(fake.at(203, OWNER, CHANNEL));
    bots.hear(fake.at(204, JOHN, CHANNEL));
    assert_eq!(take_all(&bots), [ask(204, None, JOHN, Level::Work)]);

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

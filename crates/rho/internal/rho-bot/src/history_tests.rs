use pretty_assertions::assert_eq;
use rho_gateways::discord::ids::ChannelId;

use super::super::{
    record::Level,
    test_support::{ask, take_all, thread, Fake, CHANNEL, JOHN, OWNER},
};

// Covers: an @ written while Rho was off lost, answered twice, or a reading
// of every thread there ever was to find it
// Owner: runtime contract
#[tokio::test]
async fn a_restart_reads_the_history_since_and_only_threads_with_news() {
    let fake = Fake::start().await;
    fake.at(200, OWNER, CHANNEL);
    let bots = fake.in_channel().await;
    bots.hear(fake.at(201, JOHN, CHANNEL));
    drop(bots);

    // 100 were archived after it and as many long before, each a page.
    let (now, old) = ("2026-01-01T00:00:00+00:00", "2014-01-01T00:00:00+00:00");
    let quiet = |at| (1000..1100).map(move |id| thread(id, 150, at));
    let mut archived: Vec<_> = quiet(now).chain(quiet(old)).chain(quiet(old)).collect();
    archived[7] = thread(301, 203, now);
    fake.world().archived = archived;
    fake.world().open = vec![
        thread(300, 202, now),
        thread(302, 150, now),
        // Deleted before it is read.
        thread(404, 203, now),
    ];
    fake.at(202, JOHN, ChannelId(300));
    fake.at(203, JOHN, ChannelId(301));
    fake.at(204, OWNER, CHANNEL);

    let bots = fake.bots();
    fake.connect(&bots);
    fake.read(&bots).await;
    let work = Level::Work;
    let asks = [
        ask(201, /*thread*/ None, JOHN, Level::Ask),
        ask(202, Some(ChannelId(300)), JOHN, Level::Ask),
        ask(203, Some(ChannelId(301)), JOHN, Level::Ask),
        ask(204, /*thread*/ None, OWNER, work),
    ];
    assert_eq!(take_all(&bots), asks);
    let requests = [
        "get /guilds/50/channels",
        "get /guilds/50/threads/active",
        "get /channels/100/threads/archived/public",
        "get /channels/100/threads/archived/public",
        "get /channels/100/messages",
        "get /channels/300/messages",
        "get /channels/404/messages",
        "get /channels/301/messages",
    ];
    assert_eq!(fake.world().asked, requests);

    // A new session reads again, and finds nothing new.
    fake.connect(&bots);
    fake.read(&bots).await;
    assert_eq!(take_all(&bots), []);
}

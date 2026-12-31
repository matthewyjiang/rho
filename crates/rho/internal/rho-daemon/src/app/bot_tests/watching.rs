use super::session::{call, obeying, tools_of};
use rho_bot::{test_support::*, *};
use std::sync::Arc;

use rho_protocol::BotLevel;
use serde_json::json;

use rho_git::git::test_git::git;
use rho_pull_requests::{PullRequests, ScriptedForge};
use rho_sessions::app::unix_ms;

// Covers: news told in another place than where it was asked for, twice, to
// nobody because whoever asked may not ask any more or its turn began another
// watch, or after someone had it stopped
// Owner: the tools of a channel and the bot's record
#[tokio::test]
async fn news_is_told_once_in_each_place_that_asked() {
    let fake = Fake::start().await;
    let (bots, session, _) = obeying(&fake).await;
    let forge = ScriptedForge::new();
    let state = tempfile::tempdir().unwrap();
    let service = PullRequests::open(state.path(), Arc::clone(&forge));
    let id = rho_sdk::SessionId::from_string("session").unwrap();
    let inbox = service.inbox(&id, &bots.folder(CHANNEL));
    let (host, _) = tools_of(&session, Some(&inbox), &bots.folder(CHANNEL));
    let project = tempfile::tempdir().unwrap();
    let shop = rho_other_agents::paths::canonicalize(project.path()).unwrap();
    git(&shop, &["init", "--quiet"]);
    let url = "https://github.com/acme/shop";
    git(&shop, &["remote", "add", "origin", url]);
    bots.set_can_read(CHANNEL, &shop, /*allowed*/ true).unwrap();
    let tool = |name| call(&host, name, json!({ "pull_request": "#12" }));
    let polled = async |minutes: u64| {
        service.tick(unix_ms() + minutes * 60_000).await;
        let news = inbox.take_news();
        bots.tell_news(id.as_str(), &news).unwrap();
        inbox.acknowledge(&news);
        news
    };
    let next = || match bots.next_turn(CHANNEL).unwrap() {
        Some(NextTurn::News(watch)) => Some(watch),
        _ => None,
    };
    let thread = ChannelId(301);

    forge.set_open("acme/shop#12", &["lint"], &[]);
    tool("watch_pull_request").await.unwrap();
    let in_thread = ask(210, Some(thread), JOHN, Level::Ask);
    session.turn_began(Asker::At(in_thread));
    tool("watch_pull_request").await.unwrap();
    assert!(next().is_none());

    bots.set_level(CHANNEL, JOHN, BotLevel::None).await.unwrap();
    forge.set_open("acme/shop#12", &[], &["lint"]);
    polled(2).await;
    while let Some(watch) = next() {
        assert!(rho_sessions::app::pull_request_news::updates(watch.news()).contains("lint"));
        session.turn_began(Asker::Watcher(watch.ask.clone()));
        session.post("It failed.", &[]).await.unwrap();
        bots.news_was_told(CHANNEL, &watch, /*finished*/ true);
    }
    let posted = fake.world().posted.clone();
    let places: Vec<_> = posted.into_iter().map(|(place, _)| place).collect();
    assert_eq!(places, [CHANNEL, thread]);

    // Its turn has it watched anew, as after too many comments.
    forge.set_merged("acme/shop#12");
    let ended = polled(4).await;
    let watch = next().unwrap();
    session
        .watch(&watch.ask, watch.news()[0].pr.clone())
        .unwrap();
    bots.news_was_told(CHANNEL, &watch, /*finished*/ true);
    let place = watch.ask.thread;
    bots.tell_news(id.as_str(), &ended).unwrap();
    assert!(bots.renewed(place));
    tool("unwatch_pull_request").await.unwrap();
    assert!(next().is_none());
}

use rho_gateways::discord::ids::ChannelId;

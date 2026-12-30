use std::sync::Arc;

use rho_protocol::BotLevel;
use serde_json::json;

use super::{
    super::{
        answering::NextTurn,
        record::Level,
        session::tests::{call, obeying, tools_of},
        test_support::{ask, Fake, CHANNEL, JOHN},
        Asker,
    },
    *,
};
use crate::{
    app::{
        pull_requests::{PullRequests, ScriptedForge},
        unix_ms,
    },
    git::test_git::git,
};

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
    let shop = crate::paths::canonicalize(project.path()).unwrap();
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
        assert!(watch.turn().prompt.contains("lint"));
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
    bots.watch(CHANNEL, &watch.ask, watch.pr.clone()).unwrap();
    bots.news_was_told(CHANNEL, &watch, /*finished*/ true);
    let place = watch.ask.thread;
    bots.tell_news(id.as_str(), &ended).unwrap();
    let discord = bots.state().record.discord().unwrap().channels[&CHANNEL].clone();
    let renewed = discord.watches.iter().find(|it| it.ask.thread == place);
    assert!(renewed.unwrap().news_since().is_some());

    tool("unwatch_pull_request").await.unwrap();
    assert!(next().is_none());
}

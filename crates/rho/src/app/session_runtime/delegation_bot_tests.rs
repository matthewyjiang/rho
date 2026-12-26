use pretty_assertions::assert_eq;
use rho_protocol::BotLevel;
use rho_sdk::{
    model::ModelIdentity,
    provider::{ScriptedProvider, ScriptedTurn},
    ProviderError, Rho, SessionOptions, UserInput,
};

use super::{BackgroundWait, Delegation};
use crate::{
    app::{
        background_delivery::BackgroundSources,
        bot::{
            test_support::{Fake, CHANNEL, JOHN},
            Asker, BotSession,
        },
    },
    git::test_git::git,
    paths::BotPlace,
    session::SessionPersistence,
    tools::workflow_tracker::WorkflowRunTracker,
};

/// What a turn of the bot did before its model had no more to say.
#[derive(Clone, Copy, Debug)]
enum Did {
    Nothing,
    Posted,
    Reacted,
    AskedForWork,
}

// Covers: an owner asked for work, and the next one who @s the bot answered,
// only minutes after the bot said so, as its model's empty end was retried; and
// a turn that did nothing taken for done
// Owner: session runtime
#[tokio::test]
async fn an_empty_answer_ends_a_turn_of_the_bot_that_did_something() {
    for (place, did, requests) in [
        (BotPlace::Chat, Did::Nothing, Err(1)),
        (BotPlace::Chat, Did::Posted, Ok(1)),
        (CHANNEL.place(), Did::Nothing, Err(1)),
        (CHANNEL.place(), Did::Posted, Ok(1)),
        (CHANNEL.place(), Did::Reacted, Ok(1)),
        // Whoever asked has no answer yet, so it is reminded once.
        (CHANNEL.place(), Did::AskedForWork, Ok(2)),
    ] {
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let code = tempfile::tempdir().unwrap();
        let project = crate::paths::canonicalize(code.path()).unwrap();
        git(&project, &["init", "--quiet"]);
        bots.set_can_read(CHANNEL, &project, /*allowed*/ true)
            .unwrap();
        bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();

        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [(); 2].map(|()| ScriptedTurn::failed(ProviderError::empty_response("nothing"))),
        );
        let runtime = Rho::builder()
            .provider(provider.clone())
            .provider_max_retries(0)
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::new()).await.unwrap();
        let bot = bots.session_in(place, session.id());
        bots.set_talks_in(place, session.id()).unwrap();
        fake.asks(&bots, 201);
        let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
        if let BotSession::Channel(_) = &bot {
            assert!(bots.take_ask(CHANNEL, &ask, session.id().as_str()).unwrap());
        }
        bot.turn_began(Asker::At(ask));
        match (&bot, did) {
            (_, Did::Nothing) => {}
            (BotSession::Chat(chat), _) => chat.say("Done.").unwrap(),
            (BotSession::Channel(channel), Did::Posted) => {
                channel
                    .post(
                        "Done.",
                        &crate::tools::message_channel::Mentions::Prefix(vec![]),
                    )
                    .await
                    .map(drop)
                    .unwrap();
            }
            (BotSession::Channel(channel), Did::Reacted) => {
                channel.react("👍").await.map(drop).unwrap();
            }
            (BotSession::Channel(channel), Did::AskedForWork) => {
                let folder = project.to_str().unwrap();
                channel.start_work(folder, "x").await.map(drop).unwrap();
            }
        }

        let workflows = WorkflowRunTracker::new();
        let mut host = Delegation::attach(
            &session,
            BackgroundSources {
                surfaces: None,
                pull_requests: None,
                triggers: None,
                lost_work: None,
                subagents: None,
                processes: None,
                workflows: &workflows,
                peer_sessions: None,
                answers: None,
            },
            BackgroundWait::HostTurns,
            /*storage*/ None,
            SessionPersistence::Saved,
            /*held*/ &mut None,
        )
        .unwrap()
        .answering(Some(bot));
        let mut run = session.start(UserInput::text("look")).await.unwrap();
        Delegation::drive(&mut host, async {
            while run.next_event().await.is_some() {}
        })
        .await;

        let ended = run.outcome().await.is_ok();
        let made = provider.recorded_requests().len();
        let got = if ended { Ok(made) } else { Err(made) };
        assert_eq!(got, requests, "{place:?}, {did:?}");
    }
}

use pretty_assertions::assert_eq;
use rho_protocol::BotLevel;
use rho_sdk::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    InputBoundary, ProviderError, Rho, Session, SessionOptions, UserInput,
};

use super::{BackgroundWait, Delegation};
use crate::app::background_delivery::BackgroundSources;
use crate::git::test_git::git;
use crate::{session::SessionPersistence, tools::workflow_tracker::WorkflowRunTracker};
use rho_bot::paths::BotPlace;
use rho_bot::{
    test_support::{Fake, CHANNEL, JOHN},
    Asker, BotSession,
};

/// What a turn of the bot did before its model had no more to say.
#[derive(Clone, Copy, Debug)]
enum Did {
    Nothing,
    Posted,
    Reacted,
    AskedForWork,
}

/// What serves `session` a turn as `bot`, with no work in the background.
fn answering(session: &Session, bot: BotSession) -> Delegation {
    Delegation::attach(
        session,
        BackgroundSources {
            surfaces: None,
            pull_requests: None,
            triggers: None,
            lost_work: None,
            subagents: None,
            processes: None,
            workflows: &WorkflowRunTracker::new(),
            peer_sessions: None,
            answers: None,
        },
        BackgroundWait::HostTurns,
        /*storage*/ None,
        SessionPersistence::Saved,
        /*held*/ &mut None,
    )
    .unwrap()
    .answering(Some(bot))
}

// Covers: an owner asked for work, and the next one who @s the bot answered,
// only minutes after the bot said so, as its model's empty end was retried; and
// a turn that did nothing taken for done
// Owner: session runtime
#[tokio::test]
async fn an_empty_answer_ends_a_turn_of_the_bot_that_did_something() {
    for (place, by_owner, did, requests) in [
        // Reminded once, and then its silence is the answer.
        (BotPlace::Chat, true, Did::Nothing, Ok(2)),
        (BotPlace::Chat, true, Did::Posted, Ok(1)),
        // Nobody waits for an answer.
        (BotPlace::Chat, false, Did::Nothing, Ok(1)),
        (CHANNEL.into(), false, Did::Nothing, Err(1)),
        (CHANNEL.into(), false, Did::Posted, Ok(1)),
        (CHANNEL.into(), false, Did::Reacted, Ok(1)),
        // Whoever asked has no answer yet, so it is reminded once.
        (CHANNEL.into(), false, Did::AskedForWork, Ok(2)),
    ] {
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let code = tempfile::tempdir().unwrap();
        let project = rho_other_agents::paths::canonicalize(code.path()).unwrap();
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
        if let (BotSession::Chat(chat), true) = (&bot, by_owner) {
            chat.owner_joined();
        }
        match (&bot, did) {
            (_, Did::Nothing) => {}
            (BotSession::Chat(chat), _) => chat.say("Done.").unwrap(),
            (BotSession::Channel(channel), Did::Posted) => {
                channel.post("Done.", &[]).await.map(drop).unwrap();
            }
            (BotSession::Channel(channel), Did::Reacted) => {
                channel.react("👍").await.map(drop).unwrap();
            }
            (BotSession::Channel(channel), Did::AskedForWork) => {
                let folder = project.to_str().unwrap();
                channel
                    .start_work(
                        rho_bot::WorkTarget::Project(folder.to_owned()),
                        "x",
                        crate::app::bot_links::ask::<rho_protocol::methods::BotLinkedFolderAsked>,
                    )
                    .await
                    .map(drop)
                    .unwrap();
            }
        }

        let mut host = answering(&session, bot);
        let mut run = session.start(UserInput::text("look")).await.unwrap();
        Delegation::drive(&mut host, async {
            while run.next_event().await.is_some() {}
        })
        .await;

        let ended = run.outcome().await.is_ok();
        let made = provider.recorded_requests().len();
        let got = if ended { Ok(made) } else { Err(made) };
        assert_eq!(got, requests, "{place:?}, by owner: {by_owner}, {did:?}");
    }
}

// Covers: a steer that arrives while the reminder is on its way must not lose
// it: the model is reminded at the turn's next end, and only once
// Owner: session runtime
#[tokio::test]
async fn a_reminder_refused_for_a_steer_is_given_once() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        ["silent", "steered", "reminded"].map(|text| {
            let text = ContentBlock::Text(text.into());
            ScriptedTurn::completed(ModelResponse::Assistant(vec![text]))
        }),
    );
    let runtime = Rho::builder().provider(provider.clone()).build().unwrap();
    let session = runtime.session(SessionOptions::new()).await.unwrap();
    let bot = bots.session_in(BotPlace::Chat, session.id());
    bot.turn_began(Asker::Owner);
    let BotSession::Chat(chat) = &bot else {
        unreachable!("the chat's place")
    };
    chat.owner_joined();
    let mut host = answering(&session, bot);
    let mut run = session.start(UserInput::text("look")).await.unwrap();
    let request = loop {
        tokio::select! {
            Some(request) = host.requests.recv() => {
                if request.boundary() == InputBoundary::BeforeCompletion {
                    break request;
                }
                host.respond(request).await;
            }
            Some(_) = run.next_event() => {}
        }
    };
    run.steer(UserInput::text("change course")).await.unwrap();
    assert!(host.respond(request).await.is_none());
    Delegation::drive(&mut host, async {
        while run.next_event().await.is_some() {}
    })
    .await;

    assert_eq!(run.outcome().await.unwrap().text(), "reminded");
    let told: Vec<_> = provider
        .recorded_requests()
        .into_iter()
        .map(|request| request.messages.last().cloned().unwrap())
        .collect();
    assert_eq!(told[..2], ["look", "change course"].map(Message::user_text));
    assert!(matches!(told[2..], [Message::BoundaryInput(_)]));
}

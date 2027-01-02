use rho_bot::{test_support::*, *};

use pretty_assertions::assert_eq;

use rho_sdk::{HostInputResponse, ToolHost, ToolHostCall, ToolHostEvent};
use rho_sessions::tools::{
    message_channel::{chat_bundle, TOOL_NAME},
    sdk_registry::ToolBundle,
};
use serde_json::json;

async fn refused_without_asking(host: &ToolHost, proposal: ToolHostCall) {
    let mut run = host.start(proposal).unwrap();
    while let Some(event) = run.next_event().await {
        assert!(!matches!(event, ToolHostEvent::HostInputRequested(_)));
    }
    assert!(run.outcome().await.is_err());
}

// Covers: a private reply escaping the chat or a proposal reaching Discord
// without its own live, explicit owner answer, including on replay or cancellation.
// Owner: the private bot tool, through its host and the fake Discord API
#[tokio::test]
async fn only_the_confirmed_message_leaves_the_chat() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_chat(&id("chat")).unwrap();
    let chat = bots.chat_session(&id("chat"));
    let host = ToolHost::builder()
        .tool_shared(chat_bundle(chat.clone()).tools()[0].clone())
        .invocation_source(ToolInvocationSource::Model)
        .build()
        .unwrap();
    let call = |args| ToolHostCall::new(TOOL_NAME, args);
    let proposal =
        || call(json!({"text":"@everyone hi", "destination":CHANNEL, "mentions":["3", ROBOT]}));
    host.invoke(call(json!({"text":"Example: tell John hi"})))
        .await
        .unwrap();
    for args in [
        json!({"text":"hi", "destination":null}),
        json!({"text":"hi", "mentions":["3"]}),
        json!({"text":"hi", "channel":CHANNEL}),
    ] {
        assert!(host.invoke(call(args)).await.is_err());
    }
    let mut previous = None;
    for decision in ["no", "agent", "cancelled", "forgotten", "yes"] {
        bots.set_chat(&id("chat")).unwrap();
        let mut run = host.start(proposal()).unwrap();
        while let Some(event) = run.next_event().await {
            let ToolHostEvent::HostInputRequested(mut pending) = event else {
                continue;
            };
            let request = pending.request();
            assert!(request.is_user_only() && request.timeout_fallback().is_none());
            let question = &request.questions()[0];
            assert!(question.default_value().is_none());
            assert!(question.prompt().contains("@everyone␠hi"));
            let yes =
                HostInputResponse::new().answer(question.id(), [question.choices()[1].value()]);
            let no =
                HostInputResponse::new().answer(question.id(), [question.choices()[0].value()]);
            if let Some(old) = previous.replace(yes.clone()) {
                assert!(pending.respond(old).is_err());
            }
            let answer = match decision {
                "no" => no,
                "agent" => yes.with_source(HostInputSource::Agent),
                "cancelled" => {
                    run.cancel();
                    continue;
                }
                "forgotten" => {
                    bots.forget_session(&id("chat"));
                    yes
                }
                _ => yes,
            };
            pending.respond(answer).unwrap();
        }
        let result = run.outcome().await;
        if decision != "yes" {
            assert!(result.is_err() && fake.said().is_empty());
            continue;
        }
        let link = result.unwrap();
        assert_eq!(link.content(), "https://discord.com/channels/50/100/1");
    }
    assert_eq!(fake.said(), ["<@3> <@8> @everyone hi"]);
    let (channel, body) = fake.world().posted[0].clone();
    assert_eq!(channel, CHANNEL);
    assert_eq!(
        body["allowed_mentions"],
        json!({"parse":[], "users":["3", "8"], "replied_user":false})
    );
    assert!(body.get("message_reference").is_none());
    assert_eq!(body["enforce_nonce"], true);
}

// Covers: skipping confirmation for a script, unchecked mention, another
// channel or another bot when one channel has approval turned off.
// Owner: the private bot tool, through its host and the fake Discord API
#[tokio::test]
async fn without_approval_only_the_question_is_skipped() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.add_channel(OTHER).await.unwrap();
    let registry = rho_bot::BotRegistry::new(bots.clone());
    let sibling = registry
        .create(&rho_protocol::BotAddParams::new(
            "Robin",
            rho_protocol::BotFace::Cat,
        ))
        .unwrap();
    fake.another_in_channel(&sibling).await;
    fake.read(&bots).await;
    fake.require_post_approval(&bots, /*required*/ false);
    bots.set_chat(&id("chat")).unwrap();
    sibling.set_chat(&id("sibling")).unwrap();
    let chat = bots.chat_session(&id("chat"));
    let sibling = sibling.chat_session(&id("sibling"));
    let host = |chat: &ChatSession, source| {
        ToolHost::builder()
            .tool_shared(chat_bundle(chat.clone()).tools()[0].clone())
            .invocation_source(source)
            .build()
            .unwrap()
    };
    let model = host(&chat, ToolInvocationSource::Model);
    let post = |channel: ChannelId, mention: &str| {
        ToolHostCall::new(
            TOOL_NAME,
            json!({"text":"@everyone hi", "destination":channel, "mentions":[mention]}),
        )
    };
    BotSession::Chat(chat.clone()).turn_began(Asker::Other);
    let script = host(&chat, ToolInvocationSource::Host);
    refused_without_asking(&script, post(CHANNEL, "3")).await;
    for (channel, mention) in [(CHANNEL, "4"), (ChannelId(999), "3")] {
        refused_without_asking(&model, post(channel, mention)).await;
    }
    for (chat, channel) in [(&chat, OTHER), (&sibling, CHANNEL)] {
        let host = host(chat, ToolInvocationSource::Model);
        let mut run = host.start(post(channel, "3")).unwrap();
        let mut asked = false;
        while let Some(event) = run.next_event().await {
            if let ToolHostEvent::HostInputRequested(mut pending) = event {
                asked = true;
                let question = &pending.request().questions()[0];
                let no =
                    HostInputResponse::new().answer(question.id(), [question.choices()[0].value()]);
                pending.respond(no).unwrap();
            }
        }
        assert!(asked && run.outcome().await.is_err());
    }
    assert!(fake.said().is_empty());

    let mut run = model.start(post(CHANNEL, "3")).unwrap();
    while let Some(event) = run.next_event().await {
        assert!(!matches!(event, ToolHostEvent::HostInputRequested(_)));
    }
    let link = run.outcome().await.unwrap();
    assert_eq!(link.content(), "https://discord.com/channels/50/100/1");
    assert_eq!(fake.said(), ["<@3> @everyone hi"]);
    assert_eq!(
        fake.world().posted[0].1["allowed_mentions"],
        json!({"parse":[], "users":["3"], "replied_user":false})
    );
}

fn id(session: &str) -> SessionId {
    SessionId::from_string(session).unwrap()
}
// Covers: private confirmation following a sibling onto the same channel
// or surviving replacement of the approved route.
// Owner: private message tool and fake Discord
#[tokio::test]
async fn pending_confirmation_belongs_to_one_bot_and_link() {
    let fake = Fake::start().await;
    let first = fake.in_channel().await;
    let registry = rho_bot::BotRegistry::new(first.clone());
    let other = registry
        .create(&rho_protocol::BotAddParams::new(
            "Robin",
            rho_protocol::BotFace::Cat,
        ))
        .unwrap();
    fake.another_in_channel(&other).await;
    first.set_chat(&id("first")).unwrap();
    other.set_chat(&id("second")).unwrap();
    let chat = first.chat_session(&id("first"));
    let host = ToolHost::builder()
        .tool_shared(chat_bundle(chat.clone()).tools()[0].clone())
        .invocation_source(ToolInvocationSource::Model)
        .build()
        .unwrap();
    for change in ["rename", "relink", "sibling", "remove"] {
        BotSession::Chat(chat.clone()).turn_began(Asker::Owner);
        let call = ToolHostCall::new(TOOL_NAME, json!({"destination":CHANNEL,"text":change}));
        let mut run = host.start(call).unwrap();
        let mut asked = false;
        while let Some(event) = run.next_event().await {
            let ToolHostEvent::HostInputRequested(mut pending) = event else {
                continue;
            };
            asked = true;
            let question = &pending.request().questions()[0];
            assert!(question.prompt().contains("(100)"));
            let answer =
                HostInputResponse::new().answer(question.id(), [question.choices()[1].value()]);
            match change {
                "rename" => first
                    .set(&rho_protocol::BotSetParams::new(
                        first.bot_id(),
                        Some("Finch".into()),
                        None,
                    ))
                    .unwrap(),
                "relink" => {
                    fake.remove(&first, Part::Channel(CHANNEL)).await;
                    first.add_channel(CHANNEL).await.unwrap();
                    fake.read(&first).await;
                }
                "sibling" => registry
                    .get(other.id())
                    .unwrap()
                    .set(&rho_protocol::BotSetParams::new(
                        other.bot_id(),
                        Some("Finch".into()),
                        None,
                    ))
                    .unwrap(),
                _ => fake.remove(&first, Part::Whole).await,
            }
            pending.respond(answer).unwrap();
        }
        assert!(asked);
        assert_eq!(run.outcome().await.is_ok(), change == "sibling");
    }
    assert_eq!(fake.said(), ["sibling"]);
    assert_eq!(
        fake.world().messages[&CHANNEL][0]["author"]["id"],
        json!(BOT)
    );
    assert!(registry
        .get(other.id())
        .unwrap()
        .session_of(CHANNEL)
        .is_ok());
}

use rho_gateways::discord::ids::ChannelId;
use rho_sdk::{tool::ToolInvocationSource, HostInputSource, SessionId};

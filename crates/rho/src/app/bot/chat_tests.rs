use std::sync::atomic::Ordering;

use pretty_assertions::assert_eq;

use super::{super::test_support::Fake, *};
use crate::app::bot::{
    removal::Part,
    test_support::{CHANNEL, OTHER},
};

use crate::tools::{
    message_channel::{chat_bundle, TOOL_NAME},
    sdk_registry::ToolBundle,
};
use rho_sdk::{HostInputResponse, ToolHost, ToolHostCall, ToolHostEvent};
use serde_json::json;

async fn refused_without_asking(host: &ToolHost, proposal: ToolHostCall) {
    let mut run = host.start(proposal).unwrap();
    while let Some(event) = run.next_event().await {
        assert!(!matches!(event, ToolHostEvent::HostInputRequested(_)));
    }
    assert!(run.outcome().await.is_err());
}

// Covers: a private reply escaping the chat or a proposal reaching Discord
// without its own live, explicit owner answer, including on replay, or a post
// taken for the answer the owner is owed.
// Owner: the private bot tool, through its host and the fake Discord API
#[tokio::test]
async fn only_the_confirmed_message_leaves_the_chat() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_chat(&id("chat")).unwrap();
    let chat = bots.chat_session(&id("chat"));
    // One host serializes calls. Two can race for the same private turn.
    let client = || {
        ToolHost::builder()
            .tool_shared(chat_bundle(chat.clone()).tools()[0].clone())
            .invocation_source(ToolInvocationSource::Model)
            .build()
            .unwrap()
    };
    let (host, other) = (client(), client());
    let call = |args| ToolHostCall::new(TOOL_NAME, args);
    let proposal = || call(json!({"text":"@everyone hi", "destination":CHANNEL, "mentions":["3"]}));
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
    refused_without_asking(&host, proposal()).await;
    let mut previous = None;
    for decision in [
        "no",
        "agent",
        "ended",
        "steered",
        "acted",
        "forgotten",
        "yes",
    ] {
        bots.set_chat(&id("chat")).unwrap();
        BotSession::Chat(chat.clone()).turn_began(Asker::Owner);
        let mut owner = Some(chat.owner_turn(|| true));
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
            refused_without_asking(&other, proposal()).await;
            let answer = match decision {
                "no" => no,
                "agent" => yes.with_source(HostInputSource::Agent),
                "steered" => {
                    chat.steered();
                    yes
                }
                "acted" => {
                    chat.acted_on();
                    yes
                }
                "forgotten" => {
                    bots.forget_session(&id("chat"));
                    yes
                }
                "ended" => {
                    drop(owner.take());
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
        let session = BotSession::Chat(chat.clone());
        assert!(session.reminder().is_some() && session.may_end());
        refused_without_asking(&host, proposal()).await;
    }
    assert_eq!(fake.said(), ["<@3> @everyone hi"]);
    let (channel, body) = fake.world().posted[0].clone();
    assert_eq!(channel, CHANNEL);
    assert_eq!(
        body["allowed_mentions"],
        json!({"parse":[], "users":["3"], "replied_user":false})
    );
    assert!(body.get("message_reference").is_none());
    assert_eq!(body["enforce_nonce"], true);

    fake.owner_exchange(&bots, &id("channel")).await;
    let before = fake.said();
    BotSession::Chat(chat.clone()).turn_began(Asker::Other);
    assert!(chat.take_exchanges().is_some());
    refused_without_asking(&host, proposal()).await;
    assert_eq!(fake.said(), before);
}

// Covers: turning the question off for one channel letting anything but the
// owner's own turn post, a turn post twice, an unchecked mention or another
// channel or bot go unasked.
// Owner: the private bot tool, through its host and the fake Discord API
#[tokio::test]
async fn without_approval_only_the_question_is_skipped() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.add_channel(OTHER).await.unwrap();
    let registry = crate::app::bot::BotRegistry::new(bots.clone());
    let sibling = registry
        .create(
            "Robin",
            rho_protocol::BotFace::Cat,
            /*additional*/ true,
        )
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
    let begin = |chat: &ChatSession| {
        BotSession::Chat(chat.clone()).turn_began(Asker::Owner);
        chat.owner_turn(|| true)
    };

    BotSession::Chat(chat.clone()).turn_began(Asker::Other);
    refused_without_asking(&model, post(CHANNEL, "3")).await;
    drop(begin(&chat));
    refused_without_asking(&model, post(CHANNEL, "3")).await;
    let turn = begin(&chat);
    let script = host(&chat, ToolInvocationSource::Host);
    refused_without_asking(&script, post(CHANNEL, "3")).await;
    chat.steered();
    refused_without_asking(&model, post(CHANNEL, "3")).await;
    drop(turn);
    for (channel, mention) in [(CHANNEL, "4"), (ChannelId(999), "3")] {
        let _turn = begin(&chat);
        refused_without_asking(&model, post(channel, mention)).await;
    }
    for (chat, channel) in [(&chat, OTHER), (&sibling, CHANNEL)] {
        let _turn = begin(chat);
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

    let _turn = begin(&chat);
    let mut run = model.start(post(CHANNEL, "3")).unwrap();
    while let Some(event) = run.next_event().await {
        assert!(!matches!(event, ToolHostEvent::HostInputRequested(_)));
    }
    let link = run.outcome().await.unwrap();
    assert_eq!(link.content(), "https://discord.com/channels/50/100/1");
    refused_without_asking(&model, post(CHANNEL, "3")).await;
    assert_eq!(fake.said(), ["<@3> @everyone hi"]);
    assert_eq!(
        fake.world().posted[0].1["allowed_mentions"],
        json!({"parse":[], "users":["3"], "replied_user":false})
    );
}

fn id(session: &str) -> SessionId {
    SessionId::from_string(session).unwrap()
}

// Covers: a turn that ends in silence unnoticed, one that is reminded again
// and again or after its answer, and a count of them that is wrong
// Owner: runtime contract
#[tokio::test]
async fn a_silent_turn_is_reminded_once() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let chat = bots.chat_session(&id("chat"));
    let session = bots.session_in(BotPlace::Chat, &id("chat"));
    let count = || {
        let tally = &bots.0.reminded.chat;
        let count = |count: &std::sync::atomic::AtomicU64| count.load(Ordering::Relaxed);
        (count(&tally.needed), count(&tally.failed))
    };

    assert!(chat.say(" \n").is_err());
    assert!(chat.reminder().is_some());
    chat.reminded();
    chat.say("Hello").unwrap();
    assert!(chat.reminder().is_none());
    assert_eq!(count(), (1, 0));

    session.turn_began(Asker::Owner);
    assert!(session.reminder().is_some());
    session.reminded();
    assert_eq!(count(), (2, 0));
    assert!(session.reminder().is_none() && session.reminder().is_none());
    assert_eq!(count(), (2, 1));
}

// Covers: a chat that can't be opened again after its session was deleted,
// or that a bot added later inherits, and a deleted session of another place
// that takes the chat with it
// Owner: runtime contract
#[tokio::test]
async fn a_chat_lasts_until_it_or_the_bot_is_deleted() {
    let fake = Fake::start().await;
    let bots = fake.bots();
    assert_eq!(bots.chat(), Err(Refused::NoBot));
    bots.add("Pip", Default::default()).unwrap();
    assert_eq!(bots.chat(), Ok(None));
    let chat = bots.session_in(BotPlace::Chat, &id("first"));
    assert!(!chat.is_current());
    bots.set_chat(&id("first")).unwrap();
    assert!(chat.is_current());
    // As the next daemon finds it.
    let bots = fake.bots();
    bots.forget_session(&id("other"));
    assert_eq!(bots.chat(), Ok(Some("first".to_owned())));
    bots.forget_session(&id("first"));
    assert_eq!(bots.chat(), Ok(None));
    bots.set_chat(&id("second")).unwrap();
    fake.remove(&bots, Part::Whole).await;
    bots.add("Pop", Default::default()).unwrap();
    assert_eq!(bots.chat(), Ok(None));
}

// Covers: a chat that can't find what was said in its channels, or is told of
// channels it doesn't have
// Owner: runtime contract
#[tokio::test]
async fn it_knows_the_session_of_each_channel() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let chat = bots.chat_session(&id("chat"));
    let says = |what: &str| chat.host_prompt(&SeenFiles::default()).text.contains(what);
    assert!(says("Lunar") && !says("0e1f-talk"));
    bots.set_session(CHANNEL, "0e1f-talk").unwrap();
    assert!(says("0e1f-talk"));
    // Deleted by hand, it is found no more.
    bots.forget_session(&id("0e1f-talk"));
    assert!(says("Lunar") && !says("0e1f-talk"));
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    assert!(!says("Lunar"));
}

// Covers: private confirmation following a sibling onto the same channel
// or surviving replacement of the approved route.
// Owner: private message tool and fake Discord
#[tokio::test]
async fn pending_confirmation_belongs_to_one_bot_and_link() {
    let fake = Fake::start().await;
    let first = fake.in_channel().await;
    let registry = crate::app::bot::BotRegistry::new(first.clone());
    let other = registry
        .create(
            "Robin",
            rho_protocol::BotFace::Cat,
            /*additional*/ true,
        )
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
        let _turn = chat.owner_turn(|| true);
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
                "rename" => first.set(Some("Finch"), None).unwrap(),
                "relink" => {
                    fake.remove(&first, Part::Channel(CHANNEL)).await;
                    first.add_channel(CHANNEL).await.unwrap();
                    fake.read(&first).await;
                }
                "sibling" => registry
                    .get(other.id())
                    .unwrap()
                    .set(Some("Finch"), None)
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
        json!(super::super::test_support::BOT)
    );
    assert!(registry
        .get(other.id())
        .unwrap()
        .session_of(CHANNEL)
        .is_ok());
}

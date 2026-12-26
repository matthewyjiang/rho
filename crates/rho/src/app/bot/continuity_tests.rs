use pretty_assertions::assert_eq;

use super::{
    super::{
        discord::gateway::Event,
        record::Level,
        test_support::{ask, Fake, CHANNEL, JOHN, OWNER},
        Part,
    },
    *,
};

// Covers: a forged or delayed message presented as an owner's question,
// or an undelivered draft appearing in a private model request.
// Owner: bot exchange projection
#[tokio::test]
async fn only_a_fresh_human_owner_question_with_a_delivered_reply_crosses() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let chat = SessionId::from_string("private").unwrap();
    let talk = SessionId::from_string("public").unwrap();
    bots.set_chat(&chat).unwrap();
    bots.set_session(CHANNEL, talk.as_str()).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let id = u64::try_from(now + 1000 - MessageId(0).at_ms()).unwrap() << 22;
    for (offset, author, bot, webhook) in [
        (0, OWNER, false, None),
        (1, JOHN, false, None),
        (2, OWNER, true, None),
        (3, OWNER, false, Some("123")),
        (4, OWNER, false, None),
    ] {
        let id = if offset == 0 { 201 } else { id + offset };
        let ask = ask(id, /*thread*/ None, OWNER, Level::Work);
        let message = serde_json::from_value(json!({
            "id": ask.message, "type": 0, "webhook_id": webhook,
            "author": {"id": author, "username": "same", "bot": bot},
            "content": "🦀\n\u{0001}".repeat(200),
        }))
        .unwrap();
        bots.hear(fake.at(id, OWNER, CHANNEL));
        bots.read_question(CHANNEL, &ask, &message);
        assert!(bots.take_ask(CHANNEL, &ask, talk.as_str()).unwrap());
        if offset != 4 {
            assert!(bots.channel_request(CHANNEL, &talk, &ask).is_none());
        }
        assert!(bots.take_exchanges(&chat).is_none());
        bots.delivered(CHANNEL, &talk, &ask, "posted");
        if offset == 4 {
            for next in [id + 1, id + 2] {
                bots.hear(fake.at(next, OWNER, CHANNEL));
                bots.read_ask(
                    CHANNEL,
                    &super::super::test_support::ask(
                        next,
                        /*thread*/ None,
                        OWNER,
                        Level::Work,
                    ),
                )
                .await
                .unwrap()
                .unwrap();
            }
        }
        let request = bots.take_exchanges(&chat);
        assert_eq!(request.is_some(), offset == 4);
        bots.turn_was(CHANNEL, super::super::TurnWas::Finished);
    }
}

// Covers: removal then reuse of the same channel and talk reviving a reply,
// or two private requests receiving the same note.
// Owner: bot exchange lifetime
#[tokio::test]
async fn only_one_current_chat_can_take_a_still_linked_exchange() {
    for (event, expected) in [
        (Some(Event::ServerGone(ServerId(51))), 1),
        (Some(Event::ServerChanged(ServerId(50))), 0),
        (None, 0),
    ] {
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let chat = SessionId::from_string("chat").unwrap();
        bots.set_chat(&chat).unwrap();
        fake.owner_exchange(&bots, &SessionId::from_string("channel").unwrap())
            .await;
        assert!(bots
            .take_exchanges(&SessionId::from_string("wrong").unwrap())
            .is_none());
        if let Some(event) = event {
            bots.hear(event);
        } else {
            fake.remove(&bots, Part::Channel(CHANNEL)).await;
            bots.add_channel(CHANNEL).await.unwrap();
            bots.set_session(CHANNEL, "channel").unwrap();
        }
        let received = std::thread::scope(|scope| {
            let first = scope.spawn(|| bots.take_exchanges(&chat));
            let second = bots.take_exchanges(&chat);
            [first.join().unwrap(), second]
                .into_iter()
                .flatten()
                .count()
        });
        assert_eq!(received, expected);
    }
}

// Covers: already consumed answers displacing a late first reply in another thread.
// Owner: bot exchange lifetime
#[tokio::test]
async fn a_late_reply_still_counts_after_newer_answers_were_used() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let chat = SessionId::from_string("chat").unwrap();
    let talk = SessionId::from_string("talk").unwrap();
    bots.set_chat(&chat).unwrap();
    bots.set_session(CHANNEL, talk.as_str()).unwrap();
    let thread = ChannelId(300);
    let details = super::super::test_support::thread(300, 300, "");
    bots.hear(Event::Threads(vec![
        serde_json::from_value(details).unwrap()
    ]));
    let first = u64::try_from(now_ms() - MessageId(0).at_ms()).unwrap() << 22;
    bots.hear(fake.at(first, OWNER, thread));
    let waiting = bots.next_ask(CHANNEL).unwrap().unwrap();
    assert!(waiting.live.is_none());
    bots.read_ask(CHANNEL, &waiting).await.unwrap().unwrap();
    for id in [first + 1, first + 2] {
        let newer = ask(id, /*thread*/ None, OWNER, Level::Work);
        bots.hear(fake.at(id, OWNER, CHANNEL));
        bots.read_ask(CHANNEL, &newer).await.unwrap().unwrap();
        assert!(bots.take_ask(CHANNEL, &newer, talk.as_str()).unwrap());
        bots.delivered(CHANNEL, &talk, &newer, "earlier reply");
        bots.turn_was(CHANNEL, super::super::TurnWas::Finished);
    }
    assert!(bots.take_exchanges(&chat).is_some());
    assert!(bots.take_ask(CHANNEL, &waiting, talk.as_str()).unwrap());
    bots.delivered(CHANNEL, &talk, &waiting, "late reply");
    let Some(Message::ModelContext(context)) = bots.take_exchanges(&chat) else {
        panic!("missing late reply")
    };
    assert!(context.contains("late reply") && !context.contains("earlier reply"));
}

// Covers: a conversation consuming another's cue, or cueing on its own request.
// Owner: linked bot conversations
#[tokio::test]
async fn each_conversation_learns_of_other_activity_once() {
    use super::super::test_support::OTHER;
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.add_channel(OTHER).await.unwrap();
    fake.read(&bots).await;
    let chat = SessionId::new();
    bots.set_chat(&chat).unwrap();
    let first = fake.later_message();
    for (place, expected) in [(CHANNEL, false), (OTHER, true)] {
        let talk = SessionId::new();
        bots.set_session(place, talk.as_str()).unwrap();
        bots.hear(fake.at(first + place.0, OWNER, place));
        let ask = bots.next_ask(place).unwrap().unwrap();
        bots.read_ask(place, &ask).await.unwrap().unwrap();
        assert!(bots.take_ask(place, &ask, talk.as_str()).unwrap());
        assert!(bots.channel_request(place, &chat, &ask).is_none());
        assert_eq!(bots.channel_request(place, &talk, &ask).is_some(), expected);
        bots.turn_was(place, super::super::TurnWas::Finished);
    }
    assert_eq!(
        bots.take_exchanges(&chat),
        Some(Message::model_context(CUE))
    );
    assert!(bots.take_exchanges(&chat).is_none());
}

// Covers: a revoked channel or thread leaving activity in another conversation.
// Owner: bot connection lifetime
#[tokio::test]
async fn losing_access_forgets_activity() {
    let thread = ChannelId(300);
    for event in [
        None,
        Some(Event::ServerChanged(ServerId(50))),
        Some(Event::ThreadGone(thread)),
    ] {
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let chat = SessionId::new();
        let talk = SessionId::new();
        bots.set_chat(&chat).unwrap();
        bots.set_session(CHANNEL, talk.as_str()).unwrap();
        let details = super::super::test_support::thread(300, 300, "");
        bots.hear(Event::Threads(vec![
            serde_json::from_value(details).unwrap()
        ]));
        bots.hear(fake.at(fake.later_message(), OWNER, thread));
        let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
        bots.read_ask(CHANNEL, &ask).await.unwrap().unwrap();
        assert!(bots.take_ask(CHANNEL, &ask, talk.as_str()).unwrap());
        assert!(bots.channel_request(CHANNEL, &talk, &ask).is_none());
        bots.turn_was(CHANNEL, super::super::TurnWas::Finished);
        if let Some(event) = event {
            bots.hear(event);
        } else {
            fake.remove(&bots, Part::Channel(CHANNEL)).await;
        }
        assert!(bots.take_exchanges(&chat).is_none());
    }
}

// Covers: a second app in the same channel answering a mention of the
// first, or quoting the first bot's reply to its own private chat.
// Owner: bot continuity
#[tokio::test]
async fn shared_channel_keeps_exchanges_with_the_addressed_bot() {
    let fake = Fake::start().await;
    let first = fake.in_channel().await;
    let registry = crate::app::bot::BotRegistry::new(first.clone());
    let second = registry
        .create(
            "Robin",
            rho_protocol::BotFace::default(),
            /*additional*/ true,
        )
        .unwrap();
    fake.another_in_channel(&second).await;
    let chats = [SessionId::new(), SessionId::new()];
    first.set_chat(&chats[0]).unwrap();
    second.set_chat(&chats[1]).unwrap();
    let talks = [SessionId::new(), SessionId::new()];
    second.set_session(CHANNEL, talks[1].as_str()).unwrap();
    let _ = fake.wrote(200, OWNER, CHANNEL, "ordinary conversation");
    fake.owner_exchange(&first, &talks[0]).await;
    first.turn_was(CHANNEL, super::super::TurnWas::Finished);
    fake.connect(&second);
    fake.read(&second).await;
    assert!(second.next_ask(CHANNEL).unwrap().is_none());
    assert!(second.take_exchanges(&chats[1]).is_none());

    use super::super::test_support::{BOT, ROBOT};
    let request = async |bot: &Bots, talk: &SessionId, account, id| {
        bot.hear(fake.wrote(id, OWNER, CHANNEL, &format!("<@{account}> look")));
        let ask = bot.next_ask(CHANNEL).unwrap().unwrap();
        bot.read_ask(CHANNEL, &ask).await.unwrap().unwrap();
        assert!(bot.take_ask(CHANNEL, &ask, talk.as_str()).unwrap());
        let cue = bot.channel_request(CHANNEL, talk, &ask);
        bot.turn_was(CHANNEL, super::super::TurnWas::Finished);
        cue
    };
    // Only Robin has private activity. Asking the first bot cannot use it.
    let id = fake.later_message();
    assert!(request(&first, &talks[0], BOT, id).await.is_none());
    let Some(Message::ModelContext(note)) = first.take_exchanges(&chats[0]) else {
        panic!("missing first bot's exchange")
    };
    assert!(note.contains("45 minutes"));
    assert!(first.take_exchanges(&chats[0]).is_none());
    let next = id + (1000 << 22);
    assert_eq!(
        request(&second, &talks[1], ROBOT, next).await,
        Some(Message::model_context(CUE))
    );
    assert_eq!(
        request(&first, &talks[0], BOT, next + 1).await,
        Some(Message::model_context(CUE))
    );
    assert!(request(&second, &talks[1], ROBOT, next + 2).await.is_none());
    assert_eq!(fake.said().len(), 1);
}

// Covers: a pending excerpt retaining the gateway message or its work grant.
// Owner: bot continuity
#[tokio::test]
async fn reading_a_live_question_keeps_only_its_identity() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_session(CHANNEL, "channel").unwrap();
    bots.hear(fake.at(fake.later_message(), OWNER, CHANNEL));
    let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
    assert!(ask.live.is_some());
    bots.read_ask(CHANNEL, &ask).await.unwrap().unwrap();
    let state = bots.state();
    let retained = &state.live.recent.exchanges[&ask.message].ask;
    assert_eq!(retained, &ask);
    assert!(retained.live.is_none());
}

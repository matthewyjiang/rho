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
    let id = u64::try_from(now - MessageId(0).at_ms()).unwrap() << 22;
    for (offset, author, bot, webhook) in [
        (0, OWNER, false, None),
        (1, JOHN, false, None),
        (2, OWNER, true, None),
        (3, OWNER, false, Some("123")),
        (4, OWNER, false, None),
    ] {
        let id = if offset == 0 { 201 } else { id + offset };
        let ask = ask(id, None, OWNER, Level::Work);
        let message = serde_json::from_value(json!({
            "id": ask.message, "type": 0, "webhook_id": webhook,
            "author": {"id": author, "username": "same", "bot": bot},
            "content": "🦀\n\u{0001}".repeat(200),
        }))
        .unwrap();
        bots.hear(fake.at(id, OWNER, CHANNEL));
        bots.read_question(CHANNEL, &ask, &message);
        assert!(bots.take_ask(CHANNEL, &ask, talk.as_str()).unwrap());
        assert!(bots.take_exchanges(&chat).is_none());
        bots.delivered(CHANNEL, &talk, &ask, "posted");
        if offset == 4 {
            for next in [id + 1, id + 2] {
                bots.hear(fake.at(next, OWNER, CHANNEL));
                bots.read_ask(
                    CHANNEL,
                    &super::super::test_support::ask(next, None, OWNER, Level::Work),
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
        fake.owner_exchange(&bots).await;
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

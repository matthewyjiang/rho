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
        assert!(bots.channel_request(CHANNEL, &talk, &ask).is_none());
        assert!(bots.private_request(&chat).is_none());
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
        let request = bots.private_request(&chat);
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
            .private_request(&SessionId::from_string("wrong").unwrap())
            .is_none());
        if let Some(event) = event {
            bots.hear(event);
        } else {
            fake.remove(&bots, Part::Channel(CHANNEL)).await;
            bots.add_channel(CHANNEL).await.unwrap();
            bots.set_session(CHANNEL, "channel").unwrap();
        }
        let received = std::thread::scope(|scope| {
            let first = scope.spawn(|| bots.private_request(&chat));
            let second = bots.private_request(&chat);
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
    let waiting = ask(first, Some(thread), OWNER, Level::Work);
    bots.hear(fake.at(first, OWNER, thread));
    bots.read_ask(CHANNEL, &waiting).await.unwrap().unwrap();
    for id in [first + 1, first + 2] {
        let newer = ask(id, /*thread*/ None, OWNER, Level::Work);
        bots.hear(fake.at(id, OWNER, CHANNEL));
        bots.read_ask(CHANNEL, &newer).await.unwrap().unwrap();
        assert!(bots.take_ask(CHANNEL, &newer, talk.as_str()).unwrap());
        bots.delivered(CHANNEL, &talk, &newer, "earlier reply");
        bots.turn_was(CHANNEL, super::super::TurnWas::Finished);
    }
    assert!(bots.private_request(&chat).is_some());
    assert!(bots.take_ask(CHANNEL, &waiting, talk.as_str()).unwrap());
    bots.delivered(CHANNEL, &talk, &waiting, "late reply");
    let Some(Message::ModelContext(context)) = bots.private_request(&chat) else {
        panic!("missing late reply")
    };
    assert!(context.contains("late reply") && !context.contains("earlier reply"));
}

// Covers: a queued @ taking newer activity, or a cue being spent by a
// different destination, a duplicate stream or a replacement session.
// Owner: linked bot conversations
#[tokio::test]
async fn linked_activity_is_independent_and_only_for_current_conversations() {
    use super::super::test_support::OTHER;
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.add_channel(OTHER).await.unwrap();
    fake.read(&bots).await;
    let chat = SessionId::from_string("private").unwrap();
    let a = SessionId::from_string("a").unwrap();
    let b = SessionId::from_string("b").unwrap();
    bots.set_chat(&chat).unwrap();
    bots.set_session(CHANNEL, a.as_str()).unwrap();
    let first = fake.later_message();
    let begin = async |place, id, talk: &SessionId| {
        bots.hear(fake.at(id, OWNER, place));
        let ask = bots.next_ask(place).unwrap().unwrap();
        bots.read_ask(place, &ask).await.unwrap().unwrap();
        assert!(bots.take_ask(place, &ask, talk.as_str()).unwrap());
        ask
    };
    let step = 1000 << 22;
    let thread = ChannelId(300);
    let details = super::super::test_support::thread(300, 300, "");
    bots.hear(Event::Threads(vec![
        serde_json::from_value(details).unwrap()
    ]));
    bots.hear(fake.at(first, OWNER, thread));
    let source = bots.next_ask(CHANNEL).unwrap().unwrap();
    bots.read_ask(CHANNEL, &source).await.unwrap().unwrap();
    assert!(bots.take_ask(CHANNEL, &source, a.as_str()).unwrap());
    assert!(bots.channel_request(CHANNEL, &a, &source).is_none());
    bots.turn_was(CHANNEL, super::super::TurnWas::Finished);
    // No chat request or delivered reply: this can only be channel to channel.
    bots.set_session(OTHER, b.as_str()).unwrap();
    let destination = begin(OTHER, first + step, &b).await;
    assert_eq!(
        bots.channel_request(OTHER, &b, &destination),
        Some(Message::model_context(CUE))
    );
    bots.turn_was(OTHER, super::super::TurnWas::Finished);
    let queued = begin(CHANNEL, first + 2 * step, &a).await;
    assert_eq!(
        bots.private_request(&chat),
        Some(Message::model_context(CUE))
    );
    bots.hear(Event::ThreadGone(thread));
    // The earlier activity in B still counts. The later chat request must wait.
    assert_eq!(
        bots.channel_request(CHANNEL, &a, &queued),
        Some(Message::model_context(CUE))
    );
    bots.turn_was(CHANNEL, super::super::TurnWas::Finished);

    let later = first + 3 * step;
    let ask = begin(CHANNEL, later, &a).await;
    assert!(bots.channel_request(CHANNEL, &b, &ask).is_none());
    let got = std::thread::scope(|scope| {
        let one = scope.spawn(|| bots.channel_request(CHANNEL, &a, &ask));
        let two = bots.channel_request(CHANNEL, &a, &ask);
        [one.join().unwrap(), two]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
    });
    assert_eq!(got, vec![Message::model_context(CUE)]);
    bots.turn_was(CHANNEL, super::super::TurnWas::Finished);
    let ask = begin(OTHER, later + step, &b).await;
    assert_eq!(
        bots.channel_request(OTHER, &b, &ask),
        Some(Message::model_context(CUE))
    );
    assert_eq!(
        bots.private_request(&chat),
        Some(Message::model_context(CUE))
    );
    assert!(bots.private_request(&chat).is_none());
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    bots.add_channel(CHANNEL).await.unwrap();
    fake.read(&bots).await;
    bots.set_session(CHANNEL, a.as_str()).unwrap();
    let ask = begin(CHANNEL, later + 2 * step, &a).await;
    assert!(bots.channel_request(CHANNEL, &a, &ask).is_none());
    bots.hear(Event::ServerChanged(ServerId(50)));
    assert!(bots.private_request(&chat).is_none());
}

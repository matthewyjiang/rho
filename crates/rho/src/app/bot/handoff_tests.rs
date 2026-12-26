use crate::app::bot::{
    approval_ask,
    session::tests::{call, obeying},
    test_support::{Fake, BOT, CHANNEL, JOHN, ROBOT},
    work::MOST_OPEN_APPROVALS,
    Asker, Refused, TurnWas,
};
use pretty_assertions::assert_eq;
use rho_protocol::{BotLevel, SessionId};
use serde_json::json;

// Covers: malformed targets, bots, history and stale decisions borrowing a human's work access.
// Owner: the real channel tool host and bot authorization record
#[tokio::test]
async fn only_live_work_mentions_can_propose_a_designated_lead_task() {
    let fake = Fake::start().await;
    let (bots, session, host) = obeying(&fake).await;
    let propose = || {
        call(
            &host,
            "start_work",
            json!({"target":"lead", "task":"check the shipment"}),
        )
    };
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    assert!(propose().await.is_err());
    let begin = |id, who| {
        bots.turn_was(CHANNEL, TurnWas::Finished);
        let event = fake.wrote(
            id,
            who,
            CHANNEL,
            &format!("<@!{BOT}> Ask our lead to check.\nAllow \\n \u{202e}"),
        );
        session.turn_began(Asker::At(fake.turn_on(&bots, event, "session")));
    };
    begin(202, JOHN);
    assert!(propose().await.is_err());
    let lead = SessionId::new("local");
    bots.set_lead(CHANNEL, Some(lead.clone())).unwrap();
    bots.set_level(CHANNEL, ROBOT, BotLevel::Work)
        .await
        .unwrap();
    begin(203, ROBOT);
    assert!(propose().await.is_err());
    begin(204, JOHN);
    let mut tools = crate::tools::sdk_registry::AppToolSet::disabled();
    tools.add_channel_tools(&session, 64 * 1024);
    let schema = tools
        .tools()
        .iter()
        .find(|tool| tool.spec().name == "start_work")
        .unwrap()
        .spec()
        .input_schema;
    assert_eq!(schema["properties"]["target"]["enum"], json!(["lead"]));
    assert_eq!(
        schema["oneOf"],
        json!([{"required":["folder"]},{"required":["target"]}])
    );
    for arguments in [
        json!({"task":"x"}),
        json!({"folder":"/code","target":"lead","task":"x"}),
        json!({"target":"another-id","task":"x"}),
        json!({"target":"lead","session":"other","task":"x"}),
        json!({"target":"lead","account":"1","task":"x"}),
    ] {
        assert!(call(&host, "start_work", arguments).await.is_err());
    }
    assert!(bots.open_approvals().is_empty());
    propose().await.unwrap();
    assert!(propose().await.is_err());
    assert!(bots.open_approvals().is_empty());
    bots.change_channel(CHANNEL, |channel| channel.answered(|_| true));
    bots.turn_was(CHANNEL, TurnWas::Finished);
    let (_, approval) = bots.open_approvals().remove(0);
    let reason = approval_ask(approval.clone(), "here").reason;
    assert!(
        reason.contains(r#""<@!2> Ask our lead to check.\nAllow \\n \u{202e}""#),
        "{reason}"
    );
    assert!(reason.ends_with(r#""check the shipment""#));

    fake.world().messages.get_mut(&CHANNEL).unwrap()[0]["content"] = json!("<@2> Different");
    fake.world().messages.get_mut(&CHANNEL).unwrap().clear();
    assert_eq!(bots.open_approvals().remove(0).1, approval);
    bots.set_lead(CHANNEL, Some(SessionId::new("other")))
        .unwrap();
    bots.set_lead(CHANNEL, Some(lead.clone())).unwrap();
    assert!(bots.open_approvals().is_empty());
    begin(205, JOHN);
    propose().await.unwrap();
    bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await.unwrap();
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    assert!(bots.open_approvals().is_empty());
    bots.turn_was(CHANNEL, TurnWas::Finished);
    fake.wrote(
        206,
        JOHN,
        CHANNEL,
        &format!("<@{BOT}> Ask the lead offline"),
    );
    fake.connect(&bots);
    fake.read(&bots).await;
    let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
    assert!(bots.take_ask(CHANNEL, &ask, "session").unwrap());
    session.turn_began(Asker::At(ask));
    assert!(propose().await.is_err());
    begin(207, JOHN);
    propose().await.unwrap();
    let reopened = fake.bots();
    assert!(reopened.open_approvals().is_empty());
    assert_eq!(reopened.lead(CHANNEL).unwrap(), Some(lead));
}

// Covers: a refused message to the lead that hides which requirement failed, so
// neither the bot nor its owner can tell what to fix.
// Owner: the channel's tool and the bot's record
#[tokio::test]
async fn a_refused_message_to_the_lead_says_what_is_missing() {
    let fake = Fake::start().await;
    let (bots, session, host) = obeying(&fake).await;
    let propose = || {
        call(
            &host,
            "start_work",
            json!({"target":"lead", "task":"check the shipment"}),
        )
    };
    let refused = |why: Refused| Err(format!("tool failed: Not asked for: {why}."));
    let begin = |id| {
        let ask = fake.turn_on(&bots, fake.at(id, JOHN, CHANNEL), "session");
        session.turn_began(Asker::At(ask.clone()));
        ask
    };
    let finish = |ask: &_| {
        bots.answered(CHANNEL, ask);
        bots.turn_was(CHANNEL, TurnWas::Finished);
    };
    assert_eq!(propose().await, refused(Refused::MayNotStart));
    bots.turn_was(CHANNEL, TurnWas::Finished);
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    let ask = begin(202);
    assert_eq!(propose().await, refused(Refused::NoLead));
    finish(&ask);
    bots.set_lead(CHANNEL, Some(SessionId::new("local")))
        .unwrap();
    for id in (203..).take(MOST_OPEN_APPROVALS) {
        let ask = begin(id);
        propose().await.unwrap();
        if id == 203 {
            assert_eq!(propose().await, refused(Refused::AlreadyRequested));
        }
        finish(&ask);
    }
    let ask = begin(301);
    assert_eq!(propose().await, refused(Refused::TooManyOpen));
    finish(&ask);
    // Written while the bot was away, so it is known from the history alone.
    fake.at(302, JOHN, CHANNEL);
    fake.connect(&bots);
    fake.read(&bots).await;
    let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
    assert!(bots.take_ask(CHANNEL, &ask, "session").unwrap());
    session.turn_began(Asker::At(ask));
    assert_eq!(propose().await, refused(Refused::NotDirect));
}

// Covers: an active and a waiting mention from one writer displacing each other's authority,
// revocation while queued, and an ambiguous delivery replayed after a restart.
// Owner: bot record and Discord outbox
#[tokio::test]
async fn each_mention_keeps_its_own_task_until_withdrawn_or_sent() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    bots.set_lead(CHANNEL, Some(SessionId::new("local")))
        .unwrap();
    fake.require_work_approval(&bots, /*required*/ false);
    let first = fake.turn_on(&bots, fake.at(201, JOHN, CHANNEL), "session");
    fake.asks(&bots, 202);
    let finish = |ask, task: &str| {
        assert!(!bots.propose(CHANNEL, ask, /*project*/ None, task).unwrap());
        bots.answered(CHANNEL, ask);
        bots.turn_was(CHANNEL, TurnWas::Finished);
    };
    finish(&first, "one");
    let next = bots.next_ask(CHANNEL).unwrap().unwrap();
    assert!(bots.take_ask(CHANNEL, &next, "session").unwrap());
    finish(&next, "two");
    let ready = bots.requests(/*waiting*/ false);
    assert_eq!(ready.len(), 2);
    let claim = bots
        .claim_request(&ready[0].0, /*waiting*/ false, bots.chat().unwrap())
        .unwrap();
    assert!(claim.queued().unwrap());
    fake.require_work_approval(&bots, /*required*/ true);
    fake.require_work_approval(&bots, /*required*/ false);
    assert!(claim.sending().is_err());
    assert!(bots.requests(/*waiting*/ false).is_empty());
    Box::pin(fake.propose(&bots, 203, "three")).await;
    let id = bots.requests(/*waiting*/ false).remove(0).0;
    let claim = bots
        .claim_request(&id, /*waiting*/ false, bots.chat().unwrap())
        .unwrap();
    assert!(claim.sending().unwrap().contains("three"));
    let reopened = fake.bots();
    reopened.no_turn_runs();
    fake.connect(&reopened);
    assert!(reopened.requests(/*waiting*/ false).is_empty());
    reopened.say_owed(CHANNEL).await.unwrap();
    assert!(fake
        .said()
        .iter()
        .any(|line| line == "Delivery could not be confirmed."));
}

// Covers: losing a gateway mention while the same message is fetched in history.
// Owner: Discord ingress and work admission
#[tokio::test]
async fn a_live_mention_survives_the_history_read_once() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    bots.set_lead(CHANNEL, Some(SessionId::new("lead")))
        .unwrap();
    fake.connect(&bots);
    let at = fake.wrote(201, JOHN, CHANNEL, &format!("<@{BOT}> check shipment 4513"));
    fake.world().messages.get_mut(&CHANNEL).unwrap()[0]["content"] = json!("edited away");
    let hearing = bots.clone();
    fake.world().meanwhile = Some(Box::new(move || hearing.hear(at)));
    fake.read(&bots).await;
    let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
    bots.set_session(CHANNEL, "session").unwrap();
    for delete in [false, true] {
        if delete {
            fake.world().messages.get_mut(&CHANNEL).unwrap().clear();
        }
        let turn = bots.read_ask(CHANNEL, &ask).await.unwrap().unwrap();
        assert!(
            turn.prompt.contains("check shipment 4513") && !turn.prompt.contains("edited away")
        );
    }
    assert!(bots.take_ask(CHANNEL, &ask, "session").unwrap());
    assert!(bots
        .propose(CHANNEL, &ask, /*project*/ None, "check")
        .unwrap());
    fake.require_work_approval(&bots, /*required*/ false);
    bots.answered(CHANNEL, &ask);
    bots.turn_was(CHANNEL, TurnWas::Finished);
    assert!(bots.next_ask(CHANNEL).unwrap().is_none());
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(fake.said(), ["Request withdrawn."]);
}

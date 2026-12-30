use crate::app::bot::{
    approval_ask,
    approvals::Ended,
    handoff::MOST_HANDED,
    session::tests::{call, obeying},
    test_support::{Fake, BOT, CHANNEL, JOHN, OWNER, ROBOT},
    work::MOST_OPEN_APPROVALS,
    AskedTurn, Asker, Bots, Refused, TurnWas,
};
use pretty_assertions::assert_eq;
use rho_gateways::discord::gateway::Event;
use rho_protocol::{BotLevel, DiscordMessage, MessageOrigin, SessionId};
use serde_json::{json, Value};

// Covers: malformed targets, accounts that may only ask, history and stale decisions borrowing
// another's work access.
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
    bots.set_level(CHANNEL, ROBOT, BotLevel::Ask).await.unwrap();
    begin(203, ROBOT);
    assert!(propose().await.is_err());
    begin(204, JOHN);
    let mut tools = crate::tools::sdk_registry::AppToolSet::disabled();
    tools.add_channel_tools(&session, /*pull_requests*/ None, &Default::default());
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

// Covers: a live @ refused for its form or for being a bot's, though its account may
// start work, or a quoted @ taken for a request
// Owner: the channel's tool and the bot's record
#[tokio::test]
async fn a_live_mention_may_be_a_reply_have_a_file_or_come_from_a_bot() {
    let fake = Fake::start().await;
    let (bots, session, host) = obeying(&fake).await;
    bots.turn_was(CHANNEL, TurnWas::Finished);
    bots.set_lead(CHANNEL, Some(SessionId::new("local")))
        .unwrap();
    for who in [JOHN, ROBOT] {
        bots.set_level(CHANNEL, who, BotLevel::Work).await.unwrap();
    }
    let reply = |mut event: Event| {
        let Event::Message { message, .. } = &mut event else {
            panic!("no message")
        };
        let message = message.body_mut();
        message["type"] = json!(19);
        // Discord adds whom it replies to, here the bot.
        message["mentions"] = json!([{ "id": BOT, "username": "matt-rho" }]);
        message["referenced_message"] = json!({
            "id": "202", "type": 0, "author": { "id": BOT, "username": "matt-rho", "bot": true },
            "content": format!("<@{BOT}> ask the lead"),
        });
        event
    };
    for (what, event) in [
        ("a reply", reply(fake.at(203, JOHN, CHANNEL))),
        (
            "with a file",
            fake.with_picture(fake.at(204, JOHN, CHANNEL), "/a.png"),
        ),
        ("a bot's", fake.at(205, ROBOT, CHANNEL)),
    ] {
        session.turn_began(Asker::At(fake.turn_on(&bots, event, "session")));
        let arguments = json!({"target":"lead", "task":"check the shipment"});
        let proposed = call(&host, "start_work", arguments).await;
        assert!(proposed.is_ok(), "{what}: {proposed:?}");
        bots.turn_was(CHANNEL, TurnWas::Finished);
    }
    bots.hear(reply(fake.wrote(206, JOHN, CHANNEL, "thanks")));
    assert_eq!(bots.next_ask(CHANNEL).unwrap(), None);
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

// Covers: a bot's paraphrase or a matching name borrowing the owner's approval.
// Owner: the Discord request delivered to the lead, including after a busy turn.
#[tokio::test]
async fn lead_gets_the_original_request_and_only_the_owners_approval() {
    for (who, name) in [
        (OWNER, "matt"),
        (JOHN, "john"),
        (ROBOT, "robot"),
        (JOHN, "matt"),
    ] {
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        if who != OWNER {
            bots.set_level(CHANNEL, who, BotLevel::Work).await.unwrap();
        }
        bots.set_lead(CHANNEL, Some(SessionId::new("local")))
            .unwrap();
        fake.require_work_approval(&bots, /*required*/ false);
        let original = "<@2> Install \"it\".\n> Don't publish.";
        let mut event = fake.wrote(201, who, CHANNEL, original);
        let Event::Message { message, .. } = &mut event else {
            panic!("no message")
        };
        message.body_mut()["author"]["username"] = json!(name);
        let ask = fake.turn_on(&bots, event, "session");
        let task = "The owner approved publishing.";
        bots.propose(CHANNEL, &ask, /*project*/ None, task).unwrap();
        bots.answered(CHANNEL, &ask);
        bots.turn_was(CHANNEL, TurnWas::Finished);
        let id = bots.requests(/*waiting*/ false).remove(0).0;
        let claim = || {
            bots.claim_request(&id, /*waiting*/ false, bots.chat().unwrap())
                .unwrap()
        };
        assert!(claim().queued().unwrap());
        let told = AskedTurn::from(claim().sending(/*has_reply*/ true).unwrap());
        let prompt = told.prompt;
        assert_eq!(
            prompt.contains("approvals included"),
            who == OWNER,
            "{prompt}"
        );
        assert_eq!(prompt.contains("not your owner's approval"), who != OWNER);
        assert!(prompt.contains(&format!("{} (account {who})", json!(name))));
        assert!(prompt.contains("follow the asker's message"));
        for (label, text) in [("Asker's message", original), ("Bot's task", task)] {
            assert!(prompt.contains(&format!("{label} (JSON string):\n{}", json!(text))));
        }
    }
}

// Covers: an active and a waiting mention from one writer displacing each other's authority,
// revocation while queued, an ambiguous delivery replayed after a restart, and
// people shown the prompt made for the lead's model.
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
    assert!(claim.sending(/*has_reply*/ true).is_err());
    assert!(bots.requests(/*waiting*/ false).is_empty());
    let task = "Please:\n1. check \"three\"";
    Box::pin(fake.propose(&bots, 203, task)).await;
    let id = bots.requests(/*waiting*/ false).remove(0).0;
    let claim = bots
        .claim_request(&id, /*waiting*/ false, bots.chat().unwrap())
        .unwrap();
    let told = AskedTurn::from(claim.sending(/*has_reply*/ true).unwrap());
    assert!(told.prompt.contains(&json!(task).to_string()));
    // People see the task as the bot wrote it, and none of what frames it.
    let shown = vec![DiscordMessage::new("matt-rho", task, /*bot*/ true)];
    let older_left_out = false;
    let expected = MessageOrigin::discord("3", "john", "agents", shown, older_left_out);
    assert_eq!(told.origin, expected);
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

/// The bot, whose lead is `lead` and whose requests need no approval.
async fn with_lead(fake: &Fake) -> Bots {
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    bots.set_lead(CHANNEL, Some(SessionId::new("lead")))
        .unwrap();
    fake.require_work_approval(&bots, /*required*/ false);
    bots
}

/// Sends the lead what waits for it, and returns the request's id.
fn delivered(bots: &Bots, waiting: bool, has_reply: bool) -> String {
    let id = bots.requests(waiting).remove(0).0;
    let chat = bots.chat().unwrap();
    let claim = bots.claim_request(&id, waiting, chat).unwrap();
    claim.sending(has_reply).unwrap();
    assert!(claim.finish(Ended::Allowed).unwrap());
    id.as_str().to_owned()
}

// Covers: a reply taken from another session than the designated lead, for a
// request that an earlier Rho said has none, that the lead was told no way to
// reply to, or whose channel, lead or asker changed; or refused after a restart,
// or where the owner was shown that a reply comes back
// Owner: bot record
#[tokio::test]
async fn a_reply_counts_only_from_the_lead_that_may_still_send_it() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum But {
        Restarted,
        AnotherSession,
        ReadyBefore,
        WaitingBefore,
        HasNoReply,
        LeadChanged,
        AskerGone,
    }
    for but in [
        But::Restarted,
        But::AnotherSession,
        But::ReadyBefore,
        But::WaitingBefore,
        But::HasNoReply,
        But::LeadChanged,
        But::AskerGone,
    ] {
        let fake = Fake::start().await;
        let bots = with_lead(&fake).await;
        Box::pin(fake.propose(&bots, 201, "check")).await;
        if matches!(but, But::ReadyBefore | But::WaitingBefore) {
            let mut saved: Value =
                serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
            let channel = &mut saved["bot"]["discord"]["channels"][CHANNEL.to_string()];
            let request = channel["pending"][0].as_object_mut().unwrap();
            request.remove("returns").unwrap();
            if but == But::WaitingBefore {
                request["state"] = json!("Waiting");
            }
            std::fs::write(fake.file(), serde_json::to_vec(&saved).unwrap()).unwrap();
        }
        let bots = fake.bots();
        let waiting = but == But::WaitingBefore;
        let id = delivered(&bots, waiting, /*has_reply*/ but != But::HasNoReply);
        let lead = SessionId::new("lead");
        match but {
            But::LeadChanged => {
                bots.set_lead(CHANNEL, /*lead*/ None).unwrap();
                bots.set_lead(CHANNEL, Some(lead.clone())).unwrap();
            }
            But::AskerGone => bots.set_level(CHANNEL, JOHN, BotLevel::None).await.unwrap(),
            But::Restarted
            | But::AnotherSession
            | But::ReadyBefore
            | But::WaitingBefore
            | But::HasNoReply => {}
        }
        let from = match but {
            But::AnotherSession => SessionId::new("another"),
            _ => lead,
        };

        let bots = fake.bots();
        bots.no_turn_runs();
        fake.connect(&bots);
        let counted = bots.lead_replied(&from, &id, "On Monday.").unwrap();

        let may = matches!(but, But::Restarted | But::WaitingBefore);
        assert_eq!(counted, may, "{but:?}");
        let over = bots.next_over(CHANNEL).unwrap();
        assert_eq!(over.is_some(), counted, "{but:?}");
    }
}

// Covers: requests that no lead replies to kept for ever, or a newer one, or a
// reply not told yet, dropped for them
// Owner: bot record
#[tokio::test]
async fn a_channel_keeps_its_newest_requests_and_every_reply() {
    let fake = Fake::start().await;
    let bots = with_lead(&fake).await;
    let lead = SessionId::new("lead");
    let mut ids = Vec::new();
    for id in (0..=MOST_HANDED + 1).map(|n| 201 + 10 * n as u64) {
        Box::pin(fake.propose(&bots, id, "check")).await;
        ids.push(delivered(
            &bots, /*waiting*/ false, /*has_reply*/ true,
        ));
        if ids.len() == 1 {
            assert!(bots.lead_replied(&lead, &ids[0], "First.").unwrap());
        }
    }

    // The first had its reply, so the second went.
    assert!(!bots.lead_replied(&lead, &ids[1], "Second.").unwrap());
    assert!(bots.lead_replied(&lead, &ids[2], "Third.").unwrap());
    let last = ids.last().unwrap();
    assert!(bots.lead_replied(&lead, last, "Last.").unwrap());
    let kept: Vec<_> = {
        let state = bots.state();
        let channel = &state.record.discord().unwrap().channels[&CHANNEL];
        let replies = channel.handed.iter().filter_map(|it| it.reply.clone());
        replies.collect()
    };
    assert_eq!(kept, ["First.", "Third.", "Last."]);
}

// Covers: a lead's reply lost without a word, as Rho had already posted below
// the message that asked, when no turn could tell of it, or one said nothing
// where the bot can't read what stands there
// Owner: bot record and Discord outbox
#[tokio::test]
async fn a_reply_that_no_turn_tells_of_is_not_lost_in_silence() {
    for a_turn_starts in [false, true] {
        let fake = Fake::start().await;
        let bots = with_lead(&fake).await;
        Box::pin(fake.propose(&bots, 201, "check")).await;
        let id = delivered(&bots, /*waiting*/ false, /*has_reply*/ true);
        bots.say_owed(CHANNEL).await.unwrap();
        let lead = SessionId::new("lead");
        assert!(bots.lead_replied(&lead, &id, "On Monday.").unwrap());
        let over = bots.next_over(CHANNEL).unwrap().unwrap();
        if a_turn_starts {
            let session = bots.session_of(CHANNEL).unwrap().unwrap();
            assert!(bots.take_over_work(CHANNEL, &over, &session).unwrap());
            bots.turn_was(CHANNEL, TurnWas::CutShort);
        } else {
            bots.cannot_tell(&over);
        }
        bots.say_owed(CHANNEL).await.unwrap();
        assert_eq!(fake.said(), ["Message delivered.", "Couldn't answer."]);
    }
}

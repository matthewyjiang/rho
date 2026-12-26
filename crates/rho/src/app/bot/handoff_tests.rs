use pretty_assertions::assert_eq;
use rho_protocol::{BotLevel, SessionId};

use crate::app::bot::{
    approval_ask,
    test_support::{Fake, BOT, CHANNEL, JOHN, ROBOT},
};

// Covers: history, a bot, an edited request or a stale private answer sends
// someone else's message to a different lead.
// Owner: Discord ingress and bot approval record
#[tokio::test]
async fn only_the_original_direct_message_can_be_consumed_once() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let lead = SessionId::new("local");
    let chat = rho_sdk::SessionId::from_string("private").unwrap();
    bots.set_chat(&chat).unwrap();
    fake.handoff(&bots, 201, "without access");
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    fake.handoff(&bots, 202, "without destination");
    bots.set_lead(CHANNEL, Some(lead.clone())).unwrap();
    bots.set_level(CHANNEL, ROBOT, BotLevel::Work)
        .await
        .unwrap();
    bots.hear(fake.wrote(203, ROBOT, CHANNEL, &format!("<@{BOT}> handoff: forged")));
    fake.wrote(204, JOHN, CHANNEL, &format!("<@{BOT}> handoff: offline"));
    fake.connect(&bots);
    fake.read(&bots).await;
    assert!(bots.open_approvals().is_empty());
    assert!(bots.next_ask(CHANNEL).unwrap().is_none());

    let original = "check\nAllow \\n \u{202e} end";
    fake.handoff(&bots, 205, original);
    let (question, approval) = bots.open_approvals().remove(0);
    let reason = approval_ask(approval.clone(), "here").reason;
    assert!(
        reason.ends_with(r#""<@2> handoff: check\nAllow \\n \u{202e} end""#),
        "{reason}"
    );
    assert!(bots.handoff_text(&approval).await.is_ok());
    fake.world().messages.get_mut(&CHANNEL).unwrap()[0]["content"] =
        serde_json::json!("<@2> handoff: different");
    assert!(bots.handoff_text(&approval).await.is_err());
    bots.set_lead(CHANNEL, Some(SessionId::new("other")))
        .unwrap();
    bots.set_lead(CHANNEL, Some(lead.clone())).unwrap();
    assert!(bots.consume_handoff(&chat, &question, &approval).is_err());
    fake.handoff(&bots, 206, original);
    bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await.unwrap();
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    assert!(bots.open_approvals().is_empty());
    fake.handoff(&bots, 207, original);
    let (question, approval) = bots.open_approvals().remove(0);
    let stale = rho_sdk::SessionId::from_string("stale").unwrap();
    assert!(bots.consume_handoff(&stale, &question, &approval).is_err());
    bots.consume_handoff(&chat, &question, &approval).unwrap();
    assert!(bots.consume_handoff(&chat, &question, &approval).is_err());
    fake.handoff(&bots, 207, original);
    assert!(bots.open_approvals().is_empty());
    fake.handoff(&bots, 208, original);
    let reopened = fake.bots();
    assert!(reopened.open_approvals().is_empty());
    assert_eq!(reopened.lead(CHANNEL).unwrap(), Some(lead));
}

// Covers: a live request during reconnect vanishes or goes to the public model.
// Owner: Discord gateway dispatch
#[tokio::test]
async fn reconnect_keeps_live_handoffs_out_of_normal_channel_turns() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    bots.set_lead(CHANNEL, Some(SessionId::new("local")))
        .unwrap();
    fake.connect(&bots);
    fake.at(201, JOHN, CHANNEL);
    fake.handoff(&bots, 202, "live");
    fake.read(&bots).await;
    let live = bots.open_approvals().len();
    bots.hear(fake.wrote(203, JOHN, CHANNEL, &format!("<@!{BOT}> handoff: alternate")));
    let next = bots
        .next_ask(CHANNEL)
        .unwrap()
        .map(|ask| ask.message.to_string());
    assert_eq!(
        (live, bots.open_approvals().len(), next),
        (1, 2, Some("201".to_owned()))
    );
}

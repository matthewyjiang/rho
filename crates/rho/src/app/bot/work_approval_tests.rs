use pretty_assertions::assert_eq;
use rho_protocol::{BotChannel, BotChannelWorkApprovalParams, BotFace, BotLevel, BotWorkApproval};
use serde_json::{json, Value};

use super::super::{
    test_support::{Fake, CHANNEL, JOHN, OTHER},
    BotRegistry, Bots, ChannelId, Part, Refused,
};

fn shown(bot: &Bots, id: ChannelId) -> BotChannel {
    let discord = bot.shown().bot.unwrap().discord.unwrap();
    discord
        .channels
        .into_iter()
        .find(|channel| channel.id == id.to_string())
        .unwrap()
}

fn approval(bot: &Bots) -> BotWorkApproval {
    shown(bot, CHANNEL).work_approval.unwrap()
}

// Covers: existing channels losing approval on upgrade, or accepting an incomplete write.
// Owner: bot settings compatibility
#[tokio::test]
async fn work_approval_defaults_to_required_and_round_trips() {
    let fake = Fake::start().await;
    drop(fake.in_channel().await);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
    saved["bot"]["discord"]["channels"][CHANNEL.to_string()]
        .as_object_mut()
        .unwrap()
        .remove("work_approval");
    std::fs::write(fake.file(), serde_json::to_vec(&saved).unwrap()).unwrap();
    let bot = fake.bots();
    let initial = approval(&bot);
    assert!(initial.required);
    let mut legacy = serde_json::to_value(shown(&bot, CHANNEL)).unwrap();
    legacy.as_object_mut().unwrap().remove("work_approval");
    assert!(serde_json::from_value::<BotChannel>(legacy)
        .unwrap()
        .work_approval
        .is_none());
    let update = json!({"bot_id":bot.id().to_string(), "channel":CHANNEL.to_string(), "revision":initial.revision, "required":false});
    for key in ["bot_id", "channel", "revision", "required"] {
        let mut incomplete = update.clone();
        incomplete.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<BotChannelWorkApprovalParams>(incomplete).is_err());
    }
    let params: BotChannelWorkApprovalParams = serde_json::from_value(update).unwrap();
    bot.set_work_approval(CHANNEL, &params.revision, params.required)
        .unwrap();
    let changed = approval(&bot);
    assert!(!changed.required);
    bot.read_app(&bot.api().await.unwrap()).await.unwrap();
    assert_eq!(approval(&bot), changed);
    assert_eq!(approval(&fake.bots()), changed);
}

// Covers: a stale owner window changing a new link, another owner or a later preference.
// Owner: bot channel lifecycle
#[tokio::test]
async fn work_approval_rejects_stale_revisions() {
    let fake = Fake::start().await;
    let bot = fake.in_channel().await;
    let set = |previous: &BotWorkApproval, required| {
        bot.set_work_approval(CHANNEL, &previous.revision, required)
    };
    let initial = approval(&bot);
    assert!(initial.required);
    set(&initial, /*required*/ false).unwrap();
    let off = approval(&bot);
    set(&off, /*required*/ true).unwrap();
    assert_eq!(
        set(&initial, /*required*/ false),
        Err(Refused::WorkApprovalChanged)
    );
    set(&approval(&bot), /*required*/ false).unwrap();
    assert_eq!(
        set(&off, /*required*/ true),
        Err(Refused::WorkApprovalChanged)
    );
    let previous = approval(&bot);
    fake.remove(&bot, Part::Channel(CHANNEL)).await;
    bot.add_channel(CHANNEL).await.unwrap();
    assert!(approval(&bot).required);
    assert_eq!(
        set(&previous, /*required*/ false),
        Err(Refused::WorkApprovalChanged)
    );
    set(&approval(&bot), /*required*/ false).unwrap();
    let transferred = approval(&bot);
    fake.world().app["owner"]["id"] = json!(JOHN);
    bot.read_app(&bot.api().await.unwrap()).await.unwrap();
    assert!(approval(&bot).required);
    assert_eq!(
        set(&transferred, /*required*/ false),
        Err(Refused::WorkApprovalChanged)
    );
}

// Covers: a shared Discord channel or a Work promotion changing another link's policy.
// Owner: bot settings scope
#[tokio::test]
async fn work_approval_is_independent_per_link_and_separate_from_levels() {
    let fake = Fake::start().await;
    let bot = fake.in_channel().await;
    bot.add_channel(OTHER).await.unwrap();
    let registry = BotRegistry::new(bot.clone());
    let sibling = registry
        .create("Sibling", BotFace::Cat, /*additional*/ true)
        .unwrap();
    fake.another_in_channel(&sibling).await;
    let initial = approval(&bot);
    bot.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    assert_eq!(approval(&bot), initial);
    let before = shown(&bot, CHANNEL);
    for (target, channel) in [(&sibling, CHANNEL), (&bot, OTHER)] {
        assert_eq!(
            target.set_work_approval(channel, &initial.revision, /*required*/ false),
            Err(Refused::WorkApprovalChanged)
        );
    }
    bot.set_work_approval(CHANNEL, &initial.revision, /*required*/ false)
        .unwrap();
    assert_eq!(shown(&bot, CHANNEL).accounts, before.accounts);
    assert!(approval(&sibling).required);
    assert!(shown(&bot, OTHER).work_approval.unwrap().required);
}

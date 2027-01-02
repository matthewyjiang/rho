//! What the owner sets for a channel: the approval of work requests and of
//! posts, and web access.

use pretty_assertions::assert_eq;
use rho_gateways::discord::ids::ChannelId;
use rho_protocol::{BotApprovalSetting, BotChannel, BotChannelApprovalParams, BotFace, BotLevel};
use serde_json::{json, Value};

use super::super::{
    test_support::{Fake, CHANNEL, JOHN, OTHER},
    BotRegistry, Bots, Part, Refused,
};

#[derive(Clone, Copy, Debug)]
enum Setting {
    Work,
    Posts,
}

use Setting::{Posts, Work};

/// Each setting with the other one, which must never change with it.
const SETTINGS: [(Setting, Setting); 2] = [(Work, Posts), (Posts, Work)];

impl Setting {
    fn field(self) -> &'static str {
        match self {
            Work => "work_approval",
            Posts => "post_approval",
        }
    }

    fn of(self, channel: &BotChannel) -> Option<BotApprovalSetting> {
        match self {
            Work => channel.work_approval.clone(),
            Posts => channel.post_approval.clone(),
        }
    }

    fn shown(self, bot: &Bots) -> BotApprovalSetting {
        self.of(&shown(bot, CHANNEL)).unwrap()
    }

    fn set(
        self,
        bot: &Bots,
        channel: ChannelId,
        seen: &BotApprovalSetting,
        required: bool,
    ) -> Result<(), Refused> {
        match self {
            Work => bot.set_work_approval(channel, &seen.revision, required),
            Posts => bot.set_post_approval(channel, &seen.revision, required),
        }
    }
}

fn shown(bot: &Bots, id: ChannelId) -> BotChannel {
    let discord = bot.shown().bot.unwrap().discord.unwrap();
    discord
        .channels
        .into_iter()
        .find(|channel| channel.id == id.to_string())
        .unwrap()
}

// Covers: a write that leaves out what it changes, or what the owner saw.
// Owner: bot settings compatibility
#[test]
fn an_incomplete_approval_change_is_refused() {
    let update = json!({"bot_id":"bot", "channel":"100", "revision":"seen", "required":false});
    serde_json::from_value::<BotChannelApprovalParams>(update.clone()).unwrap();
    for key in ["bot_id", "channel", "revision", "required"] {
        let mut incomplete = update.clone();
        incomplete.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<BotChannelApprovalParams>(incomplete).is_err());
    }
}

// Covers: existing channels losing approval on upgrade.
// Owner: bot settings compatibility
#[tokio::test]
async fn approval_defaults_to_required_and_round_trips() {
    for (setting, other) in SETTINGS {
        let fake = Fake::start().await;
        drop(fake.in_channel().await);
        let mut saved: Value =
            serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
        saved["bot"]["discord"]["channels"][CHANNEL.to_string()]
            .as_object_mut()
            .unwrap()
            .remove(setting.field())
            .unwrap();
        std::fs::write(fake.file(), serde_json::to_vec(&saved).unwrap()).unwrap();
        let bot = fake.bots();
        let initial = setting.shown(&bot);
        assert!(initial.required);
        let mut legacy = serde_json::to_value(shown(&bot, CHANNEL)).unwrap();
        legacy.as_object_mut().unwrap().remove(setting.field());
        let legacy = serde_json::from_value(legacy).unwrap();
        assert_eq!(setting.of(&legacy), None);
        let kept = other.shown(&bot);
        setting
            .set(&bot, CHANNEL, &initial, /*required*/ false)
            .unwrap();
        let changed = setting.shown(&bot);
        assert!(!changed.required);
        bot.read_app(&bot.api().await.unwrap()).await.unwrap();
        for bot in [&bot, &fake.bots()] {
            assert_eq!(setting.shown(bot), changed);
            assert_eq!(other.shown(bot), kept);
        }
    }
}

// Covers: a stale owner window changing a new link, another owner or a later preference.
// Owner: bot channel lifecycle
#[tokio::test]
async fn approval_rejects_stale_revisions() {
    for (setting, other) in SETTINGS {
        let fake = Fake::start().await;
        let bot = fake.in_channel().await;
        let set = |seen: &BotApprovalSetting, required| setting.set(&bot, CHANNEL, seen, required);
        let initial = setting.shown(&bot);
        assert_eq!(
            set(&other.shown(&bot), /*required*/ false),
            Err(Refused::ApprovalChanged)
        );
        set(&initial, /*required*/ false).unwrap();
        let off = setting.shown(&bot);
        set(&off, /*required*/ true).unwrap();
        assert_eq!(
            set(&initial, /*required*/ false),
            Err(Refused::ApprovalChanged)
        );
        set(&setting.shown(&bot), /*required*/ false).unwrap();
        assert_eq!(set(&off, /*required*/ true), Err(Refused::ApprovalChanged));
        let previous = setting.shown(&bot);
        fake.remove(&bot, Part::Channel(CHANNEL)).await;
        bot.add_channel(CHANNEL).await.unwrap();
        assert!(setting.shown(&bot).required);
        assert_eq!(
            set(&previous, /*required*/ false),
            Err(Refused::ApprovalChanged)
        );
        set(&setting.shown(&bot), /*required*/ false).unwrap();
        let transferred = setting.shown(&bot);
        fake.world().app["owner"]["id"] = json!(JOHN);
        bot.read_app(&bot.api().await.unwrap()).await.unwrap();
        assert!(setting.shown(&bot).required);
        assert_eq!(
            set(&transferred, /*required*/ false),
            Err(Refused::ApprovalChanged)
        );
    }
}

// Covers: a shared Discord channel or a Work promotion changing another link's policy.
// Owner: bot settings scope
#[tokio::test]
async fn approval_is_independent_per_link_and_separate_from_levels() {
    for (setting, _) in SETTINGS {
        let fake = Fake::start().await;
        let bot = fake.in_channel().await;
        bot.add_channel(OTHER).await.unwrap();
        let registry = BotRegistry::new(bot.clone());
        let sibling = registry
            .create(&rho_protocol::BotAddParams::new("Sibling", BotFace::Cat).additional())
            .unwrap();
        fake.another_in_channel(&sibling).await;
        let initial = setting.shown(&bot);
        bot.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
        assert_eq!(setting.shown(&bot), initial);
        let before = shown(&bot, CHANNEL);
        for (target, channel) in [(&sibling, CHANNEL), (&bot, OTHER)] {
            assert_eq!(
                setting.set(target, channel, &initial, /*required*/ false),
                Err(Refused::ApprovalChanged)
            );
        }
        setting
            .set(&bot, CHANNEL, &initial, /*required*/ false)
            .unwrap();
        assert_eq!(shown(&bot, CHANNEL).accounts, before.accounts);
        assert!(setting.shown(&sibling).required);
        assert!(setting.of(&shown(&bot, OTHER)).unwrap().required);
    }
}

// Covers: web access that outlives an upgrade's or a restart's record, or the
// link or the owner it was given for
// Owner: bot channel lifecycle
#[tokio::test]
async fn web_access_is_off_until_given_and_ends_with_its_link_or_owner() {
    let fake = Fake::start().await;
    drop(fake.in_channel().await);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
    let channel = &mut saved["bot"]["discord"]["channels"][CHANNEL.to_string()];
    channel
        .as_object_mut()
        .unwrap()
        .remove("web_access")
        .unwrap();
    std::fs::write(fake.file(), saved.to_string()).unwrap();
    let bot = fake.bots();
    let web = |bot: &Bots| shown(bot, CHANNEL).web_access.unwrap();
    assert!(!web(&bot));
    bot.set_web_access(CHANNEL, /*allowed*/ true).unwrap();
    bot.read_app(&bot.api().await.unwrap()).await.unwrap();
    assert!(web(&bot) && web(&fake.bots()));
    fake.remove(&bot, Part::Channel(CHANNEL)).await;
    bot.add_channel(CHANNEL).await.unwrap();
    assert!(!web(&bot));
    bot.set_web_access(CHANNEL, /*allowed*/ true).unwrap();
    fake.world().app["owner"]["id"] = json!(JOHN);
    bot.read_app(&bot.api().await.unwrap()).await.unwrap();
    assert!(!web(&bot));
}

// Covers: shell access that outlives an upgrade's record, or the link or the
// owner it was given for, or that a request from before any of that, or before
// it was taken away, still gives
// Owner: bot channel lifecycle
#[tokio::test]
async fn shell_access_is_off_until_given_and_ends_with_its_link_or_owner() {
    let fake = Fake::start().await;
    drop(fake.in_channel().await);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
    let channel = &mut saved["bot"]["discord"]["channels"][CHANNEL.to_string()];
    let channel = channel.as_object_mut().unwrap();
    channel.remove("shell_access").unwrap();
    std::fs::write(fake.file(), saved.to_string()).unwrap();
    let bot = fake.bots();
    let shell = |bot: &Bots| shown(bot, CHANNEL).shell_access.unwrap();
    let link = || bot.shell_link(CHANNEL).unwrap();
    let allow = |link: &_| bot.allow_shell_access(CHANNEL, link);
    assert!(!shell(&bot));
    // Two at once don't get in each other's way.
    let first = link();
    allow(&link()).unwrap();
    allow(&first).unwrap();
    bot.read_app(&bot.api().await.unwrap()).await.unwrap();
    assert!(shell(&bot) && shell(&fake.bots()));

    let changed = Err(Refused::ApprovalChanged);
    let before = link();
    bot.take_shell_access(CHANNEL).unwrap();
    assert_eq!(allow(&before), changed);
    assert!(!shell(&bot));
    let before = link();
    allow(&before).unwrap();
    fake.remove(&bot, Part::Channel(CHANNEL)).await;
    bot.add_channel(CHANNEL).await.unwrap();
    assert_eq!(allow(&before), changed);
    assert!(!shell(&bot));
    let before = link();
    allow(&before).unwrap();
    fake.world().app["owner"]["id"] = json!(JOHN);
    bot.read_app(&bot.api().await.unwrap()).await.unwrap();
    assert_eq!(allow(&before), changed);
    assert!(!shell(&bot));
}

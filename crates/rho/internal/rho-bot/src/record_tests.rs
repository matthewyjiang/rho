use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use uuid::Uuid;

use super::{
    Account, AccountId, ApplicationId, Ask, At, Bot, BotFace, BotPlace, Channel, ChannelId,
    Discord, Level, MessageId, Owner, Record, SavedTalk, Server, ServerId, Talk,
};

const CHANNEL: ChannelId = ChannelId(10);
const OWNER: AccountId = AccountId(1);
const JOHN: AccountId = AccountId(2);

fn bot() -> Discord {
    let server = Server {
        id: ServerId(5),
        name: "Lunar".to_owned(),
    };
    let channel = Channel::new("agents".to_owned(), server, MessageId(100));
    Discord {
        upload: None,
        application: ApplicationId(3),
        account: AccountId(4),
        owner: Owner {
            id: OWNER,
            name: "matt".to_owned(),
        },
        channels: BTreeMap::from([(CHANNEL, channel)]),
    }
}

fn set(bot: &mut Discord, account: AccountId, level: Level) {
    let account_now = Account {
        name: "john".to_owned(),
        bot: false,
        level,
    };
    let accounts = &mut bot.channels.get_mut(&CHANNEL).unwrap().accounts;
    match level {
        Level::None => accounts.remove(&account),
        Level::Ask | Level::Work => accounts.insert(account, account_now),
    };
}

fn ask(message: u64, thread: Option<ChannelId>, asker: AccountId, level: Level) -> Ask {
    Ask {
        live: None,
        message: MessageId(message),
        thread,
        asker,
        level,
    }
}

fn at(message: u64, thread: Option<ChannelId>, asker: AccountId) -> At {
    At {
        message: MessageId(message),
        thread,
        asker,
    }
}

// Covers: rights an asker did not have when he wrote, or no longer has when
// his turn comes
// Owner: pure unit
#[test]
fn an_ask_is_taken_with_the_lower_of_its_two_levels() {
    use Level::{Ask, None, Work};
    for (then, now, taken) in [
        (None, Work, Option::None),
        (Ask, None, Option::None),
        (Ask, Work, Some(Ask)),
        (Work, Ask, Some(Ask)),
        (Work, Work, Some(Work)),
    ] {
        let mut bot = bot();
        set(&mut bot, JOHN, then);
        let waits = bot.notice(
            CHANNEL,
            &at(101, /*thread*/ Option::None, JOHN),
            /*live*/ Option::None,
        );
        assert_eq!(waits, then > None);
        set(&mut bot, JOHN, now);
        let level = bot.next_ask(CHANNEL).map(|ask| ask.level);
        assert_eq!(level, taken, "{then:?} then, {now:?} now");
    }
}

// Covers: an asker who repeats himself growing the record or losing his
// place, and a thread's @ replacing the channel's
// Owner: pure unit
#[test]
fn each_asker_waits_once_in_each_place_where_he_first_asked() {
    let mut bot = bot();
    set(&mut bot, JOHN, Level::Ask);
    let thread = Some(ChannelId(11));
    bot.notice(CHANNEL, &at(101, /*thread*/ None, JOHN), /*live*/ None);
    bot.notice(
        CHANNEL,
        &at(102, /*thread*/ None, OWNER),
        /*live*/ None,
    );
    bot.notice(CHANNEL, &at(103, thread, JOHN), /*live*/ None);
    set(&mut bot, JOHN, Level::Work);
    bot.notice(CHANNEL, &at(104, /*thread*/ None, JOHN), /*live*/ None);
    bot.noticed(CHANNEL, MessageId(105));
    // A channel nobody added has no one's asks.
    assert!(!bot.notice(
        ChannelId(12),
        &at(106, /*thread*/ None, OWNER),
        /*live*/ None
    ));
    let channel = &bot.channels[&CHANNEL];
    assert_eq!(channel.noticed, MessageId(105));
    assert_eq!(
        channel.waiting,
        [
            ask(104, /*thread*/ None, JOHN, Level::Work),
            ask(102, /*thread*/ None, OWNER, Level::Work),
            ask(103, thread, JOHN, Level::Ask),
        ]
    );
}

// Covers: a subagent's session, which works in the folder of a talk, shown as
// that talk with its replies hidden
// Owner: pure unit
#[test]
fn only_its_own_session_is_a_talk() {
    let mut discord = bot();
    discord.channels.get_mut(&CHANNEL).unwrap().talk = Some(Talk {
        session: "channel".to_owned(),
        ..Default::default()
    });
    let mut pip = Bot::new("Pip".to_owned(), BotFace::default(), Uuid::new_v4(), || 0);
    pip.chat = Some("chat".to_owned());
    pip.discord = Some(discord);
    let record = Record {
        bot: Some(pip),
        removal: None,
    };
    let talk = |channel: Option<&str>| {
        let (bot, channel) = ("Pip".to_owned(), channel.map(str::to_owned));
        Some(SavedTalk { bot, channel })
    };
    for (place, own, shown) in [
        (BotPlace::Chat, "chat", talk(None)),
        (
            BotPlace::Channel(CHANNEL.0),
            "channel",
            talk(Some("agents")),
        ),
    ] {
        assert_eq!(record.talk(own, place), shown);
        assert_eq!(record.talk("subagent", place), None);
    }
}

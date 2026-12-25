use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use super::{
    Account, AccountId, ApplicationId, Ask, At, Channel, ChannelId, Discord, Level, MessageId,
    Owner, Server, ServerId,
};

const CHANNEL: ChannelId = ChannelId(10);
const OWNER: AccountId = AccountId(1);
const JOHN: AccountId = AccountId(2);

fn bot() -> Discord {
    let channel = Channel {
        name: "agents".to_owned(),
        server: Server {
            id: ServerId(5),
            name: "Lunar".to_owned(),
        },
        accounts: BTreeMap::new(),
        can_read: Default::default(),
        noticed: MessageId(100),
        waiting: Vec::new(),
    };
    Discord {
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
        _ => accounts.insert(account, account_now),
    };
}

fn ask(message: u64, thread: Option<ChannelId>, asker: AccountId, level: Level) -> Ask {
    Ask {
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
        let waits = bot.notice(CHANNEL, &at(101, Option::None, JOHN));
        assert_eq!(waits, then > None);
        set(&mut bot, JOHN, now);
        let level = bot.take_ask(CHANNEL).map(|ask| ask.level);
        assert_eq!(level, taken, "{then:?} then, {now:?} now");
        assert_eq!(bot.take_ask(CHANNEL), Option::None);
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
    bot.notice(CHANNEL, &at(101, None, JOHN));
    bot.notice(CHANNEL, &at(102, None, OWNER));
    bot.notice(CHANNEL, &at(103, thread, JOHN));
    set(&mut bot, JOHN, Level::Work);
    bot.notice(CHANNEL, &at(104, None, JOHN));
    bot.noticed(CHANNEL, MessageId(105));
    // A channel nobody added has no one's asks.
    assert!(!bot.notice(ChannelId(12), &at(106, None, OWNER)));
    let channel = &bot.channels[&CHANNEL];
    assert_eq!(channel.noticed, MessageId(105));
    assert_eq!(
        channel.waiting,
        [
            ask(104, None, JOHN, Level::Work),
            ask(102, None, OWNER, Level::Work),
            ask(103, thread, JOHN, Level::Ask),
        ]
    );
}

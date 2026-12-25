use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use super::{
    super::{
        ids::{ApplicationId, ServerId},
        record::{Account, Owner, Server},
        service::At,
    },
    *,
};

const CHANNEL: ChannelId = ChannelId(10);
const OWNER: AccountId = AccountId(1);
const JOHN: AccountId = AccountId(2);
const OTHER_BOT: AccountId = AccountId(3);
const SESSION: &str = "session";
const NOW: u64 = 1_000_000;
const DAY: u64 = 24 * 60 * 60;

fn bot() -> Discord {
    let server = Server {
        id: ServerId(5),
        name: "Lunar".to_owned(),
    };
    let mut channel = Channel::new("agents".to_owned(), server, MessageId(100));
    for (id, bot) in [(JOHN, false), (OTHER_BOT, true)] {
        let account = Account {
            name: "someone".to_owned(),
            bot,
            level: Level::Ask,
        };
        channel.accounts.insert(id, account);
    }
    channel.talk = Some(Talk {
        session: SESSION.to_owned(),
        read: BTreeMap::new(),
        renew: false,
    });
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

/// `asker` @s the bot, whose turn finishes with an answer. Returns whether
/// there was a turn.
fn turn(bot: &mut Discord, message: u64, asker: AccountId, now: u64) -> bool {
    let at = At {
        message: MessageId(message),
        thread: None,
        asker,
    };
    assert!(bot.notice(CHANNEL, &at));
    let Some(ask) = bot.next_ask(CHANNEL, now) else {
        return false;
    };
    assert!(bot.take_ask(CHANNEL, &ask, SESSION, now));
    let channel = bot.channels.get_mut(&CHANNEL).unwrap();
    channel.answered(|answered| *answered == ask);
    channel.turn_was(CHANNEL, TurnWas::Finished);
    true
}

fn said(bot: &Discord) -> Vec<(u64, Sentence)> {
    let say = |say: &Say| (say.ask.message.0, say.what);
    bot.channels[&CHANNEL].to_say.iter().map(say).collect()
}

// Covers: two bots that keep each other busy for ever, and Rho adding to
// their talk each time
// Owner: pure unit
#[test]
fn bots_get_five_turns_until_a_person_writes_and_hear_so_once() {
    let mut bot = bot();
    // Not in a row in time, and at any level.
    let started = (101..108).map(|id| turn(&mut bot, id, OTHER_BOT, NOW + id * DAY));
    let started: Vec<_> = started.collect();
    assert_eq!(started, [true, true, true, true, true, false, false]);
    assert_eq!(said(&bot), [(106, Sentence::BotTurns)]);
    // A person's turn is one all the same.
    assert!(turn(&mut bot, 108, JOHN, NOW));
    assert!(!turn(&mut bot, 109, OTHER_BOT, NOW));
    assert!(bot.person_wrote(CHANNEL));
    assert!(turn(&mut bot, 110, OTHER_BOT, NOW));
}

// Covers: a channel that costs without end, or whose owner is kept out of it
// Owner: pure unit
#[test]
fn a_channel_has_fifty_turns_a_day_and_its_owner_any() {
    let mut bot = bot();
    for id in 0..60 {
        assert!(turn(&mut bot, 101 + id, OWNER, NOW));
    }
    for id in 0..50 {
        assert!(turn(&mut bot, 201 + id, JOHN, NOW + id));
    }
    assert!(!turn(&mut bot, 301, JOHN, NOW + 60));
    assert!(!turn(&mut bot, 302, JOHN, NOW + 61));
    let until = NOW + DAY;
    let another_day = true;
    let told = (301, Sentence::Day { until, another_day });
    assert_eq!(said(&bot), [told]);
    assert!(turn(&mut bot, 303, OWNER, NOW + 62));
    assert!(turn(&mut bot, 304, JOHN, until));
}

// Covers: an @ lost or answered twice when its asker, his level or the
// session changed while the turn was prepared
// Owner: pure unit
#[test]
fn an_ask_is_taken_only_as_it_was_looked_at() {
    let changes: [fn(&mut Discord); 4] = [
        |bot| {
            let later = At {
                message: MessageId(102),
                thread: None,
                asker: JOHN,
            };
            bot.notice(CHANNEL, &later);
        },
        |bot| drop(channel(bot).accounts.remove(&JOHN)),
        |bot| channel(bot).renew(),
        |bot| channel(bot).talk = None,
    ];
    for change in changes {
        let mut bot = bot();
        let at = At {
            message: MessageId(101),
            thread: None,
            asker: JOHN,
        };
        bot.notice(CHANNEL, &at);
        let ask = bot.next_ask(CHANNEL, NOW).unwrap();
        change(&mut bot);
        let before = bot.clone();
        assert!(!bot.take_ask(CHANNEL, &ask, SESSION, NOW));
        assert_eq!(bot, before);
    }
}

fn channel(bot: &mut Discord) -> &mut Channel {
    bot.channels.get_mut(&CHANNEL).unwrap()
}

use rho_gateways::discord::ids::{ApplicationId, ServerId};
use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use super::{
    super::{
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
        ..Default::default()
    });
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

/// `asker` @s the bot, whose turn finishes with an answer. Returns whether
/// there was a turn.
fn turn(bot: &mut Discord, message: u64, asker: AccountId) -> bool {
    let at = At {
        message: MessageId(message),
        thread: None,
        asker,
    };
    assert!(bot.notice(CHANNEL, &at, /*live*/ None));
    let Some(ask) = bot.next_ask(CHANNEL) else {
        return false;
    };
    assert!(bot.take_ask(CHANNEL, &ask, SESSION));
    let channel = bot.channels.get_mut(&CHANNEL).unwrap();
    channel.answered(|answered| *answered == ask);
    channel.turn_was(CHANNEL, TurnWas::Finished, /*modes*/ None);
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
    let started = (101..108).map(|id| turn(&mut bot, id, OTHER_BOT));
    let started: Vec<_> = started.collect();
    assert_eq!(started, [true, true, true, true, true, false, false]);
    assert_eq!(said(&bot), [(106, Sentence::BotTurns)]);
    // A person's turn is one all the same.
    assert!(turn(&mut bot, 108, JOHN));
    assert!(!turn(&mut bot, 109, OTHER_BOT));
    assert!(bot.person_wrote(CHANNEL));
    assert!(turn(&mut bot, 110, OTHER_BOT));
}

// Covers: an @ lost or answered twice when its asker, his level or the
// session changed while the turn was prepared
// Owner: pure unit
#[test]
fn an_ask_is_taken_only_as_it_was_looked_at() {
    let changes: [fn(&mut Discord); 3] = [
        |bot| {
            let later = At {
                message: MessageId(102),
                thread: None,
                asker: JOHN,
            };
            bot.notice(CHANNEL, &later, /*live*/ None);
        },
        |bot| drop(channel(bot).accounts.remove(&JOHN)),
        |bot| channel(bot).end_talk(),
    ];
    for change in changes {
        let mut bot = bot();
        let at = At {
            message: MessageId(101),
            thread: None,
            asker: JOHN,
        };
        bot.notice(CHANNEL, &at, /*live*/ None);
        let ask = bot.next_ask(CHANNEL).unwrap();
        change(&mut bot);
        let before = bot.clone();
        assert!(!bot.take_ask(CHANNEL, &ask, SESSION));
        assert_eq!(bot, before);
    }
}

fn channel(bot: &mut Discord) -> &mut Channel {
    bot.channels.get_mut(&CHANNEL).unwrap()
}

// Covers: a sentence Rho posts that is not told from what the bot's session
// sent, and so never shows in the channel's talk
// Owner: bot record (pure)
#[test]
fn every_sentence_of_rhos_is_known_as_one() {
    // The error names every variant, also one that `ALL` lacks.
    let error = serde_json::from_str::<Sentence>("\"\"").unwrap_err();
    let error = error.to_string();
    let (_, names) = error.split_once("expected one of ").unwrap();
    let names: Vec<_> = names.split('`').skip(1).step_by(2).collect();
    assert_eq!(names.len(), Sentence::ALL.len());
    for name in names {
        let sentence: Sentence = serde_json::from_value(name.into()).unwrap();
        assert!(Sentence::is_one(&sentence.to_string()), "{name}");
    }
}

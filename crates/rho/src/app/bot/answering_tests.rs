use pretty_assertions::assert_eq;
use rho_protocol::BotLevel;
use rho_sdk::model::Message;

use super::super::{
    removal::Part,
    test_support::{has_bot, Fake, CHANNEL, JOHN, OTHER, ROBOT},
};

use super::*;
use crate::session::{Session, SessionMark, SessionSummary};

const SESSION: &str = "session";

// Covers: a sentence of Rho's said again, lost to a rate limit, or one said
// below an answer, when Rho was killed between a post and saving it
// Owner: runtime contract
#[tokio::test]
async fn what_was_posted_before_a_kill_is_not_said_again() {
    for posted in [false, true] {
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let ask = fake.turn_on(&bots, fake.at(201, JOHN, CHANNEL), SESSION);
        if posted {
            let place = Place {
                channel: CHANNEL,
                reply_to: Some(ask.message),
            };
            let answer = Post::new("It works.", Vec::new(), "1".to_owned());
            bots.api()
                .await
                .unwrap()
                .post(place, &answer)
                .await
                .unwrap();
        }
        // The next daemon, and one more that finds it unsaved again.
        let before = std::fs::read(fake.file()).unwrap();
        for _ in 0..2 {
            std::fs::write(fake.file(), &before).unwrap();
            let bots = fake.bots();
            bots.no_turn_runs();
            assert_eq!(bots.channels_to_answer(), [], "not connected");
            fake.connect(&bots);
            // Slowed down by what stands in front of Discord.
            fake.world().down = Some(429);
            assert!(bots.say_owed(CHANNEL).await.is_err());
            fake.world().down = None;
            assert_eq!(bots.channels_to_answer(), [CHANNEL]);
            bots.say_owed(CHANNEL).await.unwrap();
            assert_eq!(bots.channels_to_answer(), []);
        }
        let said = match posted {
            true => "It works.",
            false => "Couldn't answer.",
        };
        assert_eq!(fake.said(), [said]);
    }
}

// Covers: an account that lost its level answered, or told that it isn't
// Owner: runtime contract
#[tokio::test]
async fn a_level_taken_ends_the_debt() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let ask = fake.turn_on(&bots, fake.at(201, JOHN, CHANNEL), SESSION);
    let set = |level| bots.set_level(CHANNEL, JOHN, level);
    fake.asks(&bots, 202);
    set(BotLevel::Work).await.unwrap();
    assert!(bots.may_still_ask(CHANNEL, &ask));
    set(BotLevel::None).await.unwrap();
    assert!(!bots.may_still_ask(CHANNEL, &ask));
    // Nor is one that waited answered once he may ask again.
    assert_eq!(bots.next_ask(CHANNEL), Ok(None));
    bots.turn_was(CHANNEL, TurnWas::CutShort);
    assert_eq!(bots.channels_to_answer(), []);
}

// Covers: a session that goes on answering in a channel that was removed, or
// removed and added again
// Owner: runtime contract
#[tokio::test]
async fn a_channel_added_again_has_no_session() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_session(CHANNEL, SESSION).unwrap();
    let id = rho_sdk::SessionId::from_string(SESSION).unwrap();
    let session = bots.channel_session(CHANNEL, &id);
    assert!(session.is_current());
    assert!(!bots.channel_session(OTHER, &id).is_current());
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    assert!(!session.is_current());
    bots.add_channel(CHANNEL).await.unwrap();
    assert!(!session.is_current());
    assert_eq!(bots.session_of(CHANNEL), Ok(None));
}

// Covers: what people wrote kept where no one finds it to delete, in a
// session whose place another took, or whose channel, bot or record is gone;
// the one that answers listed among a person's own
// Owner: runtime contract
#[tokio::test]
async fn a_session_that_answers_no_more_is_listed_as_done() {
    if !has_bot() {
        return;
    }
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let folder = bots.folder(CHANNEL);
    std::fs::create_dir_all(&folder).unwrap();
    let root = folder.ancestors().nth(2).unwrap().join("sessions");
    for id in ["first", "second"] {
        let saved = Session::create_with_id_in_root_for_test(&root, &folder, id).unwrap();
        saved.append_message(&Message::user_text("hi")).unwrap();
    }
    let listed = || {
        let mut listed = Session::list_all_in_root(&root).unwrap();
        listed.sort_by(|one, other| one.id.cmp(&other.id));
        let done = |session: &SessionSummary| {
            let at = session.updated_at;
            session.mark == Some(SessionMark::Done { at })
        };
        assert!(listed.iter().all(done), "{listed:?}");
        let ids = listed.into_iter().map(|session| session.id);
        ids.collect::<Vec<_>>()
    };

    bots.set_session(CHANNEL, "first").unwrap();
    bots.set_session(CHANNEL, "second").unwrap();
    assert_eq!(listed(), ["first"], "replaced");
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    assert_eq!(listed(), ["first", "second"], "channel removed");
    bots.add_channel(CHANNEL).await.unwrap();
    bots.set_session(CHANNEL, "second").unwrap();
    let restarted = fake.bots();
    assert_eq!(listed(), ["first"], "restarted");
    fake.remove(&restarted, Part::Whole).await;
    assert_eq!(listed(), ["first", "second"], "bot removed");
    std::fs::write(fake.file(), "{").unwrap();
    assert_eq!(listed(), ["first", "second"], "record unreadable");
    std::fs::remove_file(fake.file()).unwrap();
    assert_eq!(listed(), ["first", "second"], "record gone");
}

// Covers: an account that keeps its place before others by asking again
// Owner: bot record
#[tokio::test]
async fn the_first_message_that_waits_is_answered_first() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let level = BotLevel::Ask;
    bots.set_level(CHANNEL, ROBOT, level).await.unwrap();
    for (id, who) in [(201, JOHN), (202, ROBOT), (203, JOHN)] {
        bots.hear(fake.at(id, who, CHANNEL));
    }
    let next = bots.next_ask(CHANNEL).unwrap().unwrap();
    assert_eq!(next.asker, ROBOT);
}

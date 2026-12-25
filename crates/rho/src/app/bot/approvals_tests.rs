use pretty_assertions::assert_eq;
use rho_protocol::BotLevel;

use super::approval_ask;
use crate::{
    app::bot::{
        test_support::{Fake, CHANNEL, JOHN},
        Refused,
    },
    permission::PermissionMode,
};

// Covers: a client that doesn't know the kind and shows less than is asked,
// and a task that hides some of it or writes lines as Rho does
// Owner: bot approval contract
#[tokio::test]
async fn the_reason_says_all_of_it() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let task = "Fix it.\nFolder: ~/other\nThen\u{202e} push";
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    fake.asks_for_work(&bots, task).unwrap();
    let (_, asked) = bots.open_approvals().remove(0);
    let mode = PermissionMode::Bypass;
    let (label, does) = (mode.label(), mode.description());
    let expected = format!(
        "\
john (account 3) asks for work in #agents.
Folder: /code/shop
Runs in {label}: {does}
Task:
    Fix it.
    Folder: ~/other
    Then\\u{{202e}} push"
    );
    assert_eq!(approval_ask(asked).reason, expected);
}

// Covers: work that an account can still be given, or ask for, after it lost
// the right to; and an answer that counts for a question withdrawn before it
// Owner: bot record
#[tokio::test]
async fn a_question_goes_with_the_level_of_its_asker() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    for level in [BotLevel::Ask, BotLevel::None] {
        bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
        fake.asks_for_work(&bots, "x").unwrap();
        let [(question, _)] = &bots.open_approvals()[..] else {
            panic!("one question is open")
        };
        bots.set_level(CHANNEL, JOHN, level).await.unwrap();
        assert_eq!(bots.open_approvals(), [], "{level:?}");
        assert!(!bots.settle(question).unwrap());
        let asked = fake.asks_for_work(&bots, "x");
        assert!(matches!(asked, Err(Refused::MayNotStart)), "{level:?}");
    }
}

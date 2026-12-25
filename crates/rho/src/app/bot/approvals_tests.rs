use pretty_assertions::assert_eq;
use rho_protocol::BotLevel;

use super::{approval_ask, ended_line, Ended};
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
    fake.asks_for_work(&bots, task);
    let (_, asked) = bots.open_approvals().remove(0);
    let mode = PermissionMode::Bypass;
    let (label, does) = (mode.label(), mode.description());
    let expected = format!(
        "\
john (account 3) asks for work in #agents.
Folder: /code/shop on workstation
Runs in {label}: {does}
Task:
    Fix it.
    Folder: ~/other
    Then\\u{{202e}} push"
    );
    let line = ended_line(&asked, &Ended::Allowed, "workstation");
    assert_eq!(
        line,
        "john asked for work in /code/shop on workstation: approved"
    );
    assert_eq!(approval_ask(asked, "workstation").reason, expected);
}

// Covers: an answer that counts for a question withdrawn before it, or twice,
// and an asker who never hears that nothing comes of it
// Owner: bot record
#[tokio::test]
async fn a_question_ends_once() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let question = || bots.open_approvals().remove(0).0;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();

    fake.asks_for_work(&bots, "x");
    let withdrawn = question();
    let deciding = bots.decide(&withdrawn).unwrap();
    assert!(matches!(bots.decide(&withdrawn), Err(Refused::Deciding)));
    bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await.unwrap();
    assert_eq!(bots.open_approvals(), []);
    assert!(!deciding.started("work").unwrap());
    drop(deciding);
    assert!(matches!(bots.decide(&withdrawn), Err(Refused::NotAsked)));
    assert_eq!(bots.works(), [""; 0]);

    fake.asks_for_work(&bots, "x");
    // An answer that could not be carried out leaves it as it was.
    drop(bots.decide(&question()).unwrap());
    let deciding = question();
    assert!(bots.decide(&deciding).unwrap().refused().unwrap());
    assert!(matches!(bots.decide(&deciding), Err(Refused::NotAsked)));
    // Each kind of sentence once.
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(fake.said(), ["Not approved."]);
}

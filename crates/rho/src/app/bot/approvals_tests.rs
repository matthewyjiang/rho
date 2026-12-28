use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, BotLevel, BotWork, DaemonId, DaemonIdentity};

use super::{
    approval_ask, ended_line, place, said_there, AtAsk, Channel, Ended, Pending, QuestionId, State,
    Target, Work,
};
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
    let mode = PermissionMode::Supervised;
    let (label, does) = (mode.label(), mode.description());
    let expected = format!(
        "\
john (account 3) asks for work in #agents.
Folder: /code/shop on workstation
Channel 100. Original message (escaped): \"<@2> look\"
Runs in {label}: {does}
How it went is told in #agents.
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
    assert_eq!(fake.said(), ["Request withdrawn.", "Not approved."]);
}

// Covers: a yes to work on another machine than the person thinks, as both
// have one name
// Owner: bot approval contract
#[test]
fn a_linked_machine_of_the_same_name_says_that_it_is_linked() {
    let on = |machine: Option<&str>| {
        let work = BotWork::new("~/shop", "Fix it", wire::PermissionMode::Bypass);
        let id = DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap();
        let work = match machine {
            Some(name) => work.on_machine(DaemonIdentity::new(id, name)),
            None => work,
        };
        place(&work, "workstation")
    };
    assert_eq!(
        [None, Some("Workstation"), Some("laptop")].map(on),
        [
            "~/shop on workstation",
            "~/shop on Workstation (linked)",
            "~/shop on laptop"
        ]
    );
}

// Covers: a linked machine's reason that passes for this Rho's words, hides
// some of itself, or has no end
// Owner: pure unit
#[test]
fn a_reason_from_another_machine_is_said_to_be_its() {
    let id = DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap();
    let machine = DaemonIdentity::new(id, "workstation");
    let said = |reason: &str, here| said_there(&machine, reason, here);
    assert_eq!(
        [
            said("No room.\nFolder: ~/other\u{202e}\u{1b}[31m", "laptop"),
            said("No room.", "workstation"),
            said(" ", "laptop"),
        ],
        [
            "workstation: No room.\\nFolder: ~/other\\u{202e}\\u{1b}[31m",
            "workstation (linked): No room.",
            "workstation gave no reason.",
        ]
    );
    let long = said(&"é".repeat(5_000), "laptop");
    assert!(long.ends_with("é… (1000 of 5000 characters; the log has the rest)"));
}

impl Channel {
    pub(in crate::app::bot) fn fixture_request(
        &mut self,
        ask: AtAsk,
        work: Work,
        original: String,
    ) {
        self.pending.push(Pending {
            id: QuestionId::generate(),
            ask,
            author: "john".to_owned(),
            original,
            target: Target::Project(work),
            state: State::Waiting,
            returns: true,
        });
    }
}

// Covers: v3.35.0 losing an unanswered question or running it without a fresh source.
// Owner: the published Discord record and requester outbox
#[tokio::test]
async fn upgrade_expires_published_requests_once() {
    use serde_json::{json, Value};
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    fake.at(201, JOHN, CHANNEL);
    fake.at(202, JOHN, CHANNEL);
    let mut old: Value = serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("id");
    let channel = &mut old["bot"]["discord"]["channels"][CHANNEL.to_string()];
    for key in ["work_approval", "pending", "lead"] {
        channel.as_object_mut().unwrap().remove(key);
    }
    let at = |message: &str| json!({"message":message,"asker":"3","level":"work"});
    let approval = |id: &str| json!({"id":id,"ask":at("201"),"work":{"folder":"/code/shop","mode":"supervised","task":"fix it"}});
    channel["noticed"] = json!("202");
    channel["approvals"] = json!([
        approval("63605797-c84b-481e-a375-422f1d1b2840"),
        approval("24450d15-a955-4f90-a327-80a71b7e773a")
    ]);
    channel["answering"] = json!({"ask":at("202"),"session":"channel","owed":false,"wanted":[{"folder":"/code/shop","task":"fix it"}]});
    std::fs::write(fake.file(), serde_json::to_vec(&old).unwrap()).unwrap();
    for _ in 0..2 {
        let loaded = fake.bots();
        loaded.no_turn_runs();
        fake.connect(&loaded);
        assert!(
            loaded.open_approvals().is_empty()
                && loaded.requests(/*waiting*/ false).is_empty()
                && loaded.works().is_empty()
        );
        loaded.say_owed(CHANNEL).await.unwrap();
        assert_eq!(fake.said(), ["Request expired.", "Request expired."]);
    }
}

impl super::Bots {
    pub(crate) fn decide(&self, id: &QuestionId) -> Result<super::Deciding<'_>, Refused> {
        self.claim_request(id, /*waiting*/ true, self.chat()?)
    }
}

impl super::Deciding<'_> {
    pub(crate) fn refused(&self) -> Result<bool, Refused> {
        self.finish(Ended::Refused)
    }
}

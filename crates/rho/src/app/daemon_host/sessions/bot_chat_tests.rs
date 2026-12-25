use pretty_assertions::assert_eq;
use rho_sdk::UserInput;
use tempfile::TempDir;

use std::sync::Arc;

use super::*;
use crate::app::{
    bot::{test_support::Fake, Asker},
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            prompt_keys::KeyDigest,
            queue::{Message, Owner},
            start::{Entered, StartedTurn},
            suggestion::PersonTurn,
            test_sessions::{insert, opened_waking},
            turn::TurnInput,
            LoadedSession, OpenWith,
        },
    },
    prompt_content::Prompt,
    pull_requests::{unix_ms, ScriptedForge},
};
use crate::caller_context::CallerContext;

// Covers: a request paid for a next message suggested in the bot's chat,
// which shows none
// Owner: daemon suggestion
#[tokio::test]
async fn no_next_message_is_suggested_in_the_chat() {
    let mut suggested = Vec::new();
    for is_chat in [false, true] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let sessions =
            Sessions::with_bot(jobs, home.path(), ScriptedForge::new(), Some(bots.clone()));
        let session = opened_waking(&sessions, &root).await;
        bots.set_chat(&session.id).unwrap();
        let bot = bots.session_in(BotPlace::Chat, &session.id);
        let session = insert(
            &sessions,
            LoadedSession {
                bot: is_chat.then_some(bot),
                ..session
            },
        );
        let with = OpenWith::of_open(&session, CallerContext::ROOT);
        let by = Some(wire::PromptedBy::Person);
        let started = sessions.start_turn(&session, &mut session.turn(), &with, None, None, by);
        let Ok(Entered::Started(StartedTurn { id, .. })) = started else {
            panic!("the idle session starts a turn")
        };
        let input = TurnInput::Prompt {
            input: Prompt {
                person: UserInput::text("hi"),
                context: Default::default(),
            },
            message: Arc::new(Message {
                turn: id.clone(),
                earlier: Vec::new(),
                key: KeyDigest::random(),
                content: vec![wire::ContentBlock::Text { text: "hi".into() }],
                author: wire::PromptAuthor::Person,
                owner: Owner::Person,
                shell_of: None,
                triggered: false,
                written_by: None,
                grant: CallerContext::ROOT,
                timeout_ms: None,
                answers: true,
                unattended: false,
                kept: false,
                owed: false,
                sent_ms: unix_ms(),
                brought: None,
                claim: None,
            }),
            admitted: rho_sdk::provider::PersistentReasoningTurn::start(),
            user_key: None,
            asker: Asker::Owner,
        };
        suggested.push(PersonTurn::started(&session, &id, &input).is_some());
    }
    assert_eq!(suggested, [true, false]);
}

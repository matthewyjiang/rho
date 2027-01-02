use pretty_assertions::assert_eq;
use rho_protocol::methods::SessionSteerQueried;
use rho_sdk::{
    model::{ContentBlock, Message as ModelMessage, ModelIdentity, ModelRequest, ModelResponse},
    provider::{ModelProvider, ProviderFuture},
    ProviderError, ProviderErrorKind, Retryability, UserInput,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::Semaphore;

use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use super::*;
use crate::app::daemon_host::{
    jobs::{JobEvent, JobRegistry, JobState, JobStore, TurnEnd, TurnRecord},
    sessions::{
        prompt_keys::KeyDigest,
        queue::{tests::message, Message, Owner},
        reopen::parse_session,
        start::{Entered, StartedTurn},
        suggestion::PersonTurn,
        test_connection::connect_person,
        test_sessions::{insert, isolated_delete_home, opened, opened_waking, until, Load},
        turn::TurnInput,
        LoadedSession, OpenWith,
    },
};
use rho_bot::{test_support::Fake, Asker, BotSession, Part, REMINDER};
use rho_pull_requests::ScriptedForge;
use rho_sessions::app::{
    peer_sessions::{PeerTurnEnd, Receipt},
    prompt_content::Prompt,
    unix_ms,
};
use rho_sessions::{
    caller_context::CallerContext,
    session::{session_root_in, Session as StoredSession},
    tools::ui::SurfaceRequest,
};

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
        let sessions = Sessions::with_bot(jobs, home.path(), ScriptedForge::new(), bots.clone());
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
                steers: false,
                about: None,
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

// Covers: a chat nobody has written in looked for in every saved session at
// each opening, replaced once it was unloaded, listed or found though it is
// empty, left with an old name, or kept when its bot is removed
// Owner: daemon bot chat
#[tokio::test]
async fn an_unwritten_chat_is_saved_but_not_listed() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let config = r#"
        [model]
        provider = "fake"
        model = "m"
        auth = "none"
        [providers.custom.fake]
        base_url = "http://127.0.0.1:9/v1"
    "#;
    std::fs::write(home.join("config.toml"), config).unwrap();
    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::with_bot(jobs, &home, ScriptedForge::new(), bots.clone());
    // A session only a look through all of them adds to the index.
    let (root, other) = (session_root_in(&home), home.join("other"));
    std::fs::create_dir_all(&other).unwrap();
    let saved = StoredSession::create_in_root_with_agent(&other, &other, "a", "a").unwrap();
    let unknown = saved.id().to_owned();
    let folder = saved.path().ancestors().nth(2).unwrap().to_path_buf();
    // Windows moves no folder with an open file in it.
    drop(saved);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::rename(&folder, root.join(folder.file_name().unwrap())).unwrap();
    let looked_through_all = || -> bool {
        let index = rusqlite::Connection::open(root.join("index.sqlite3")).unwrap();
        let known = "select exists (select 1 from sessions where id = ?1)";
        index
            .query_row(known, [&unknown], |row| row.get(0))
            .unwrap()
    };
    let open = async || {
        let id = parse_session(&sessions.open_bot_chat(&bots).await.unwrap()).unwrap();
        sessions.loaded().get(&id).cloned().unwrap()
    };

    let made = Box::pin(sessions.bot_session(&bots, BotPlace::Chat, Presence::NobodyThere));
    let chat = made.await.unwrap();
    let saved_title = || StoredSession::title(&chat.workspace, chat.id.as_str()).unwrap();
    assert_eq!(saved_title(), bots.title_in(BotPlace::Chat).ok());
    assert!(Arc::ptr_eq(&chat, &open().await));
    for _ in 0..2 {
        sessions.sweep(Duration::ZERO).await;
    }
    assert!(!sessions.loaded().contains_key(&chat.id));
    assert_eq!(open().await.id, chat.id);
    bots.set(&rho_protocol::BotSetParams::new(
        bots.bot_id(),
        Some("Pop".into()),
        None,
    ))
    .unwrap();
    sessions.name_bot_chat(&bots).await;
    assert_eq!(saved_title().as_deref(), Some("Pop"));
    assert!(!looked_through_all());

    let listed = sessions.list(Default::default()).await.unwrap();
    assert_eq!(listed.sessions, []);
    assert!(looked_through_all());
    let query = wire::SessionSearchParams::new("Pop", None, None, None);
    assert_eq!(sessions.search(query).await.unwrap().total, 0);
    sessions.remove_of_bot(&bots, Part::Whole).await.unwrap();
    let saved = StoredSession::ids_on_disk(&home).unwrap();
    assert!(!saved.contains(chat.id.as_str()));
}

/// Writes the same text, which nobody is sent, to each request, the first
/// once it may, and nothing at all once it is reminded.
struct Silent {
    requests: AtomicUsize,
    may: Semaphore,
    /// Whether its requests fail.
    fails: AtomicBool,
    post_twice: AtomicBool,
}

impl ModelProvider for Silent {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("test", "test", "model")
    }

    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async move {
            self.requests.fetch_add(1, Ordering::SeqCst);
            // Open from then on.
            drop(self.may.acquire().await.unwrap());
            if self.fails.load(Ordering::SeqCst) {
                return Err(ProviderError::new(
                    ProviderErrorKind::Authentication,
                    "no",
                    Retryability::Permanent,
                ));
            }
            if let Some(ModelMessage::BoundaryInput(input)) = request.messages.last() {
                if format!("{input:?}").contains(&format!("{REMINDER:?}")) {
                    return Err(ProviderError::empty_response("nothing"));
                }
            }
            if self.post_twice.swap(false, Ordering::SeqCst) {
                let posts = ["first", "second"]
                    .into_iter()
                    .map(|text| {
                        ContentBlock::ToolCall(rho_sdk::model::ToolCall::new(
                            text.into(),
                            "message_channel".into(),
                            json!({"destination":"100", "text":text}),
                        ))
                    })
                    .collect();
                return Ok(ModelResponse::Assistant(posts));
            }
            let text = ContentBlock::Text("nothing new".to_owned());
            Ok(ModelResponse::Assistant(vec![text]))
        })
    }
}

/// What starts a turn of the chat.
#[derive(Clone, Copy, Debug)]
enum Starts {
    /// Another session's turn ended.
    Notice,
    /// The owner acted on a surface.
    OwnerActed,
    /// They did as the turn before ended, too late for it to read.
    OwnerActedAsTurnEnded,
    Prompt(fn() -> Owner),
}

/// What happens while its first request runs.
#[derive(Clone, Copy, Debug)]
enum Then {
    Nothing,
    AgentSteers,
    OwnerSteers,
    OwnerWithdraws,
    AnsweredThenOwnerSteers,
    OwnerActs,
}

/// Presses the button of a surface that the `ui` tool showed in `session`.
async fn act(sessions: &Sessions, session: &LoadedSession) {
    let request = SurfaceRequest {
        express: r#"root = Button(Text("Merge"), action=Event("merge", {branch: "fix"}))"#.into(),
        surface: Some("merge".into()),
    };
    let surfaces = session.background.surfaces().unwrap();
    surfaces.show("call", &request).unwrap();
    let action = json!({
        "version": "1.0",
        "action": {
            "name": "merge",
            "surfaceId": "merge",
            "sourceComponentId": "root",
            "timestamp": "2026-01-01T00:00:00Z",
            "context": {"branch": "fix"},
        },
    });
    let acted = sessions.surface_action(wire::SessionSurfaceActionParams {
        session: session_to_wire(session.id.clone()),
        surface: "merge".into(),
        action,
        data_model: None,
    });
    acted.await.unwrap();
}

/// A private chat whose model is [`Silent`].
struct Chatting {
    sessions: Arc<Sessions>,
    session: Arc<LoadedSession>,
    jobs: Arc<JobRegistry>,
    bot: BotSession,
    model: Arc<Silent>,
    /// The server and the folders, which go as this is dropped.
    _kept: (Fake, [TempDir; 2]),
}

impl Chatting {
    async fn on() -> Self {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let sessions = Sessions::with_bot(
            jobs.clone(),
            home.path(),
            ScriptedForge::new(),
            bots.clone(),
        );
        let model = Arc::new(Silent {
            requests: AtomicUsize::new(0),
            may: Semaphore::new(0),
            fails: AtomicBool::new(false),
            post_twice: AtomicBool::new(false),
        });
        let parent = None;
        let mut session = opened(&sessions, &root, Load::Waking, model.clone(), parent).await;
        bots.set_chat(&session.id).unwrap();
        let bot = bots.session_in(BotPlace::Chat, &session.id);
        {
            let mut engine = session.engine.lock().await;
            let runtime = engine.as_mut().unwrap().as_rho_mut().unwrap();
            runtime.enable_host_prompt_for_tests(root.path());
            runtime.answer_as_for_tests(bot.clone()).await;
            session.background.refresh(runtime);
        }
        session.bot = Some(bot.clone());
        let session = insert(&sessions, session);
        Self {
            sessions,
            session,
            jobs,
            bot,
            model,
            _kept: (fake, [root, home]),
        }
    }
}

/// Tells `session` that another session's turn ended, which starts a turn.
fn notify(session: &LoadedSession) {
    let inbox = session.peer_wake.links.inbox().unwrap();
    let child = inbox.expect_for_tests("child");
    child.tell_ended(None, PeerTurnEnd::Cancelled, Receipt::new(|| {}));
}

// Covers: a click that starts a turn let the bot react to an older message
// instead of answering the click.
// Owner: daemon bot chat
#[tokio::test]
async fn a_surface_action_needs_an_answer_but_cannot_be_reacted_to() {
    let chat = Chatting::on().await;
    let BotSession::Chat(owner) = &chat.bot else {
        panic!("expected private chat");
    };
    act(&chat.sessions, &chat.session).await;
    chat.sessions.watch_idle_results(&chat.session);
    let asked = || chat.model.requests.load(Ordering::SeqCst);
    until(|| asked() == 1, "no turn started").await;
    let reaction = owner.react("👍");
    chat.model.may.add_permits(1);
    until(
        || chat.session.turn().active.is_none(),
        "the turn didn't end",
    )
    .await;
    assert_eq!((reaction.is_err(), asked()), (true, 2));
}

// Covers: the bot told at each end of a turn its owner had no part in that it
// owes an answer, so that it writes to them all night; or not told so once the
// owner started, joined or acted before the turn; and its silence after that
// asked for again, or taken for a failure
// Owner: daemon bot chat
#[tokio::test]
async fn only_a_turn_the_owner_wrote_in_owes_an_answer() {
    use {Starts::*, Then::*};
    let owner: fn() -> Owner = || Owner::Person;
    let agent: fn() -> Owner = || Owner::Agent;
    // The requests made: one more for each steer or action, and one for a
    // reminder, which waits for what they did.
    for (starts, then, requests) in [
        (Notice, Nothing, 1),
        (Prompt(agent), Nothing, 1),
        (Notice, AgentSteers, 2),
        (Prompt(owner), Nothing, 2),
        (OwnerActed, Nothing, 3),
        (OwnerActedAsTurnEnded, Nothing, 2),
        (Notice, OwnerSteers, 3),
        (Notice, OwnerWithdraws, 1),
        (Prompt(owner), AnsweredThenOwnerSteers, 3),
        (Prompt(owner), OwnerActs, 3),
    ] {
        let Chatting {
            sessions,
            session,
            jobs,
            bot,
            model,
            _kept,
        } = Chatting::on().await;
        match starts {
            Notice => notify(&session),
            OwnerActed => {
                // The two posts after the click still leave the owner owed a reply.
                _kept
                    .0
                    .require_post_approval(bot.owner(), /*required*/ false);
                model.post_twice.store(true, Ordering::SeqCst);
                act(&sessions, &session).await;
            }
            OwnerActedAsTurnEnded => {
                let turn = TurnRecord::starting(/*key_digest*/ None);
                let started = jobs.start_turn(&session.job, turn, CallerContext::ROOT);
                assert!(started.is_ok());
                act(&sessions, &session).await;
                let ended = JobEvent::TurnEnded(TurnEnd::Completed);
                jobs.record(&session.job, ended).unwrap();
            }
            Prompt(by) => {
                session.queue_message(&message("hi", by())).unwrap();
                session.run_what_waits();
            }
        }
        sessions.watch_idle_results(&session);
        let asked = || model.requests.load(Ordering::SeqCst);
        until(|| asked() == 1, "no turn started").await;
        if let (AnsweredThenOwnerSteers, BotSession::Chat(chat)) = (then, &bot) {
            chat.say("Hello").unwrap();
        }
        let steer = wire::SessionSteerQuery::from(wire::SessionSteerParams {
            session: session_to_wire(session.id.clone()),
            text: "and this?".to_owned(),
        });
        match then {
            Nothing => {}
            OwnerActs => act(&sessions, &session).await,
            AgentSteers => drop(sessions.steer(steer).await.unwrap()),
            OwnerSteers | AnsweredThenOwnerSteers | OwnerWithdraws => {
                let person = connect_person(&sessions).await;
                let steered = person.request::<SessionSteerQueried>(&steer);
                let accepted = steered.await.unwrap();
                if matches!(then, OwnerWithdraws) {
                    let outcome = session.withdraw_steer(&accepted.id).await.unwrap();
                    assert_eq!(outcome, wire::UnsteerOutcome::Withdrawn);
                }
            }
        }
        model.may.add_permits(1);
        until(|| session.turn().active.is_none(), "the turn didn't end").await;
        if matches!(starts, OwnerActed) {
            assert_eq!(_kept.0.said(), ["first", "second"]);
        }
        assert_eq!(asked(), requests, "{starts:?}, {then:?}");
        let state = jobs.get(&session.job).unwrap().state;
        assert_eq!(
            state,
            JobState::Ended(TurnEnd::Completed),
            "{starts:?}, {then:?}"
        );
    }
}

// Covers: a turn that told the owner nothing marked as news to them, a message
// they have yet to see lost or told again as such a turn follows it, and a
// turn that failed kept from them
// Owner: daemon bot chat
#[tokio::test]
async fn a_silent_turn_leaves_the_unread_mark_as_it_was() {
    let chatting = Chatting::on().await;
    let (session, jobs) = (&chatting.session, &chatting.jobs);
    let BotSession::Chat(chat) = &chatting.bot else {
        unreachable!("the chat's place")
    };
    chatting.sessions.watch_idle_results(session);
    let asked = || chatting.model.requests.load(Ordering::SeqCst);
    let seen = || jobs.get(&session.job).unwrap().seen;
    let at_rest = || session.turn().active.is_none();

    notify(session);
    until(|| asked() == 1, "no turn started").await;
    chat.say("The build is done.").unwrap();
    chatting.model.may.add_permits(1);
    until(at_rest, "the turn didn't end").await;
    let told = seen();
    assert!(told.ended_unseen());

    notify(session);
    until(|| asked() == 2 && at_rest(), "no silent turn ran").await;
    assert_eq!(seen(), told);

    jobs.see(&session.id).unwrap();
    notify(session);
    until(|| asked() == 3 && at_rest(), "no silent turn ran").await;
    assert!(seen().turn_ended_at_ms.is_some() && !seen().ended_unseen());

    // One that a restart cuts short, and the one that goes on from it.
    for end in [TurnEnd::Interrupted, TurnEnd::Completed] {
        let turn = TurnRecord::starting(/*key_digest*/ None);
        let started = jobs.start_turn(&session.job, turn, CallerContext::ROOT);
        assert!(started.is_ok());
        jobs.told_nothing(&session.job);
        jobs.record(&session.job, JobEvent::TurnEnded(end)).unwrap();
    }
    assert!(!seen().ended_unseen());

    chatting.model.fails.store(true, Ordering::SeqCst);
    notify(session);
    until(|| asked() == 4 && at_rest(), "no turn failed").await;
    assert!(seen().ended_unseen());
}

// Covers: reacting to a message while the bot waits to post in Discord
// must not authorize the post or dismiss its confirmation.
// Owner: daemon bot chat
#[tokio::test]
async fn reacting_does_not_confirm_a_post() {
    let chat = Chatting::on().await;
    let session = &chat.session;
    chat.sessions.watch_idle_results(session);
    chat.model.post_twice.store(true, Ordering::SeqCst);
    chat.model.may.add_permits(1);
    let person = connect_person(&chat.sessions).await;
    let prompt = wire::SessionPromptQuery::from(wire::SessionPromptParams {
        author: wire::PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![wire::ContentBlock::Text { text: "yes".into() }],
        timeout_ms: None,
        environment: Default::default(),
        idempotency_key: None,
        grant: None,
    });
    person
        .request::<wire::methods::SessionPromptQueried>(&prompt)
        .await
        .unwrap();
    let waiting = || session.inputs.lock().unwrap().waiting();
    until(waiting, "no confirmation").await;
    let reaction = prompt.steering().about(wire::PromptAbout::reaction(
        wire::SearchLocation::ToolCall {
            id: wire::ToolCallId::new("posted"),
        },
        "Post it?",
        "👍",
    ));
    person
        .request::<wire::methods::SessionPromptQueried>(&reaction)
        .await
        .unwrap();
    assert!(waiting());
    assert!(chat._kept.0.said().is_empty());
}

// Covers: cancelling an accepted reply before it runs lost the quote and
// discarded slash-prefixed text as a command. Owner: private chat admission.
#[tokio::test]
async fn an_accepted_reply_keeps_its_quote_when_cancelled() {
    use rho_sessions::app::agent_binding::CapacityClass;
    use std::num::NonZeroUsize;
    let Some(_home) = isolated_delete_home() else {
        return;
    };
    let chat = Chatting::on().await;
    let budget = chat.sessions.subagents.concurrency();
    budget.set_total(Some(NonZeroUsize::MIN));
    let never = rho_sdk::CancellationToken::new();
    let _slot = budget.join(CapacityClass::Rho).acquire(&never).await;
    let query: rho_protocol::SessionPromptQuery = serde_json::from_value(json!({
        "session": chat.session.id.as_str(), "environment": {},
        "content": [{"type": "text", "text": "/compact"}],
        "about": {"author": "bot", "message": {"kind": "tool_call", "id": "post"}, "text": "Which command?", "act": {"kind":"reply"}}
    })).unwrap();
    let about = query.about.clone();
    let person = connect_person(&chat.sessions).await;
    person
        .request::<wire::methods::SessionPromptQueried>(&query)
        .await
        .unwrap();
    chat.session.cancel_turn();
    let mut engine = chat.session.engine.lock().await;
    let runtime = engine.as_mut().unwrap().as_rho_mut().unwrap();
    let history = runtime
        .saved_file()
        .unwrap()
        .active_display_history()
        .unwrap();
    assert_eq!(history.last().and_then(|row| row.about.clone()), about);
}

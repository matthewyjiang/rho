use pretty_assertions::assert_eq;
use rho_protocol::{BotLevel, SessionCapability};
use rho_protocol::{SessionNewParams, SessionNewQuery};
use rho_sdk::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse},
    provider::{ModelProvider, ScriptedProvider, ScriptedTurn},
    ProviderError, ProviderErrorKind, Retryability,
};
use tempfile::TempDir;

use super::{
    super::{
        bot::NO_HOOKS, engine::Engine, open::session_environment, queue::tests::message,
        reopen::FirstTurn,
    },
    *,
};
use crate::app::{
    bot::test_support::{has_bot, Fake, CHANNEL, JOHN},
    daemon_host::{
        jobs::{JobRegistry, JobState, JobStore},
        sessions::test_sessions::{
            insert, isolated_delete_home, load_on, shown, until, Load, TEST_BUDGET,
        },
    },
    pull_requests::ScriptedForge,
    session_runtime::HangUntilCancel,
};
use crate::session::Session as StoredSession;
use crate::{agent::BOT_AGENT_ID, caller_context::CallerContext, hooks::Watch};

/// A daemon whose bot is in the fake's channel, where a session on
/// `provider` answers.
struct Answers {
    sessions: Arc<Sessions>,
    session: Arc<LoadedSession>,
    bots: crate::app::bot::Bots,
    fake: Fake,
    _folder: TempDir,
}

impl Answers {
    async fn on(provider: Arc<dyn ModelProvider>) -> Self {
        let root = TempDir::new().unwrap();
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let home = fake.home();
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home).unwrap()));
        let sessions = Sessions::with_bot(jobs, home, ScriptedForge::new(), Some(bots.clone()));
        let session = load_on(&sessions, &root, Load::Waking, provider).await;
        bots.set_session(CHANNEL, session.id.as_str()).unwrap();
        Self {
            sessions,
            session,
            bots,
            fake,
            _folder: root,
        }
    }

    /// With the session knowing that it is the channel's, as one that was
    /// opened there does.
    async fn as_the_channels(self) -> Self {
        let id = self.session.id.clone();
        self.sessions.loaded().remove(&id);
        let session = Arc::into_inner(self.session).unwrap();
        {
            let mut engine = session.engine.lock().await;
            let runtime = engine.as_mut().and_then(Engine::as_rho_mut).unwrap();
            runtime.leave_prompt_out_for_tests();
        }
        let bot = Some(self.bots.session_in(CHANNEL.place(), &id));
        let session = insert(&self.sessions, LoadedSession { bot, ..session });
        Self { session, ..self }
    }

    /// Runs the daemon's loop until `done`.
    async fn until(&self, done: impl std::future::Future<Output = ()>) {
        answering(&self.sessions, &self.bots, done).await;
    }

    async fn until_said(&self, count: usize) {
        self.until(until(
            || self.fake.said().len() >= count,
            "nothing was said",
        ))
        .await;
    }
}

/// Has `sessions` answer the channels of `bots` until `done`.
async fn answering(
    sessions: &Arc<Sessions>,
    bots: &crate::app::bot::Bots,
    done: impl std::future::Future<Output = ()>,
) {
    tokio::select! {
        () = sessions.answer_channels(bots) => panic!("it stopped answering"),
        done = tokio::time::timeout(TEST_BUDGET, done) => done.expect("nothing came of it"),
    }
}

fn scripted(turns: impl IntoIterator<Item = ScriptedTurn>) -> Arc<ScriptedProvider> {
    let model = ModelIdentity::new("scripted", "test", "model");
    Arc::new(ScriptedProvider::new(model, turns))
}

fn text(said: &str) -> ScriptedTurn {
    let said = ContentBlock::Text(said.to_owned());
    ScriptedTurn::completed(ModelResponse::Assistant(vec![said]))
}

// Covers: an asker who hears nothing when the model posts nothing or fails,
// what it wrote or why it failed told to the channel, and an @ that came
// during a turn lost
// Owner: daemon bot loop
#[tokio::test]
async fn whoever_asks_hears_back_whatever_the_model_does() {
    let failed = ScriptedTurn::failed(ProviderError::new(
        ProviderErrorKind::Authentication,
        "no key in /home/matt",
        Retryability::Permanent,
    ));
    let answers = Answers::on(scripted([text("Only here."), failed])).await;
    for id in [201, 210] {
        answers.fake.asks(&answers.bots, id);
        answers.until_said(answers.fake.said().len() + 1).await;
    }
    assert_eq!(answers.fake.said(), ["No answer.", "Couldn't answer."]);
}

// Covers: a turn that goes on for an account that may not ask any more
// Owner: daemon bot loop
#[tokio::test]
async fn a_level_taken_stops_the_turn_and_says_nothing() {
    let answers = Answers::on(Arc::new(HangUntilCancel)).await;
    answers.fake.asks(&answers.bots, 201);
    let job = &answers.session.job;
    let state = || answers.sessions.jobs.get(job).unwrap().state;
    let taken = async {
        until(|| matches!(state(), JobState::Running), "no turn ran").await;
        let level = BotLevel::None;
        answers.bots.set_level(CHANNEL, JOHN, level).await.unwrap();
        until(|| matches!(state(), JobState::Ended(_)), "it went on").await;
    };
    answers.until(taken).await;
    assert_eq!(answers.bots.channels_to_answer(), []);
    assert_eq!(answers.fake.said(), [""; 0]);
}

// Covers: an @ and what its owner sent to the channel's session, both
// waiting, answered in the order they came, and at once
// Owner: daemon bot loop
#[tokio::test]
async fn an_ask_and_its_owners_message_are_answered_in_the_order_they_came() {
    const LONG_AGO: u64 = 201;
    const IN_2084: u64 = 1 << 63;
    // An @ written anew counts from then on.
    for (asks, owner_first) in [
        (&[LONG_AGO][..], false),
        (&[IN_2084][..], true),
        (&[LONG_AGO, IN_2084][..], true),
    ] {
        // One more for the reminder that the asker has no answer.
        let said = ["One.", "Two.", "Three."].map(text);
        let answers = Answers::on(scripted(said)).await;
        let answers = answers.as_the_channels().await;
        let session = &answers.session;
        let owners = message("owner's", Owner::Person);
        session.queue_message(&owners).unwrap();
        for ask in asks {
            answers.fake.asks(&answers.bots, *ask);
        }

        let both = || shown(session).len() == 2;
        answers.until(until(both, "one was not answered")).await;

        let first = shown(session).remove(0);
        assert_eq!(first == "owner's", owner_first, "{first}");
    }
}

/// A session of the agent `bot`, saved in `home` with a prompt, that works in
/// `folder`.
fn saved_in(home: &std::path::Path, folder: &std::path::Path) -> wire::SessionId {
    let root = crate::session::session_root_in(home);
    let saved = StoredSession::create_in_root_with_agent(&root, folder, BOT_AGENT_ID, "any");
    let saved = saved.unwrap();
    saved.append_message(&Message::user_text("hi")).unwrap();
    wire::SessionId::new(saved.id())
}

// Covers: what is said in another session, or by a program, getting into a
// channel's conversation, also by reopening its session, or that of one whose
// place another took
// Owner: daemon session control
#[tokio::test]
async fn only_the_owner_prompts_a_channels_session_in_rho() {
    let answers = Answers::on(Arc::new(HangUntilCancel)).await;
    let id = session_to_wire(answers.session.id.clone());
    let prompt = |from| {
        let mut prompt = wire::SessionPromptQuery::new(wire::SessionPromptParams {
            session: id.clone(),
            content: vec![wire::ContentBlock::Text { text: "hi".into() }],
            environment: Default::default(),
            author: wire::PromptAuthor::Person,
            grant: None,
            timeout_ms: None,
            idempotency_key: None,
        });
        prompt.from = from;
        prompt
    };
    let refused = async |what: &str| {
        for from in [None, Some(wire::SessionId::new("another"))] {
            let refused = answers.sessions.prompt(prompt(from)).await.err().unwrap();
            assert!(refused.message.contains("Only its owner"), "{what}");
        }
        let text = wire::SessionSteerParams {
            session: id.clone(),
            text: "hi".into(),
        };
        let steer = wire::SessionSteerQuery::new(text, Vec::new());
        let refused = answers.sessions.steer(steer).await.unwrap_err();
        assert!(refused.message.contains("Only its owner"), "{what}");
    };
    refused("open").await;
    answers.sessions.loaded().remove(&answers.session.id);
    refused("closed").await;
    answers.bots.set_session(CHANNEL, "another").unwrap();
    refused("replaced").await;
    assert!(answers.sessions.loaded().is_empty());
    let owner = answers
        .sessions
        .check_channel_sender(&id, PromptedBy::Person);
    assert!(owner.is_ok());
}

// Covers: a tool of an MCP server the config names in a channel's session, as
// it opens, reopens, or is told to reload its servers.
// Owner: daemon session opening
#[tokio::test]
async fn a_channels_session_never_has_an_mcp_tool() {
    if !has_bot() {
        return;
    }
    let Some(home) = isolated_delete_home() else {
        return;
    };
    std::fs::write(
        home.join("config.toml"),
        r#"
            web_search.mode = "off"
            [model]
            provider = "fake"
            model = "m"
            auth = "none"
            [providers.custom.fake]
            base_url = "http://127.0.0.1:9/v1"
            [mcp.servers.named]
            transport = "stdio"
            command = "no-such-server"
        "#,
    )
    .unwrap();
    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::with_bot(jobs, &home, ScriptedForge::new(), Some(bots.clone()));
    let tools = async |session: &LoadedSession| {
        let mut engine = session.engine.lock().await;
        let runtime = engine.as_mut().unwrap();
        let runtime = runtime.rho_for_mut(SessionCapability::McpReload).unwrap();
        runtime.tools().names()
    };
    let reload = async |session: &LoadedSession| {
        let id = session_to_wire(session.id.clone());
        let params = wire::SessionMcpReloadParams::new(id);
        sessions.reload_mcp(params).await.unwrap()
    };

    // An ordinary session does name the server, so the config is read.
    let work = home.join("work");
    std::fs::create_dir(&work).unwrap();
    let query = SessionNewQuery::from(SessionNewParams {
        cwd: work,
        environment: Default::default(),
        agent: None,
        setup: wire::SessionSetup::default(),
        parent: None,
        grant: None,
        worktree: false,
    });
    let ordinary = Box::pin(sessions.open_new_for(query, Opener::Client));
    let ordinary = parse_session(&ordinary.await.unwrap().session).unwrap();
    let ordinary = sessions.loaded().get(&ordinary).cloned().unwrap();
    assert!(tools(&ordinary).await.contains(&"mcp_reload".to_owned()));

    let own = [
        "glob",
        "grep",
        "message_channel",
        "react",
        "read_file",
        "sessions",
        "start_work",
        "str_replace",
        "write",
    ];
    for opened in ["new", "reopened"] {
        if opened == "reopened" {
            let saved = saved_in(&home, &bots.folder(CHANNEL));
            bots.set_session(CHANNEL, saved.as_str()).unwrap();
        }
        let named = bots.session_of(CHANNEL).unwrap();
        let session = sessions
            .bot_session(
                sessions.bot().unwrap(),
                CHANNEL.place(),
                Presence::NobodyThere,
            )
            .await
            .unwrap();
        assert!(named.is_none_or(|named| named == session.id.as_str()));
        assert_eq!(tools(&session).await, own, "{opened}");
        let answer = reload(&session).await;
        let refused = matches!(
            answer.outcome,
            wire::SessionMcpReloadOutcome::Refused { .. }
        );
        assert!(refused, "{opened}: {:?}", answer.outcome);
        assert_eq!(tools(&session).await, own, "{opened}, reloaded");
        sessions.loaded().remove(&session.id);
    }
}

// Covers: an @ answered while a hook that blocks tools may be missing, or
// the channel told which file and hook is wrong, which only the owner is, in
// Rho's log and as he opens the channel; or the bot's private chat refused
// Owner: daemon bot loop
#[test]
fn a_channel_is_not_told_what_is_wrong_with_a_hook() {
    if !has_bot() {
        return;
    }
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
    let hooks = home.join("hooks.toml");
    let wrong = "version = 1\n[[hook]]\nid = \"guard\"\non = \"before_tool_use\"\n";
    std::fs::write(&hooks, wrong).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let log = crate::logging::journal_lines(|| {
        runtime.block_on(async {
            let fake = Fake::start_in(home.clone()).await;
            let bots = fake.in_channel().await;
            let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
            let sessions =
                Sessions::with_bot(jobs, &home, ScriptedForge::new(), Some(bots.clone()));
            for (id, opens) in [(201, "new"), (210, "saved")] {
                if opens == "saved" {
                    let saved = saved_in(&home, &bots.folder(CHANNEL));
                    bots.set_session(CHANNEL, saved.as_str()).unwrap();
                }
                let said = fake.said().len();
                fake.asks(&bots, id);
                let told = until(|| fake.said().len() > said, "nothing was said");
                answering(&sessions, &bots, told).await;
                assert_eq!(fake.said()[said..], ["Couldn't answer."], "{opens}");
                assert!(sessions.loaded().is_empty(), "{opens}");
                let owner = sessions.open_bot_channel(CHANNEL).await.unwrap_err();
                assert!(owner.message.contains("hook 'guard'"), "{owner}");
            }
            // As when the owner attaches to it or prompts it: the next @ would
            // be answered in what that opens.
            let saved = wire::SessionId::new(bots.session_of(CHANNEL).unwrap().unwrap());
            let person =
                OpenWith::under(CallerContext::ROOT, &Default::default(), Default::default());
            let person = person.unwrap();
            let opened = sessions.session(&saved, &person, FirstTurn::Daemon).await;
            assert!(opened.err().unwrap().message.contains("hook 'guard'"));
            // His own chat opens, and shows him the warning.
            let chat = sessions.open_bot_chat().await.unwrap();
            let chat = parse_session(&chat).unwrap();
            let chat = sessions.loaded().get(&chat).cloned().unwrap();
            assert_eq!(chat.environment.watch().missing().len(), 1);
            std::fs::remove_file(&hooks).unwrap();
            sessions.open_bot_channel(CHANNEL).await.unwrap();
        })
    });
    let why = |line: &&str| line.contains("a channel's session") && line.contains("hook 'guard'");
    assert_eq!(log.lines().filter(why).count(), 2, "{log}");
}

// Covers: a session with all its tools in a channel's folder, or one of the
// bot's where a link in its place leads
// Owner: daemon session opening
#[tokio::test]
async fn only_the_bot_opens_a_channels_folder_and_no_other() {
    if !has_bot() {
        return;
    }
    let answers = Answers::on(Arc::new(HangUntilCancel)).await;
    let (folder, other) = (answers.bots.folder(CHANNEL), TempDir::new().unwrap());
    let chat = answers.bots.chat_folder();
    let may = |folder: &std::path::Path, opener| {
        let checked = answers.sessions.check_bot_folder(folder, &opener);
        checked.is_ok()
    };
    assert!(may(&folder, Opener::Bot(CHANNEL.place())) && may(other.path(), Opener::Client));
    assert!(may(&chat, Opener::Bot(BotPlace::Chat)) && !may(&chat, Opener::Client));
    assert!(!may(&folder, Opener::Client) && !may(other.path(), Opener::Bot(CHANNEL.place())));
    // One in it goes with the bot, and its session would stay.
    let home = crate::paths::canonicalize(answers.fake.home()).unwrap();
    assert!(!may(
        &home.join(crate::paths::BOT).join("project"),
        Opener::Client
    ));
}

// Covers: a channel's session, new or saved, that opens as any other, with
// all its tools, in a daemon whose bot is off, or marked as done there; or a
// folder of the person's own, named as the chat's, that opens nothing there
// Owner: daemon session opening
#[tokio::test]
async fn with_the_bot_off_nothing_opens_a_channels_folder() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let home = crate::paths::canonicalize(&home).unwrap();
    let folder = home.join(crate::paths::BOT).join(CHANNEL.to_string());
    std::fs::create_dir_all(&folder).unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::with_bot(jobs, &home, ScriptedForge::new(), /*bot*/ None);
    let new = sessions.check_bot_folder(&folder, &Opener::Client);
    assert!(new.is_err());
    let own = sessions.check_bot_folder(folder.parent().unwrap(), &Opener::Client);
    assert!(own.is_ok());

    let with = OpenWith {
        environment: session_environment(&Default::default()).unwrap(),
        setup: wire::SessionSetup::default(),
        hooks: NO_HOOKS,
        watch: Watch::new(Presence::NobodyThere),
        grant: CallerContext::ROOT,
    };
    let saved = saved_in(&home, &folder);
    let opened = sessions.session(&saved, &with, FirstTurn::Daemon).await;
    let refused = opened.err().unwrap().message;
    assert!(refused.contains("has no bot"), "{refused}");
    let listed = StoredSession::list_all_in_root(&home.join("sessions")).unwrap();
    let marks: Vec<_> = listed.into_iter().map(|session| session.mark).collect();
    assert_eq!(marks, [None]);
    assert!(sessions.loaded().is_empty());
}

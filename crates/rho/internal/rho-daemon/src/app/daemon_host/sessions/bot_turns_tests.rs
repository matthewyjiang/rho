use pretty_assertions::assert_eq;
use rho_protocol::{BotLevel, SessionCapability};
use rho_protocol::{SessionNewParams, SessionNewQuery};
use rho_sdk::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse},
    provider::{ModelProvider, ScriptedProvider, ScriptedTurn},
    ProviderError, ProviderErrorKind, Retryability, UserInput,
};
use tempfile::TempDir;

use super::{
    super::{engine::Engine, queue::tests::message, reopen::FirstTurn},
    *,
};
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobState, JobStore},
    sessions::test_sessions::{
        insert, isolated_delete_home, load_on, opened, prompts_shown, shown, until, Load,
        TEST_BUDGET,
    },
};
use rho_bot::{
    test_support::{Fake, CHANNEL, JOHN, OWNER},
    WorkStop,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::{agent::BOT_AGENT_ID, caller_context::CallerContext};
use rho_sessions::{app::session_runtime::HangUntilCancel, session::Session as StoredSession};

/// A daemon whose bot is in the fake's channel, where a session on
/// `provider` answers.
struct Answers {
    sessions: Arc<Sessions>,
    session: Arc<LoadedSession>,
    bots: rho_bot::Bots,
    fake: Fake,
    _folder: TempDir,
}

impl Answers {
    async fn on(provider: Arc<dyn ModelProvider>) -> Self {
        Self::reading(provider, ScriptedForge::new()).await
    }

    /// With pull requests read from `forge`.
    async fn reading(provider: Arc<dyn ModelProvider>, forge: Arc<ScriptedForge>) -> Self {
        let root = TempDir::new().unwrap();
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let home = fake.home();
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home).unwrap()));
        let sessions = Sessions::with_bot(jobs, home, forge, bots.clone());
        let session = open_bot(&sessions, &root, &bots, CHANNEL.into(), provider).await;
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
    async fn in_its_channel(self) -> Self {
        let id = self.session.id.clone();
        self.sessions.loaded().remove(&id);
        let session = Arc::into_inner(self.session).unwrap();
        {
            let mut engine = session.engine.lock().await;
            let runtime = engine.as_mut().and_then(Engine::as_rho_mut).unwrap();
            runtime.leave_prompt_out_for_tests();
        }
        let bot = Some(self.bots.session_in(CHANNEL.into(), &id));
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
    bots: &rho_bot::Bots,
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

async fn open_bot(
    sessions: &Arc<Sessions>,
    root: &TempDir,
    bots: &Bots,
    place: BotPlace,
    provider: Arc<dyn ModelProvider>,
) -> Arc<LoadedSession> {
    let mut loaded = opened(sessions, root, Load::Waking, provider, /*parent*/ None).await;
    bots.set_talks_in(place, &loaded.id).unwrap();
    loaded
        .engine
        .lock()
        .await
        .as_mut()
        .unwrap()
        .as_rho_mut()
        .unwrap()
        .enable_host_prompt_for_tests(root.path());
    loaded.bot = Some(bots.session_in(place, &loaded.id));
    insert(sessions, loaded)
}

// Covers: a queued chat turn taking the news meant for the owner's next direct
// prompt, news lost from the history or shown to people, or a channel hearing
// of the Rho chat on anyone else's @, or twice.
// Owner: daemon bot turn
#[tokio::test]
async fn news_of_other_conversations_comes_once_with_the_owners_message() {
    use super::super::held_context::UnsentContext;
    use rho_sessions::app::prompt_content::PromptContext;

    let provider = scripted([text("ok"), text("ok"), text("ok")]);
    let root = TempDir::new().unwrap();
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let home = fake.home();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home).unwrap()));
    let sessions = Sessions::with_bot(jobs, home, ScriptedForge::new(), bots.clone());
    let session = open_bot(&sessions, &root, &bots, BotPlace::Chat, provider.clone()).await;
    let channel = scripted(std::iter::repeat_with(|| text("draft")).take(5));
    open_bot(&sessions, &root, &bots, CHANNEL.into(), channel.clone()).await;
    for (said, who) in [JOHN, OWNER].into_iter().enumerate() {
        fake.asks_by(&bots, who, 201 + 2 * said as u64);
        let answered = until(|| fake.said().len() > said, "no fallback");
        answering(&sessions, &bots, answered).await;
    }
    let mut queued = message("queued", Owner::Person);
    let live = Arc::get_mut(&mut queued).unwrap();
    let with = OpenWith::of_open(&session, CallerContext::ROOT);
    live.answers = true;
    live.brought = Some(super::super::queue::Brought {
        environment: with.environment,
        hooks: with.hooks,
    });
    assert!(!live.has_nobody_there());
    let direct = live.asker(&session, /*limit*/ None);
    assert!(matches!(direct, Asker::Owner));
    let bytes = serde_json::to_vec(live).unwrap();
    let recovered: super::super::queue::Message = serde_json::from_slice(&bytes).unwrap();
    assert!(matches!(
        recovered.asker(&session, /*limit*/ None),
        Asker::Other
    ));
    session.queue_message(&queued).unwrap();
    session.run_what_waits();
    until(
        || !session.queue.holds_any() && session.turn().active.is_none(),
        "the queued chat turn did not finish",
    )
    .await;
    for (asker, question) in [
        (direct, "what about the second one?"),
        (Asker::Owner, "private-sentinel"),
    ] {
        // A queued follow-up was cancelled before its model request.
        drop(UnsentContext::take(
            &session,
            PromptContext::of("queued-only"),
        ));
        let with = OpenWith::of_open(&session, CallerContext::ROOT);
        let by = Some(PromptedBy::Person);
        let message = message(question, Owner::Person);
        let Ok(Entered::Started(turn)) = sessions.start_turn(
            &session,
            &mut session.turn(),
            &with,
            Some(&message),
            /*limit*/ None,
            by,
        ) else {
            panic!("expected idle chat")
        };
        let task = TurnTask {
            session: session.clone(),
            turn,
            stopping: sessions.stopping.clone(),
            pull_requests: sessions.pull_requests.at_turn_end(),
        };
        let input = Prompt {
            person: UserInput::text(question),
            context: Default::default(),
        };
        let end = task.spawn(input, message, asker).await.unwrap();
        assert_eq!(end, TurnEnd::Completed);
    }
    let requests = provider.recorded_requests();
    assert_eq!(requests.len(), 3);
    for request in &requests[1..] {
        assert!(!serde_json::to_string(&request.messages)
            .unwrap()
            .contains("queued-only"));
    }
    let count = |provider: &ScriptedProvider, line: &str| -> Vec<usize> {
        let sent = provider.recorded_requests().into_iter();
        let sent = sent.map(|request| serde_json::to_string(&request.messages).unwrap());
        sent.map(|sent| sent.matches(line).count()).collect()
    };
    // Its own posts, `No answer.` twice, are not among them. The line stays.
    assert_eq!(count(&provider, "[Rho] 2 new messages in"), [0, 1, 1]);
    // The person sees what they wrote alone.
    assert!(!shown(&session).concat().contains("[Rho]"));

    for (offset, who) in [JOHN, OWNER, OWNER].into_iter().enumerate() {
        fake.asks_by(&bots, who, 210 + 10 * offset as u64);
        answering(
            &sessions,
            &bots,
            until(|| fake.said().len() == offset + 3, "missing fallback"),
        )
        .await;
    }
    assert_eq!(count(&channel, "new in your Rho chat"), [0, 0, 0, 1, 1]);
    assert_eq!(count(&channel, "private-sentinel"), [0; 5]);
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

// Covers: a channel's session that can't tell why work it asked for stopped, or
// that reads what the work's session or its provider said of that; an answer
// lost; or any of it told to another bot in the same channel
// Owner: daemon bot loop
#[tokio::test]
async fn a_channel_hears_how_its_work_ended_and_no_more() {
    const PRIVATE: &str = "sentinel-key in /home/matt";
    // The end is shown in the private chat too, which opens for that.
    let Some(home) = isolated_delete_home() else {
        return;
    };
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    let failed = |kind| {
        let error = ProviderError::new(kind, PRIVATE, Retryability::Permanent);
        scripted([ScriptedTurn::failed(error)]) as Arc<dyn ModelProvider>
    };
    for (worker, end) in [
        (
            scripted([text("All green.")]) as Arc<dyn ModelProvider>,
            Ok("All green."),
        ),
        (
            failed(ProviderErrorKind::Authentication),
            Err(WorkStop::SignIn),
        ),
        (
            failed(ProviderErrorKind::RateLimit),
            Err(WorkStop::Provider),
        ),
        (Arc::new(HangUntilCancel), Err(WorkStop::Cancelled)),
    ] {
        let channel = scripted([text("noted")]);
        let answers = Answers::on(channel.clone()).await;
        let (sessions, bots) = (&answers.sessions, &answers.bots);
        let other = sessions
            .bots()
            .create(
                &rho_protocol::BotAddParams::new("Robin", wire::BotFace::default()).additional(),
            )
            .unwrap();
        answers.fake.another_in_channel(&other).await;
        let root = TempDir::new().unwrap();
        let worker = load_on(sessions, &root, Load::Saved, worker).await;
        let supervised = wire::SessionConfigureParams {
            session: session_to_wire(worker.id.clone()),
            change: wire::SessionChange::PermissionMode {
                mode: wire::PermissionMode::Supervised,
            },
        };
        sessions.configure(supervised).await.unwrap();
        let code = TempDir::new().unwrap();
        let shop = rho_other_agents::paths::canonicalize(code.path()).unwrap();
        rho_git::git::test_git::git(&shop, &["init", "--quiet"]);
        bots.set_can_read(CHANNEL, &shop, /*allowed*/ true).unwrap();
        bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
        answers.fake.asks_for_work_in(bots, &shop, "Fix the door");
        let (question, _) = bots.open_approvals().remove(0);
        let deciding = bots.decide(&question).unwrap();
        assert!(deciding.started(worker.id.as_str()).unwrap());

        let told = async {
            if end == Err(WorkStop::Cancelled) {
                until(|| prompts_shown(&worker) == 1, "the work never began").await;
                worker.cancel_turn();
            }
            until(
                || !channel.recorded_requests().is_empty(),
                "the channel's session heard nothing",
            )
            .await;
        };
        tokio::select! {
            () = sessions.follow_works(bots) => panic!("it stopped following"),
            () = answers.until(told) => {}
        }

        let read = serde_json::to_string(&channel.recorded_requests()[0].messages).unwrap();
        let expected = match end {
            Ok(answer) => answer,
            Err(stop) => stop.reason(),
        };
        assert!(read.contains(expected), "{end:?}: {read}");
        for private in ["sentinel-key", "/home/matt"] {
            assert!(!read.contains(private), "{end:?}: {read}");
        }
        assert!(!other.has_work_of(worker.id.as_str()));
        assert_eq!(other.channels_to_answer(), []);
    }
}

// Covers: news of a watched pull request that never gets from the poller to a
// turn in the channel, one that must post, or one that fails and says nothing
// Owner: daemon bot loop
#[tokio::test]
async fn news_of_a_pull_request_has_a_turn_that_may_post_nothing() {
    let failed = ScriptedTurn::failed(ProviderError::new(
        ProviderErrorKind::Authentication,
        "no key",
        Retryability::Permanent,
    ));
    let provider = scripted([text("not what they asked for"), failed]);
    let forge = ScriptedForge::new();
    let answers = Answers::reading(provider.clone(), Arc::clone(&forge)).await;
    let Answers { sessions, bots, .. } = &answers;
    let id = &answers.session.id;
    let folder = TempDir::new().unwrap();
    let project = rho_other_agents::paths::canonicalize(folder.path()).unwrap();
    let origin = "https://github.com/acme/shop";
    for args in [
        &["init", "--quiet"][..],
        &["remote", "add", "origin", origin],
    ] {
        rho_git::git::test_git::git(&project, args);
    }
    bots.set_can_read(CHANNEL, &project, /*allowed*/ true)
        .unwrap();
    answers.fake.asks(bots, 201);
    let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
    assert!(bots.take_ask(CHANNEL, &ask, id.as_str()).unwrap());
    let channel = answers.session.channel().unwrap().clone();
    forge.set_open("acme/shop#12", &["lint"], &[]);
    let now = unix_ms();
    let inbox = sessions.pull_requests.inbox(id, &project);
    let inbox = inbox.restricted_to(channel.projects().await);
    let watched = inbox.watch("#12", now).await.unwrap();
    channel.watch(&ask, watched.pr).unwrap();
    channel.turn_began(Asker::At(ask));
    channel.post("I will.", &[]).await.unwrap();
    bots.turn_was(CHANNEL, TurnWas::Finished);

    let service = sessions.pull_requests.service();
    let heard = async {
        forge.set_open("acme/shop#12", &[], &["lint"]);
        service.tick(now + 120_000).await;
        until(
            || provider.recorded_requests().len() == 1,
            "it heard nothing",
        )
        .await;
        forge.set_merged("acme/shop#12");
        service.tick(now + 240_000).await;
        until(|| answers.fake.said().len() > 1, "nothing was said").await;
    };
    tokio::select! {
        () = sessions.poll_pull_requests(Duration::ZERO) => panic!("it stopped polling"),
        () = answers.until(heard) => {}
    }
    let request = serde_json::to_string(&provider.recorded_requests()[0].messages).unwrap();
    assert!(
        request.contains("acme/shop#12") && request.contains("lint"),
        "{request}"
    );
    assert_eq!(answers.fake.said(), ["I will.", "Couldn't answer."]);
}

// Covers: an image that is read from Discord but never gets to the model
// Owner: daemon bot loop
#[tokio::test]
async fn an_image_with_an_ask_reaches_the_model() {
    let provider = scripted([text("ok")]);
    let answers = Answers::on(provider.clone()).await;
    answers.fake.asks_with_picture(&answers.bots, 201);
    answers.until_said(1).await;
    let requests = provider.recorded_requests();
    let Some(Message::User(blocks)) = requests[0]
        .messages
        .iter()
        .rfind(|message| matches!(message, Message::User(_)))
    else {
        panic!("no prompt")
    };
    assert!(matches!(
        blocks[..],
        [ContentBlock::Text(_), ContentBlock::Image(_)]
    ));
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
        let answers = answers.in_its_channel().await;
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
    let root = rho_sessions::session::session_root_in(home);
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
    let person =
        crate::app::daemon_host::sessions::test_connection::connect_person(&answers.sessions).await;
    let reaction = prompt(None).about(wire::PromptAbout::reaction(
        wire::SearchLocation::ToolCall {
            id: wire::ToolCallId::new("posted"),
        },
        "Everyone ready?",
        "👍",
    ));
    let result = person
        .request::<wire::methods::SessionPromptQueried>(&reaction)
        .await;
    assert_eq!(
        result.err().and_then(|error| error.error_code()),
        Some(wire::ErrorCode::InvalidParams)
    );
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
    let sessions = Sessions::with_bot(jobs, &home, ScriptedForge::new(), bots.clone());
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

    // The shell and those of the web are offered only where the owner allows them.
    let mut own = [
        rho_sessions::tools::channel_shell::TOOL_NAME,
        "codemode",
        "fetch_content",
        "get_search_content",
        "glob",
        "grep",
        "message_channel",
        "react",
        "read_file",
        "read_pull_request",
        "sessions",
        "start_work",
        "str_replace",
        "tool_search",
        "unwatch_pull_request",
        "watch_pull_request",
        "write",
    ];
    own.sort_unstable();
    for opened in ["new", "reopened"] {
        if opened == "reopened" {
            let saved = saved_in(&home, &bots.folder(CHANNEL));
            bots.set_session(CHANNEL, saved.as_str()).unwrap();
        }
        let named = bots.session_of(CHANNEL).unwrap();
        let session = sessions
            .bot_session(
                sessions.bots().legacy(),
                CHANNEL.into(),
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
    let log = rho_sessions::journal::journal_lines(|| {
        runtime.block_on(async {
            let fake = Fake::start_in(home.clone()).await;
            let bots = fake.in_channel().await;
            let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
            let sessions = Sessions::with_bot(jobs, &home, ScriptedForge::new(), bots.clone());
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
                let owner = sessions
                    .open_bot_channel(sessions.bots().legacy(), CHANNEL)
                    .await
                    .unwrap_err();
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
            let chat = sessions
                .open_bot_chat(sessions.bots().legacy())
                .await
                .unwrap();
            let chat = parse_session(&chat).unwrap();
            let chat = sessions.loaded().get(&chat).cloned().unwrap();
            assert_eq!(chat.environment.watch().missing().len(), 1);
            std::fs::remove_file(&hooks).unwrap();
            sessions
                .open_bot_channel(sessions.bots().legacy(), CHANNEL)
                .await
                .unwrap();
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
    let answers = Answers::on(Arc::new(HangUntilCancel)).await;
    let (folder, other) = (answers.bots.folder(CHANNEL), TempDir::new().unwrap());
    let chat = answers.bots.chat_folder();
    let may = |folder: &std::path::Path, opener| {
        let checked = answers.sessions.check_bot_folder(folder, &opener);
        checked.is_ok()
    };
    assert!(
        may(
            &folder,
            Opener::Bot(rho_bot::paths::BotRoot::Legacy, CHANNEL.into())
        ) && may(other.path(), Opener::Client)
    );
    assert!(
        may(
            &chat,
            Opener::Bot(rho_bot::paths::BotRoot::Legacy, BotPlace::Chat)
        ) && !may(&chat, Opener::Client)
    );
    assert!(
        !may(&folder, Opener::Client)
            && !may(
                other.path(),
                Opener::Bot(rho_bot::paths::BotRoot::Legacy, CHANNEL.into())
            )
    );
    let second = answers
        .sessions
        .bots()
        .create(&rho_protocol::BotAddParams::new("Robin", wire::BotFace::default()).additional())
        .unwrap();
    let named = Opener::Bot(second.root(), CHANNEL.into());
    assert!(!may(&folder, named));
    assert!(!may(
        &second.folder(CHANNEL),
        Opener::Bot(answers.bots.root(), CHANNEL.into())
    ));
    assert!(!may(&second.chat_folder(), Opener::Client));
    assert!(!may(&second.chat_folder().join("0100"), Opener::Client));
    // One in it goes with the bot, and its session would stay.
    let home = rho_other_agents::paths::canonicalize(answers.fake.home()).unwrap();
    assert!(!may(
        &home.join(rho_bot::paths::BOT).join("project"),
        Opener::Client
    ));
}

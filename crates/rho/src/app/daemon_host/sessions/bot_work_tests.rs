use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionPromptQueried, BotLevel, ContentBlock, InputAnswer, PromptAuthor,
    SessionAnswerParams, SessionAnswerQuery, SessionPromptParams, SessionPromptQuery,
};

use super::*;
use crate::{
    app::{
        bot::test_support::{has_bot, Fake, CHANNEL, JOHN},
        daemon_host::{
            jobs::{JobRegistry, JobStore, TurnRecord},
            sessions::{
                feed::ResumeFrom,
                test_connection::connect_person,
                test_sessions::{isolated_delete_home, load, load_on, prompts_shown, until, Load},
            },
        },
        pull_requests::ScriptedForge,
        session_runtime::HangUntilCancel,
    },
    caller_context::CallerContext,
    git::test_git::git,
    session::Session as StoredSession,
};

// Covers: work stopped by a limit or a refusal told as done
// Owner: daemon bot work
#[test]
fn only_a_whole_answer_is_one() {
    let said = |text: &str, stop| TurnOutcome::Answered {
        text: text.to_owned(),
        stop,
    };
    for (outcome, answer) in [
        (said("Done.", AnswerStop::EndTurn), Some("Done.")),
        (said(" ", AnswerStop::EndTurn), None),
        (said("Half", AnswerStop::MaxTokens), None),
        (said("I can't", AnswerStop::Refusal), None),
        (TurnOutcome::Cancelled, None),
    ] {
        assert_eq!(answered(outcome).as_deref(), answer);
    }
}

// Covers: work never told to a session that has its file before its first
// turn, as one on another runtime
// Owner: daemon bot work
#[tokio::test]
async fn work_begins_in_a_session_that_is_saved_already() {
    let root = tempfile::tempdir().unwrap();
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let jobs = Arc::new(JobRegistry::open(JobStore::open(fake.home()).unwrap()));
    let bot = Some(bots.clone());
    let sessions = Sessions::with_bot(jobs, fake.home(), ScriptedForge::new(), bot);
    let session = load(&sessions, &root, Load::Saved).await;
    let level = BotLevel::Work;
    bots.set_level(CHANNEL, JOHN, level).await.unwrap();
    fake.asks_for_work(&bots, "Fix the door");
    let (question, _) = bots.open_approvals().remove(0);
    let deciding = bots.decide(&question).unwrap();
    assert!(deciding.started(session.id.as_str()).unwrap());
    drop(deciding);
    let begun = until(|| prompts_shown(&session) == 1, "it was told nothing");
    tokio::select! {
        () = sessions.follow_works(&bots) => panic!("it stopped following"),
        () = begun => {}
    }
}

/// A message to `session`, which may wait.
fn may_wait(session: &LoadedSession) -> SessionPromptQuery {
    SessionPromptQuery::from(SessionPromptParams {
        author: PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text { text: "hi".into() }],
        timeout_ms: None,
        environment: Default::default(),
        idempotency_key: None,
        grant: None,
    })
    .queued()
}

// Covers: the channel told what a session answers its person, whose message
// waits there for the end of the work; and work that is lost with a restart,
// since a message was kept, which ends its record, before it began
// Owner: daemon bot work
#[tokio::test]
async fn a_message_waits_for_work_only_once_that_began() {
    let root = tempfile::tempdir().unwrap();
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let jobs = Arc::new(JobRegistry::open(JobStore::open(fake.home()).unwrap()));
    let bot = Some(bots.clone());
    let sessions = Sessions::with_bot(jobs, fake.home(), ScriptedForge::new(), bot);
    let hangs = Arc::new(HangUntilCancel);
    let session = load_on(&sessions, &root, Load::Saved, hangs).await;
    let level = BotLevel::Work;
    bots.set_level(CHANNEL, JOHN, level).await.unwrap();
    fake.asks_for_work(&bots, "Fix the door");
    let (question, _) = bots.open_approvals().remove(0);
    let deciding = bots.decide(&question).unwrap();
    assert!(deciding.started(session.id.as_str()).unwrap());
    drop(deciding);
    let turn = TurnRecord::starting(/*key*/ None);
    let id = turn.id.clone();
    let jobs = &sessions.jobs;
    jobs.start_turn(&session.job, turn, CallerContext::ROOT)
        .unwrap();

    let person = connect_person(&sessions).await;
    let message = may_wait(&session);
    let early = person.request::<SessionPromptQueried>(&message).await;
    let refused = early.err().and_then(|error| error.error_code());
    assert_eq!(
        (refused, bots.works().len()),
        (Some(ErrorCode::SessionBusy), 1)
    );

    jobs.turn_began(&session.job, &id, /*message*/ None);
    let sent = person.request::<SessionPromptQueried>(&message).await;
    let sent = sent.unwrap();
    assert_eq!((sent.queued, bots.works()), (true, vec![]));
}

// Covers: work lost, or started twice, when Rho ends right after the yes: the
// record has its session, which was told nothing yet and so isn't saved
// Owner: daemon bot work
#[tokio::test]
async fn work_approved_as_rho_ends_starts_once_with_the_next() {
    if !has_bot() {
        return;
    }
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let home = crate::paths::canonicalize(&home).unwrap();
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    std::fs::write(
        home.join("config.toml"),
        r#"
            [model]
            provider = "fake"
            model = "m"
            auth = "none"
            [providers.custom.fake]
            base_url = "http://127.0.0.1:9/v1"
        "#,
    )
    .unwrap();
    let code = tempfile::tempdir().unwrap();
    let shop = crate::paths::canonicalize(code.path())
        .unwrap()
        .join("shop");
    std::fs::create_dir(&shop).unwrap();
    git(&shop, &["init", "--quiet", "--initial-branch=main"]);
    git(&shop, &["commit", "--quiet", "--allow-empty", "-m", "base"]);

    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    let work = BotLevel::Work;
    bots.set_level(CHANNEL, JOHN, work).await.unwrap();
    bots.set_can_read(CHANNEL, code.path(), /*allowed*/ true)
        .unwrap();
    fake.asks_for_work_in(&bots, &shop, "Fix the door");
    let daemon = |bots: &Bots| {
        let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
        Sessions::with_bot(jobs, &home, ScriptedForge::new(), Some(bots.clone()))
    };

    let first = daemon(&bots);
    let chat = Box::pin(first.bot_session(&bots, BotPlace::Chat, Presence::NobodyThere)).await;
    let chat = chat.unwrap();
    tokio::select! {
        () = first.show_bot_approvals(&bots) => panic!("it stopped asking"),
        () = until(|| chat.has_bot_approvals(), "nothing was asked") => {}
    }
    let asked = chat.feed.attach(ResumeFrom::default()).inputs;
    let yes = SessionAnswerQuery::from(SessionAnswerParams {
        session: session_to_wire(chat.id.clone()),
        request: asked[0].id,
        answer: InputAnswer::AllowOnce,
    });
    Box::pin(first.answer(yes)).await.unwrap();
    let approved = bots.works();
    assert_eq!(approved.len(), 1);
    let saved = || {
        let saved = StoredSession::list_all_in_root(&home.join("sessions")).unwrap();
        let works = saved
            .into_iter()
            .filter(|session| session.cwd != chat.workspace);
        works.map(|session| session.id).collect::<Vec<_>>()
    };
    assert_eq!(saved(), [""; 0]);
    drop(first);

    let bots = fake.bots();
    let next = daemon(&bots);
    assert_eq!(
        (bots.open_approvals().len(), bots.works()),
        (0, approved.clone())
    );
    let started = until(|| saved().len() == 1, "the work never began");
    tokio::select! {
        () = next.follow_works(&bots) => panic!("it stopped following"),
        () = started => {}
    }
    assert_eq!(bots.works(), saved());
    assert_ne!(saved(), approved);
}

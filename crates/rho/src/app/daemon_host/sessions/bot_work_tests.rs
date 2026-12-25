use pretty_assertions::assert_eq;
use rho_protocol::{BotLevel, InputAnswer, SessionAnswerParams, SessionAnswerQuery};

use super::*;
use crate::{
    app::{
        bot::test_support::{has_bot, Fake, CHANNEL, JOHN},
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{
                feed::ResumeFrom,
                test_sessions::{isolated_delete_home, load, prompts_shown, until, Load},
            },
        },
        pull_requests::ScriptedForge,
    },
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
// turn, as one on another runtime; or told though whoever asked for it lost
// their level after the yes
// Owner: daemon bot work
#[tokio::test]
async fn work_begins_in_a_session_that_is_saved_already_if_it_still_may() {
    for level in [BotLevel::Work, BotLevel::None] {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let jobs = Arc::new(JobRegistry::open(JobStore::open(fake.home()).unwrap()));
        let bot = Some(bots.clone());
        let sessions = Sessions::with_bot(jobs, fake.home(), ScriptedForge::new(), bot);
        let session = load(&sessions, &root, Load::Saved).await;
        let code = tempfile::tempdir().unwrap();
        let shop = crate::paths::canonicalize(code.path()).unwrap();
        git(&shop, &["init", "--quiet"]);
        bots.set_can_read(CHANNEL, &shop, /*allowed*/ true).unwrap();
        let work = BotLevel::Work;
        bots.set_level(CHANNEL, JOHN, work).await.unwrap();
        fake.asks_for_work_in(&bots, &shop, "Fix the door");
        let (question, _) = bots.open_approvals().remove(0);
        let deciding = bots.decide(&question).unwrap();
        assert!(deciding.started(session.id.as_str()).unwrap());
        drop(deciding);
        bots.set_level(CHANNEL, JOHN, level).await.unwrap();
        if level == BotLevel::Work {
            let begun = until(|| prompts_shown(&session) == 1, "it was told nothing");
            tokio::select! {
                () = sessions.follow_works(&bots) => panic!("it stopped following"),
                () = begun => {}
            }
            continue;
        }
        let id = session.id.as_str();
        let end = sessions.work_ended(&bots, id, /*earlier*/ None).await;
        assert!(matches!(end.unwrap(), WorkEnd::NotStarted(_)));
        assert_eq!(prompts_shown(&session), 0);
        // By the account alone, not by the name of the bot's person.
        let (line, _) = bots.stopped_work(id, Had::NotBegun, "here").unwrap();
        assert!(line.starts_with("3 asked for work"), "{line}");
    }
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

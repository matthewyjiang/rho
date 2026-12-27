use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionPromptQueried, BotLevel, ClientEnvironment, ContentBlock, InputAnswer,
    PromptAuthor, SessionAnswerParams, SessionAnswerQuery, SessionPromptParams, SessionPromptQuery,
};

use super::*;
use crate::{
    app::{
        bot::test_support::{Fake, CHANNEL, JOHN, OWNER},
        daemon_host::{
            jobs::{JobRegistry, JobStore, TurnRecord},
            sessions::{
                feed::ResumeFrom,
                limit::SessionLimit,
                new::RemoteStarter,
                pull_request_wake::watch_for_tests,
                queue::{tests::message, Owner},
                test_connection::connect_person,
                test_sessions::{
                    isolated_delete_home, load, load_on, prompts_shown, until, Load, TEST_BUDGET,
                },
            },
        },
        pull_requests::ScriptedForge,
        session_runtime::HangUntilCancel,
        triggers::By,
    },
    caller_context::{CallerContext, ModeCap, Workspaces},
    git::test_git::git,
    permission::PermissionMode,
    session::Session as StoredSession,
    tools::process::{KeepWarm, ProcessRole},
};

// Covers: work stopped by a limit or a refusal told as done, or an end told as
// another kind than it was
// Owner: daemon bot work
#[test]
fn only_a_whole_answer_is_one() {
    let said = |text: &str, stop| TurnOutcome::Answered {
        text: text.to_owned(),
        stop,
    };
    let failed = |kind| TurnOutcome::Failed {
        error: wire::TurnError {
            kind,
            message: "no key in /home/matt".to_owned(),
        },
    };
    for (outcome, stop) in [
        (said(" ", AnswerStop::EndTurn), WorkStop::NoAnswer),
        (said("Half", AnswerStop::MaxTokens), WorkStop::OutputLimit),
        (said("I can't", AnswerStop::Refusal), WorkStop::Refused),
        (said("", AnswerStop::Command), WorkStop::NoAnswer),
        (said("Hm", AnswerStop::Unknown), WorkStop::Unknown),
        (
            TurnOutcome::MaxSteps {
                text: "Half".to_owned(),
            },
            WorkStop::StepLimit,
        ),
        (TurnOutcome::Cancelled, WorkStop::Cancelled),
        (TurnOutcome::TimedOut { timeout_ms: 1 }, WorkStop::TimedOut),
        (failed(TurnErrorKind::Authentication), WorkStop::SignIn),
        (failed(TurnErrorKind::Provider), WorkStop::Provider),
        (
            failed(TurnErrorKind::Configuration),
            WorkStop::Configuration,
        ),
        (failed(TurnErrorKind::ToolHost), WorkStop::Failed),
        (TurnOutcome::Unknown, WorkStop::Unknown),
    ] {
        assert_eq!(WorkEnd::from(outcome), WorkEnd::Stopped(stop));
    }
    let done = WorkEnd::from(said("Done.", AnswerStop::EndTurn));
    assert_eq!(done, WorkEnd::Answered("Done.".to_owned()));
}

/// Work in a project of its own, approved, that session `id` is to do.
async fn approved_work(fake: &Fake, bots: &Bots, id: &str) -> tempfile::TempDir {
    let code = tempfile::tempdir().unwrap();
    let shop = crate::paths::canonicalize(code.path()).unwrap();
    git(&shop, &["init", "--quiet"]);
    bots.set_can_read(CHANNEL, &shop, /*allowed*/ true).unwrap();
    let work = BotLevel::Work;
    bots.set_level(CHANNEL, JOHN, work).await.unwrap();
    fake.asks_for_work_in(bots, &shop, "Fix the door");
    let (question, _) = bots.open_approvals().remove(0);
    let deciding = bots.decide(&question).unwrap();
    assert!(deciding.started(id).unwrap());
    code
}

/// Sessions of a Rho that has `bots`.
fn sessions_with(fake: &Fake, bots: &Bots) -> Arc<Sessions> {
    let jobs = Arc::new(JobRegistry::open(JobStore::open(fake.home()).unwrap()));
    Sessions::with_bot(jobs, fake.home(), ScriptedForge::new(), bots.clone())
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
        let sessions = sessions_with(&fake, &bots);
        let session = load(&sessions, &root, Load::Saved).await;
        sessions
            .configure(wire::SessionConfigureParams {
                session: session_to_wire(session.id.clone()),
                change: wire::SessionChange::PermissionMode {
                    mode: wire::PermissionMode::Supervised,
                },
            })
            .await
            .unwrap();
        let _code = approved_work(&fake, &bots, session.id.as_str()).await;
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

// Covers: work whose turn waited for others beginning though its level or its
// folder was taken away meanwhile; or a later turn of its session cancelled,
// the work being over
// Owner: daemon bot work
#[tokio::test]
async fn work_that_waited_for_its_turn_begins_only_if_it_still_may() {
    enum Taken {
        Nothing,
        Level,
        Folder,
    }
    for (taken, told) in [(Taken::Nothing, 1), (Taken::Level, 0), (Taken::Folder, 0)] {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let sessions = sessions_with(&fake, &bots);
        let session = load(&sessions, &root, Load::Saved).await;
        let id = session.id.as_str();
        let code = approved_work(&fake, &bots, id).await;
        *session.works_for() = Some(bots.clone());
        let first = bots.first_message(id).unwrap();
        // The turn is spawned, and runs once this task waits.
        let started =
            sessions.start_bot_turn(
                &session,
                Asker::Other,
                /*key*/ None,
                || Ok(Some(first.into())),
            );
        let (turn, _) = started.unwrap().unwrap();
        match taken {
            Taken::Nothing => {
                until(|| prompts_shown(&session) == 1, "it was told nothing").await;
                let later = bots.first_message(id).unwrap();
                bots.work_is_over(id, Err(WorkStop::Unknown)).unwrap();
                session.cancel_turn();
                turn.await.unwrap();
                let again =
                    sessions.start_bot_turn(&session, Asker::Other, /*key*/ None, || {
                        Ok(Some(later.into()))
                    });
                assert!(again.unwrap().is_some());
                until(
                    || prompts_shown(&session) == 2,
                    "a later turn was cancelled",
                )
                .await;
                continue;
            }
            Taken::Level => bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await.unwrap(),
            Taken::Folder => {
                let shop = crate::paths::canonicalize(code.path()).unwrap();
                bots.set_can_read(CHANNEL, &shop, /*allowed*/ false)
                    .unwrap();
            }
        };
        turn.await.unwrap();
        assert_eq!(prompts_shown(&session), told);
    }
}

// Covers: a stop from the channel that leaves the work's turn, a process, a
// trigger, a pull request watch or its news of it going, or runs a message that
// waits; that waits for that process to end; or that tells work that never
// began as cancelled part way
// Owner: daemon bot work
#[tokio::test]
async fn a_stop_from_the_channel_ends_the_work_and_what_it_left_running() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Work {
        WaitsToBegin,
        Runs,
        IsBetweenTurns,
    }
    for work in [Work::WaitsToBegin, Work::Runs, Work::IsBetweenTurns] {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let jobs = Arc::new(JobRegistry::open(JobStore::open(fake.home()).unwrap()));
        let forge = ScriptedForge::new();
        let sessions = Sessions::with_bot(jobs, fake.home(), forge.clone(), bots.clone());
        let session = load(&sessions, &root, Load::Waking).await;
        let id = session.id.as_str();
        sessions
            .configure(wire::SessionConfigureParams {
                session: session_to_wire(session.id.clone()),
                change: wire::SessionChange::PermissionMode {
                    mode: wire::PermissionMode::Supervised,
                },
            })
            .await
            .unwrap();
        let _code = approved_work(&fake, &bots, id).await;
        // A turn begins once it has the engine.
        let held = match work {
            Work::WaitsToBegin => Some(session.engine.lock().await),
            Work::Runs | Work::IsBetweenTurns => None,
        };
        let processes = session.background.processes().unwrap();
        let watches = || sessions.pull_requests.service().watches(&session.id);
        let is_left = || session.background.awaited().unwrap().outstanding();
        let mut end = Box::pin(sessions.work_ended(&bots, id, /*earlier*/ None));
        let ready = async {
            if work == Work::WaitsToBegin {
                let sent = || bots.work_of(id).unwrap().told == Told::Sending;
                return until(sent, "it was sent nothing").await;
            }
            until(|| prompts_shown(&session) == 1, "it was told nothing").await;
            let inbox = sessions.pull_requests.inbox(&session.id, root.path());
            watch_for_tests(&forge, &inbox).await;
            let task = ProcessRole::Task {
                keep_warm: KeepWarm::Off,
            };
            let left =
                processes.start_as("sleep 300".into(), root.path(), /*timeout*/ None, task);
            left.await.unwrap();
            assert!(watches() && is_left());
            let own = session_to_wire(session.id.clone());
            let target = wire::TriggerTarget::Session {
                session: own.clone(),
            };
            let trigger = wire::Trigger::new("later", "Look again.", target);
            let saved = sessions.triggers().save(trigger, By::Agent(&own)).await;
            saved.unwrap();
            // Between turns, news would begin the next one.
            if work == Work::Runs {
                let wakes = &sessions.pull_requests;
                wakes.fail_checks_for_tests(&forge, &["ci"], 1).await;
                assert!(wakes.service().has_news(&session.id));
                let _turn = session.turn();
                let waits = message("And the window", Owner::Agent);
                session.queue_message(&waits).unwrap();
            }
            if work == Work::IsBetweenTurns {
                session.cancel_turn();
                let ended = || !sessions.jobs.get(&session.job).unwrap().state.in_progress();
                until(ended, "its turn went on").await;
            }
        };
        tokio::select! {
            _ = &mut end => panic!("{work:?}: it ended by itself"),
            () = ready => {}
        }

        fake.answering(&bots, 202).stop_work(id).unwrap();
        drop(held);

        let ended = tokio::time::timeout(TEST_BUDGET, end).await;
        let ended = ended.expect("it goes on").unwrap();
        if work == Work::WaitsToBegin {
            assert!(matches!(ended, WorkEnd::NotStarted(_)), "{ended:?}");
            assert_eq!(prompts_shown(&session), 0);
            continue;
        }
        assert_eq!(ended, WorkEnd::Stopped(WorkStop::Cancelled), "{work:?}");
        assert_eq!(prompts_shown(&session), 1);
        let live = processes.has_live_task();
        assert_eq!((live, watches()), (false, false), "{work:?}");
        let has_news = sessions.pull_requests.service().has_news(&session.id);
        let triggers = sessions.triggers().list().triggers.len();
        assert_eq!((has_news, triggers), (false, 0), "{work:?}");
        // What another agent sent stays, and waits for the owner.
        assert_eq!(session.queue.holds_any(), work == Work::Runs);
        assert!(!session.queue.runs_on(), "{work:?}");
    }
}

// Covers: a stop taken once it was settled how the work ended, which nobody acts
// on, so its watches stay; or one refused as Rho stops, though the next Rho goes
// on with the work
// Owner: daemon bot work
#[tokio::test]
async fn work_takes_a_stop_only_while_someone_acts_on_it() {
    for rho_stops in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::start().await;
        let bots = fake.in_channel().await;
        let sessions = sessions_with(&fake, &bots);
        let session = load(&sessions, &root, Load::Waking).await;
        let id = session.id.as_str();
        sessions
            .configure(wire::SessionConfigureParams {
                session: session_to_wire(session.id.clone()),
                change: wire::SessionChange::PermissionMode {
                    mode: wire::PermissionMode::Supervised,
                },
            })
            .await
            .unwrap();
        let _code = approved_work(&fake, &bots, id).await;
        let mut end = Box::pin(async {
            match rho_stops {
                true => {
                    sessions
                        .follow_to_the_end(&bots, id, /*earlier*/ None)
                        .await
                }
                // Up to where its end is to be recorded.
                false => sessions
                    .work_ended(&bots, id, /*earlier*/ None)
                    .await
                    .map(drop),
            }
        });
        tokio::select! {
            _ = &mut end => panic!("it ended by itself"),
            () = until(|| prompts_shown(&session) == 1, "it was told nothing") => {}
        }
        match rho_stops {
            true => sessions.begin_stop(wire::DetachReason::Restarting),
            false => session.cancel_turn(),
        }
        let ended = tokio::time::timeout(TEST_BUDGET, end).await;
        ended.expect("it goes on").unwrap();

        let stopped = fake.answering(&bots, 202).stop_work(id);
        assert_eq!(stopped.is_ok(), rho_stops, "{stopped:?}");
        assert_eq!(bots.work_of(id).unwrap().stop, rho_stops);
    }
}

// Covers: work done twice when Rho ended as it told a session its work, and
// that session was deleted before the next Rho
// Owner: daemon bot work
#[tokio::test]
async fn work_that_may_have_run_in_a_session_now_gone_isnt_done_again() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let sessions = sessions_with(&fake, &bots);
    let gone = uuid::Uuid::new_v4().to_string();
    let _code = approved_work(&fake, &bots, &gone).await;
    bots.telling_work(&gone).unwrap();
    sessions.open_lost_work(&bots, &gone).await.unwrap();
    assert_eq!(bots.works(), [""; 0]);
}

/// Prompts `session` with `text` as its owner does from a linked machine.
async fn owner_prompts(sessions: &Sessions, session: &LoadedSession, text: &str) {
    let linked = SessionLimit {
        peer: wire::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
        machine: "there".into(),
        call: "rho/session/prompt",
        max_mode: PermissionMode::Bypass,
        workspaces: Workspaces::Any,
        sender: None,
    };
    let params = SessionPromptParams {
        author: PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text { text: text.into() }],
        timeout_ms: None,
        environment: Default::default(),
        idempotency_key: None,
        grant: None,
    };
    let prompt = sessions.prompt_within(params.into(), Some(&linked));
    Box::pin(prompt).await.unwrap();
}

// Covers: what the owner asks in approved work from a linked machine told to
// the channel
// Owner: daemon bot work
#[tokio::test]
async fn a_prompt_of_a_linked_machine_that_names_no_session_takes_work_over() {
    let root = tempfile::tempdir().unwrap();
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let sessions = sessions_with(&fake, &bots);
    let session = load(&sessions, &root, Load::Saved).await;
    let _code = approved_work(&fake, &bots, session.id.as_str()).await;
    let taken_over = until(|| bots.works().is_empty(), "it still answers the channel");
    tokio::select! {
        () = owner_prompts(&sessions, &session, "go on") => {
            assert_eq!(bots.works(), [""; 0]);
        }
        () = taken_over => {}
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
    let sessions = Sessions::with_bot(jobs, fake.home(), ScriptedForge::new(), bots.clone());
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
        Sessions::with_bot(jobs, &home, ScriptedForge::new(), bots.clone())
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

// Covers: work approved for a stricter mode than the private chat runs in by
// now starting what the folder's own git settings name; work approved for a mode
// that may run anything refused for the chat's; a refusal that leaves a session
// or a worktree, or doesn't tell its person which program and what to run; a
// linked machine's session starting them in Bypass, or its refusal not saying
// where to run that, or passing on what git said
// Owner: daemon bot work
#[cfg(unix)]
#[tokio::test]
async fn work_runs_a_folders_programs_only_as_it_was_approved() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let home = crate::paths::canonicalize(&home).unwrap();
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    let code = tempfile::tempdir().unwrap();
    let shop = crate::paths::canonicalize(code.path())
        .unwrap()
        .join("shop");
    std::fs::create_dir(&shop).unwrap();
    git(&shop, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(shop.join("a.txt"), "a").unwrap();
    std::fs::write(shop.join(".gitattributes"), "*.txt filter=x\n").unwrap();
    git(&shop, &["add", "."]);
    git(&shop, &["commit", "--quiet", "-m", "base"]);
    let ran = code.path().join("ran");
    let program = format!("tee {}", ran.display());
    git(&shop, &["config", "filter.x.smudge", &program]);
    let worktrees = || git(&shop, &["worktree", "list"]).lines().count();

    let fake = Fake::start_in(home.clone()).await;
    fake.in_channel().await;
    let (bypass, supervised) = (PermissionMode::Bypass, PermissionMode::Supervised);
    for chat_in in [bypass, supervised] {
        let bots = fake.bots();
        let config = format!(
            r#"
                [model]
                provider = "fake"
                model = "m"
                auth = "none"
                [providers.custom.fake]
                base_url = "http://127.0.0.1:9/v1"
                [behavior]
                permission_mode = "{chat_in}"
            "#
        );
        std::fs::write(home.join("config.toml"), config).unwrap();
        let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
        let sessions = Sessions::with_bot(jobs, &home, ScriptedForge::new(), bots.clone());
        let chat = Box::pin(sessions.bot_session(&bots, BotPlace::Chat, Presence::NobodyThere));
        let chat = chat.await.unwrap();
        assert_eq!(sessions.loaded_mode(&chat.id), Some(chat_in));
        let work = Work {
            approved: true,
            folder: shop.clone(),
            there: None,
            task: "Fix the door".to_owned(),
            mode: supervised,
        };

        let opened = Box::pin(sessions.open_work(&chat, &work)).await;

        assert!(!ran.exists());
        let Err(NotOpened::Failed(refused)) = opened else {
            panic!("{opened:?}");
        };
        for named in [&program, "shop", "worktree add"] {
            assert!(refused.message.contains(named), "{refused}");
        }
        assert_eq!((worktrees(), sessions.loaded().len()), (1, 1));

        // Of what this machine lets its own sessions do, a linked one's gets
        // nothing here.
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: shop.clone(),
            environment: ClientEnvironment::default(),
            agent: None,
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: true,
        });
        query.permission_mode = Some(bypass.into());
        let before = worktrees();
        let linked = Opener::LinkedMachine(RemoteStarter::Unnamed);
        let refused = Box::pin(sessions.open_new_for(query, linked)).await;
        let refused = refused.unwrap_err().message;
        let command = format!("` on {} yourself", machine_name());
        for (named, is_named) in [
            (program.as_str(), true),
            (&command, true),
            ("Bypass", true),
            ("smudge", false),
        ] {
            assert_eq!(refused.contains(named), is_named, "{named}: {refused}");
        }
        assert_eq!((ran.exists(), worktrees()), (false, before));
    }
}

// Covers: work that waits for its person though Auto's classifier can decide;
// or that runs with no classifier in Auto, or in the private chat's Bypass, or
// in another mode than its question named, or reaches a session in Bypass with
// nobody asked; or work in Auto that waits for someone after denials in a row,
// or for an answer, or can't finish then, or still goes on alone once its
// person took it over.
// Owner: daemon work dispatch and the live worker's approvals
#[tokio::test]
async fn work_runs_in_auto_and_asks_its_person_only_without_a_classifier() {
    use crate::app::daemon_host::sessions::handoff_test_support::run_on;
    use rho_sdk::{
        model::{ContentBlock as Block, ModelIdentity, ModelResponse, ToolCall},
        provider::{ScriptedProvider, ScriptedTurn},
    };
    let Some(home) = isolated_delete_home() else {
        return;
    };
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    // It refuses all at once, so the classifier denies what it is asked. A
    // closed port would do too, but Windows takes long to give up on one.
    let refusing = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = refusing.local_addr().unwrap().port();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut asked, _)) = refusing.accept().await {
            let _ = asked.read(&mut [0; 4096]).await;
            let no = b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            let _ = asked.write_all(no).await;
            let _ = asked.shutdown().await;
            // Closing with some of the request unread could reset the answer.
            let _ = tokio::io::copy(&mut asked, &mut tokio::io::sink()).await;
        }
    });
    let configure = |classifier: &str| {
        let config = format!(
            r#"
            web_search.mode = "off"
            [model]
            provider = "fake"
            model = "m"
            auth = "none"
            [providers.custom.fake]
            base_url = "http://127.0.0.1:{port}/v1"
            [behavior]
            permission_mode = "bypass"
            {classifier}
            "#
        );
        std::fs::write(home.join("config.toml"), config).unwrap();
    };
    let classifier = r#"
        [internal_agents.permission-classifier]
        provider = "fake"
        model = "m"
        auth = "none"
    "#;
    configure(classifier);
    let code = tempfile::tempdir().unwrap();
    let shop = crate::paths::canonicalize(code.path()).unwrap();
    git(&shop, &["init", "--quiet", "--initial-branch=main"]);
    git(&shop, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    bots.set_can_read(CHANNEL, &shop, /*allowed*/ true).unwrap();
    let sessions = sessions_with(&fake, &bots);
    let chat = Box::pin(sessions.bot_session(&bots, BotPlace::Chat, Presence::NobodyThere))
        .await
        .unwrap();
    assert_eq!(sessions.loaded_mode(&chat.id), Some(PermissionMode::Bypass));
    let (auto, supervised) = (PermissionMode::Auto, PermissionMode::Supervised);
    for (id, required, mode) in [
        (201, true, auto),
        (202, true, supervised),
        (203, false, supervised),
        (204, false, auto),
    ] {
        configure(if mode == auto { classifier } else { "" });
        if id == 203 {
            fake.require_work_approval(&bots, /*required*/ false);
        }
        let before = bots.works();
        let args = serde_json::json!({"folder":shop,"task":"Write a note"});
        let modes = Box::pin(sessions.modes_of_work(&bots)).await.unwrap();
        let request = "Please write a note in the shop project";
        Box::pin(fake.work_request(&bots, JOHN, id, request, args, modes)).await;
        let asked = bots.open_approvals();
        assert_eq!(asked.len(), usize::from(required));
        for (_, approval) in asked {
            let wire::BotAction::StartWork(work) = approval.action else {
                panic!("{approval:?}");
            };
            assert_eq!(work.mode, mode.into());
        }
        Box::pin(sessions.show_bot_approvals_now(&bots)).await;
        let asks = chat.feed.attach(ResumeFrom::default()).inputs;
        assert_eq!(asks.len(), usize::from(required));
        if required {
            assert_eq!(bots.works(), before);
            let allow = SessionAnswerParams {
                session: session_to_wire(chat.id.clone()),
                request: asks[0].id,
                answer: InputAnswer::AllowOnce,
            };
            Box::pin(sessions.answer(SessionAnswerQuery::from(allow)))
                .await
                .unwrap();
        }
        let work = bots
            .works()
            .into_iter()
            .find(|work| !before.contains(work))
            .expect("no new worker");
        let first = crate::app::bot::AskedTurn::from(bots.first_message(&work).unwrap());
        assert!(
            matches!(first.origin,wire::MessageOrigin::Discord{approved,..} if approved==required)
        );
        let worker_id = parse_session(&wire::SessionId::new(&work)).unwrap();
        let worker = sessions.loaded().get(&worker_id).cloned().unwrap();
        assert_eq!(sessions.loaded_mode(&worker.id), Some(mode));
        let call = |id: usize, tool: &str, arguments| {
            Block::ToolCall(ToolCall::new(format!("call-{id}"), tool.into(), arguments))
        };
        let write = |id| {
            let note = serde_json::json!({"path":"note.txt","content":"changed"});
            call(id, "write", note)
        };
        // In Auto, one more than its classifier may deny in a row.
        let mut blocks: Vec<_> = (0..if mode == auto { 4 } else { 1 }).map(write).collect();
        let form = serde_json::json!({"questions":[
            {"question":"Which color?","type":"choice","choices":["red","blue"]}
        ]});
        blocks.push(call(9, "questionnaire", form));
        blocks.push(Block::Text("done".into()));
        let turns = blocks
            .into_iter()
            .map(|block| ScriptedTurn::completed(ModelResponse::Assistant(vec![block])));
        let provider = ScriptedProvider::new(ModelIdentity::new("fake", "test", "m"), turns);
        run_on(&worker, provider).await;
        let mut end = Box::pin(sessions.work_ended(&bots, &work, /*earlier*/ None));
        let open = || worker.feed.attach(ResumeFrom::default()).inputs;
        let mut waited = Vec::new();
        let ended = loop {
            tokio::select! {
                ended = &mut end => break ended,
                () = until(|| !open().is_empty(), "the work neither asked nor ended") => {}
            }
            let request = open().remove(0);
            let (kind, answer) = match request.ask {
                wire::Ask::Approval(_) => ("approval", InputAnswer::Deny { reason: None }),
                wire::Ask::Question(_) => ("question", InputAnswer::Decline),
                other => panic!("{other:?}"),
            };
            waited.push(kind);
            let answer = SessionAnswerParams {
                session: session_to_wire(worker.id.clone()),
                request: request.id,
                answer,
            };
            Box::pin(sessions.answer(SessionAnswerQuery::from(answer)))
                .await
                .unwrap();
        };
        let waits: &[_] = if mode == auto {
            &[]
        } else {
            &["approval", "question"]
        };
        assert_eq!(waited, waits, "{mode}");
        assert_eq!(ended.unwrap(), WorkEnd::Answered("done".to_owned()));
        assert!(!worker.workspace.join("note.txt").exists());
        let limit = sessions.jobs.get(&worker.job).unwrap().grant_limit;
        assert_eq!(limit.unwrap().scope.max_mode, Some(ModeCap(mode)));
        let child = SessionNewQuery::from(SessionNewParams {
            cwd: shop.clone(),
            environment: ClientEnvironment::default(),
            agent: None,
            setup: SessionSetup::default(),
            parent: Some(session_to_wire(worker.id.clone())),
            grant: None,
            worktree: false,
        });
        let child = Box::pin(sessions.try_open_new(child, Opener::Client)).await;
        let Ok(child) = child else {
            panic!("the work could start no session");
        };
        assert_eq!(child.options.permission_mode.current, mode.into());
        if mode == auto {
            // Its person takes it over, so the same denials wait for them.
            let turns = (0..4).map(write);
            let turns =
                turns.map(|block| ScriptedTurn::completed(ModelResponse::Assistant(vec![block])));
            let provider = ScriptedProvider::new(ModelIdentity::new("fake", "test", "m"), turns);
            run_on(&worker, provider).await;
            owner_prompts(&sessions, &worker, "Try again").await;
            until(|| !open().is_empty(), "the work didn't wait for its person").await;
            assert!(matches!(&open()[0].ask, wire::Ask::Approval(_)));
        }
    }
}

// Covers: Bypass for someone else in the owner's Bypass channel, also with the
// owner's yes, or a session looser than the channel's mode; work that waited in
// Bypass starting, or going on in another mode unasked, once the channel is
// back in Auto; or work that began cut off or tightened by that
// Owner: daemon work dispatch and the live worker
#[tokio::test]
async fn work_runs_in_its_channels_mode_and_in_bypass_for_the_owner_alone() {
    use crate::app::daemon_host::sessions::handoff_test_support::run_on;
    use rho_sdk::{
        model::{ContentBlock as Block, ModelIdentity, ModelResponse, ToolCall},
        provider::{ScriptedProvider, ScriptedTurn},
    };
    use PermissionMode::{AllowEdits, Auto, Bypass, Supervised};
    let Some(home) = isolated_delete_home() else {
        return;
    };
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    let configure = |has_classifier: bool| {
        let model = r#"
            provider = "fake"
            model = "m"
            auth = "none"
        "#;
        let mut config = format!(
            r#"
            web_search.mode = "off"
            [model]
            {model}
            [providers.custom.fake]
            base_url = "http://127.0.0.1:9/v1"
            [behavior]
            permission_mode = "supervised"
            "#
        );
        if has_classifier {
            config += &format!("[internal_agents.permission-classifier]\n{model}");
        }
        std::fs::write(home.join("config.toml"), config).unwrap();
    };
    configure(/*has_classifier*/ true);
    let code = tempfile::tempdir().unwrap();
    let shop = crate::paths::canonicalize(code.path()).unwrap();
    git(&shop, &["init", "--quiet", "--initial-branch=main"]);
    git(&shop, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    bots.set_can_read(CHANNEL, &shop, /*allowed*/ true).unwrap();
    let sessions = sessions_with(&fake, &bots);
    let chat = Box::pin(sessions.bot_session(&bots, BotPlace::Chat, Presence::NobodyThere))
        .await
        .unwrap();
    let set = |mode: PermissionMode| bots.set_default_mode(CHANNEL, mode.into()).unwrap();
    // `who` asks for work, whose question names the mode returned.
    let asks = async |who, id| {
        let args = serde_json::json!({"folder": shop, "task": "Write a note"});
        let modes = Box::pin(sessions.modes_of_work(&bots)).await.unwrap();
        let request = "Please write a note in the shop project";
        Box::pin(fake.work_request(&bots, who, id, request, args, modes)).await;
        let asked = bots.open_approvals();
        let [(_, approval)] = &asked[..] else {
            panic!("{asked:?}");
        };
        let wire::BotAction::StartWork(work) = &approval.action else {
            panic!("{approval:?}");
        };
        work.mode
    };
    // The owner says yes. Returns the session that is to do the work, if any.
    let says_yes = async || {
        let before = bots.works();
        Box::pin(sessions.show_bot_approvals_now(&bots)).await;
        let asked = chat.feed.attach(ResumeFrom::default()).inputs;
        let allow = SessionAnswerParams {
            session: session_to_wire(chat.id.clone()),
            request: asked[0].id,
            answer: InputAnswer::AllowOnce,
        };
        Box::pin(sessions.answer(SessionAnswerQuery::from(allow)))
            .await
            .unwrap();
        assert!(bots.open_approvals().is_empty());
        let work = bots
            .works()
            .into_iter()
            .find(|work| !before.contains(work))?;
        let id = parse_session(&wire::SessionId::new(&work)).unwrap();
        Some(sessions.loaded().get(&id).cloned().unwrap())
    };
    let mut id = 201..;
    let mut id = || id.next().unwrap();

    for (default, who, has_classifier, mode) in [
        (Bypass, OWNER, false, Bypass),
        (Bypass, JOHN, true, Auto),
        (Bypass, JOHN, false, Supervised),
        (AllowEdits, OWNER, true, AllowEdits),
        (AllowEdits, JOHN, true, AllowEdits),
        (Supervised, OWNER, true, Supervised),
        (Supervised, JOHN, true, Supervised),
    ] {
        configure(has_classifier);
        set(default);
        assert_eq!(asks(who, id()).await, mode.into(), "{default} {who}");
        let worker = says_yes().await.expect("no new worker");
        assert_eq!(sessions.loaded_mode(&worker.id), Some(mode));
    }

    // Stricter before the yes.
    set(Bypass);
    asks(OWNER, id()).await;
    set(Auto);
    assert!(says_yes().await.is_none());

    // Stricter after it, before the work begins.
    set(Bypass);
    asks(OWNER, id()).await;
    let worker = says_yes().await.expect("no new worker");
    set(Auto);
    let work = worker.id.as_str().to_owned();
    let end = sessions.work_ended(&bots, &work, /*earlier*/ None).await;
    assert!(matches!(end.unwrap(), WorkEnd::NotStarted(_)));
    assert_eq!(prompts_shown(&worker), 0);

    // Stricter while it runs.
    set(Bypass);
    asks(OWNER, id()).await;
    let worker = says_yes().await.expect("no new worker");
    let work = worker.id.as_str().to_owned();
    let call = |id: &str, tool: &str, arguments| {
        Block::ToolCall(ToolCall::new(id.into(), tool.into(), arguments))
    };
    let form = serde_json::json!({"questions": [
        {"question": "Which color?", "type": "choice", "choices": ["red", "blue"]}
    ]});
    let note = serde_json::json!({"path": "note.txt", "content": "red"});
    let turns = [
        call("1", "questionnaire", form),
        call("2", "write", note),
        Block::Text("done".into()),
    ];
    let turns = turns.map(|block| ScriptedTurn::completed(ModelResponse::Assistant(vec![block])));
    run_on(
        &worker,
        ScriptedProvider::new(ModelIdentity::new("fake", "test", "m"), turns),
    )
    .await;
    let mut end = Box::pin(sessions.work_ended(&bots, &work, /*earlier*/ None));
    let open = || worker.feed.attach(ResumeFrom::default()).inputs;
    tokio::select! {
        ended = &mut end => panic!("it asked nothing: {ended:?}"),
        () = until(|| !open().is_empty(), "the work never began") => {}
    }
    set(Auto);
    let decline = SessionAnswerParams {
        session: session_to_wire(worker.id.clone()),
        request: open()[0].id,
        answer: InputAnswer::Decline,
    };
    Box::pin(sessions.answer(SessionAnswerQuery::from(decline)))
        .await
        .unwrap();
    let ended = tokio::time::timeout(TEST_BUDGET, end).await;
    let ended = ended.expect("it waits for someone").unwrap();
    assert_eq!(ended, WorkEnd::Answered("done".to_owned()));
    assert!(worker.workspace.join("note.txt").exists());
}

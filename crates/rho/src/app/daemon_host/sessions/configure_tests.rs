use std::{num::NonZeroUsize, sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ContentBlock, SessionChange, SessionConfigureParams, SessionPromptParams,
};
use rho_sdk::provider::ScriptedProvider;
use tempfile::TempDir;
use tokio::time::timeout;

use crate::app::daemon_host::{
    jobs::{JobRegistry, JobState, JobStore},
    sessions::{
        handoff_test_support::{answer, answered_session, model},
        stopping,
        test_sessions::{load, Load},
        Entered, Held, Hold, LoadedSession, OpenWith, Sessions,
    },
    wire::session_to_wire,
};
use crate::app::pull_requests::ScriptedForge;

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(5);

/// A daemon's sessions with nothing loaded, recording jobs under `home`.
fn new_sessions(home: &TempDir) -> Arc<Sessions> {
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    )
}

/// A change of `session` to plan mode, away from the config's bypass.
fn plan_mode(session: &LoadedSession) -> SessionConfigureParams {
    SessionConfigureParams {
        session: session_to_wire(session.id.clone()),
        change: SessionChange::PermissionMode {
            mode: wire::PermissionMode::Plan,
        },
    }
}

/// What clients saw, in the order they saw it.
#[derive(Debug, PartialEq)]
enum Seen {
    Options(wire::PermissionMode),
    Prompt,
}

// Covers: a change sent while the session's runtime is held, as by a turn
// that recorded its end but has not let go of it yet, queues and counts in
// the session's hold; a prompt sent meanwhile starts its turn rather than
// being refused busy, and that turn waits behind the change, so clients see
// the options change before the prompt (#1685).
// Owner: daemon session settings.
#[tokio::test]
async fn a_prompt_sent_while_a_change_waits_runs_after_it() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    let ended_turn = session.engine.try_lock().unwrap();

    let configure = sessions.configure(plan_mode(&session));
    tokio::pin!(configure);
    // Nothing in a configure of a loaded session waits before the runtime.
    assert!(futures_util::poll!(configure.as_mut()).is_pending());
    let queued = session.turn().hold;
    let prompt = sessions.prompt(SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text {
            text: "hello".into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: None,
        grant: None,
    });
    tokio::pin!(prompt);
    // Pending until its turn, behind the change, saves the prompt.
    assert!(futures_util::poll!(prompt.as_mut()).is_pending());
    let job = sessions.jobs.get(&session.job).unwrap();
    let (started, turn) = (job.state, job.turn.map(|turn| turn.id));
    drop(ended_turn);
    let changed = timeout(TEST_BUDGET, configure)
        .await
        .expect("the change applies once the runtime is free")
        .map(|changed| changed.options.permission_mode.current);
    let prompted = timeout(TEST_BUDGET, prompt)
        .await
        .expect("the turn saves its prompt once the change applied")
        .map(|prompted| Some(prompted.response.turn));

    let seen: Vec<_> = session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::OptionsChanged { options } => {
                Some(Seen::Options(options.permission_mode.current))
            }
            wire::SessionEvent::UserMessage { .. } => Some(Seen::Prompt),
            _ => None,
        })
        .collect();
    // The turn's model call waits for a cancel: end it before the test does.
    session.cancel_turn();
    let _ended = timeout(TEST_BUDGET, session.engine.lock())
        .await
        .expect("the cancelled turn lets go of the runtime");
    assert_eq!(
        (queued, started, changed, prompted, seen),
        (
            Some(Hold::Configuring {
                queued: NonZeroUsize::MIN,
                switch: None,
            }),
            JobState::Running,
            Ok(wire::PermissionMode::Plan),
            // The prompt answers with the turn its job recorded.
            Ok(turn),
            vec![Seen::Options(wire::PermissionMode::Plan), Seen::Prompt],
        )
    );
}

// Covers: the daemon's stop answers a change still queued on the runtime
// `DaemonStopping` and frees its part of the session's hold, rather than
// keeping the request, and so the daemon, waiting on a turn that may
// outlive the stop's drain.
// Owner: daemon session settings.
#[tokio::test]
async fn the_stop_answers_a_queued_change() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    let _turn = session.engine.try_lock().unwrap();
    let configure = sessions.configure(plan_mode(&session));
    tokio::pin!(configure);
    assert!(futures_util::poll!(configure.as_mut()).is_pending());

    sessions.begin_stop(rho_protocol::DetachReason::DaemonStopping);
    let answered = timeout(TEST_BUDGET, configure)
        .await
        .expect("the stop answers the change")
        .map(|_| ());

    assert_eq!((answered, session.turn().hold), (Err(stopping()), None));
}

// Covers: while a switch to another runtime is queued, which unloads the
// session, a prompt or another change, a second switch's included, is
// refused busy rather than queued behind it to be cancelled; once the
// switch is done with the session, a change counted ahead of it still holds
// the session, now without the switch's refusal, and applies.
// Owner: daemon session settings.
#[tokio::test]
async fn nothing_queues_behind_a_switch_to_another_runtime() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    let previous_turn = session.engine.try_lock().unwrap();
    let ahead = sessions.configure(plan_mode(&session));
    tokio::pin!(ahead);
    assert!(futures_util::poll!(ahead.as_mut()).is_pending());
    let switch = Held::switch(&session, &mut session.turn()).unwrap();

    let configured = timeout(TEST_BUDGET, sessions.configure(plan_mode(&session)))
        .await
        .expect("the change is answered, not queued")
        .map(|_| ())
        .map_err(|error| error.code);
    let prompt = sessions.prompt(SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text {
            text: "hello".into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: None,
        grant: None,
    });
    let prompted = timeout(TEST_BUDGET, prompt)
        .await
        .expect("the prompt is answered, not started")
        .map(|_| ())
        .map_err(|error| error.code);
    drop(switch);
    let after = session.turn().hold;
    drop(previous_turn);
    let ahead = timeout(TEST_BUDGET, ahead)
        .await
        .expect("the change ahead applies")
        .map(|_| ())
        .map_err(|error| error.code);

    let busy = Err(wire::ErrorCode::SessionBusy.code());
    assert_eq!(
        (configured, prompted, after, ahead),
        (
            busy,
            busy,
            Some(Hold::Configuring {
                queued: NonZeroUsize::MIN,
                switch: None
            }),
            Ok(())
        )
    );
}

// Covers: a turn the daemon starts while a switch to another runtime is
// queued, for a result or a turn a restart cut short, still starts, rather
// than leaving that work undone, and the switch refuses to move past it
// rather than unload the session under it. The session has a reply to hand
// off, so only that refusal answers before the handoff would run.
// Owner: daemon session settings.
#[tokio::test]
async fn a_switch_refuses_to_move_past_a_turn_the_daemon_starts_behind_it() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let replied = ScriptedProvider::new(model("rho"), [answer("done")]);
    let session = answered_session(&sessions, &root, replied).await;
    let previous_turn = session.engine.try_lock().unwrap();
    let switch = sessions.configure(SessionConfigureParams {
        session: session_to_wire(session.id.clone()),
        change: SessionChange::Model {
            model: wire::ModelRef {
                provider: "antigravity".into(),
                model: "gemini-3-pro".into(),
            },
            auth: None,
            setup: false,
        },
    });
    tokio::pin!(switch);
    assert!(futures_util::poll!(switch.as_mut()).is_pending());

    let with = OpenWith {
        environment: session.environment.current(),
        setup: wire::SessionSetup::default(),
        grant: sessions.jobs.grant_of(&session.job).unwrap(),
    };
    let started = matches!(
        sessions.start_turn(
            &session,
            &mut session.turn(),
            &with,
            /*key*/ None,
            /*limit*/ None,
            Some(rho_protocol::PromptedBy::Person)
        ),
        Ok(Entered::Started(_))
    );
    drop(previous_turn);
    let switched = timeout(TEST_BUDGET, switch)
        .await
        .expect("the switch is answered")
        .map(|_| ())
        .map_err(|error| error.code);

    assert_eq!(
        (started, switched),
        (true, Err(wire::ErrorCode::InvalidParams.code()))
    );
}

// Covers: context a client adds between turns reaches the model's history
// as sent and joins the transcript a later attach replays as the row that
// displays it, though no turn ran to save it; it is no settings change, so
// the session goes on following the config; empty context is refused.
// Owner: daemon session settings.
#[tokio::test]
async fn added_context_reaches_the_model_and_a_later_replay() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    let context = |text: &str| SessionConfigureParams {
        session: session_to_wire(session.id.clone()),
        change: SessionChange::Context {
            text: text.into(),
            display: "remembered in AGENTS.md".into(),
        },
    };

    let refused = sessions
        .configure(context("  "))
        .await
        .map(|_| ())
        .map_err(|error| error.code);
    let added = sessions
        .configure(context("Apply it: be brief"))
        .await
        .map(|_| ());

    let replayed: Vec<_> = session
        .feed
        .reset_replay_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::UserMessage { content, .. } => Some(content),
            _ => None,
        })
        .collect();
    let runtime = session.engine.try_lock().unwrap();
    let runtime = runtime.as_ref().unwrap().as_rho().unwrap();
    let read_by_model = runtime
        .history_for_tests()
        .contains(&rho_sdk::model::Message::user_text("Apply it: be brief"));
    let follows_config = !runtime.keeps_settings_for_tests();
    assert_eq!(
        (refused, added, replayed, read_by_model, follows_config),
        (
            Err(wire::ErrorCode::InvalidParams.code()),
            Ok(()),
            vec![vec![ContentBlock::Text {
                text: "remembered in AGENTS.md".into(),
            }]],
            true,
            true,
        )
    );
}

// Covers: a directory a client adds between turns joins the session's
// scope, which its options report; clients attached now are told, and a
// later attach replays the row that says so. A relative path, and a
// directory the workspace already reaches, are refused.
// Owner: daemon session settings.
#[tokio::test]
async fn an_added_directory_joins_the_sessions_scope() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (outside, inside) = (TempDir::new().unwrap(), root.path().join("inside"));
    std::fs::create_dir(&inside).unwrap();
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    let add = |path: &std::path::Path| SessionConfigureParams {
        session: session_to_wire(session.id.clone()),
        change: SessionChange::AddDirectory { path: path.into() },
    };
    let code = |answer: Result<wire::SessionConfigureResponse, wire::RpcError>| {
        answer.map(|_| ()).map_err(|error| error.code)
    };

    let relative = code(sessions.configure(add("elsewhere".as_ref())).await);
    let covered = code(
        sessions
            .configure(add(&inside.canonicalize().unwrap()))
            .await,
    );
    let added = sessions
        .configure(add(outside.path()))
        .await
        .map(|added| added.options.added_dirs);

    let dir = outside.path().canonicalize().unwrap();
    let told: Vec<_> = session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::Notice { text } => Some(text),
            _ => None,
        })
        .collect();
    let replayed = session
        .feed
        .reset_replay_for_tests()
        .into_iter()
        .filter(|event| matches!(event, wire::SessionEvent::UserMessage { .. }))
        .count();
    let invalid = wire::ErrorCode::InvalidParams.code();
    assert_eq!(
        (relative, covered, added, told, replayed),
        (
            Err(invalid),
            Err(invalid),
            Ok(vec![dir.clone()]),
            vec![format!("added directory {}", crate::paths::display(&dir))],
            1,
        )
    );
}

// Covers: a model change sent to follow a `/compact` applies only when the
// session's current or last prompted turn compacted; after no compaction, or
// one an earlier turn ran, it is dropped and the session keeps its model,
// one of another runtime's too, which would switch the session to it. The
// change names a model no catalog lists, or a switch the session cannot
// make, so applying it is refused and dropping it answers with the options
// as they were.
// Owner: daemon session settings.
#[tokio::test]
async fn a_model_change_after_compaction_waits_for_the_last_turn_to_compact() {
    let refused = Err(wire::ErrorCode::InvalidParams.code());
    let cases = [
        ("no compaction", "openai", None, Ok(())),
        ("the last turn compacted", "openai", Some(1), refused),
        ("an earlier turn compacted", "openai", Some(0), Ok(())),
        ("a switch after no compaction", "antigravity", None, Ok(())),
        ("a switch after compacting", "antigravity", Some(1), refused),
    ];
    for (name, provider, compacted_prompt, expected) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = new_sessions(&home);
        let session = load(&sessions, &root, Load::Saved).await;
        {
            let mut turn = session.turn();
            turn.prompts = 1;
            turn.compacted_prompt = compacted_prompt;
        }

        let answered = sessions
            .configure(SessionConfigureParams {
                session: session_to_wire(session.id.clone()),
                change: SessionChange::ModelAfterCompaction {
                    model: wire::ModelRef {
                        provider: provider.into(),
                        model: "no-such-model".into(),
                    },
                    auth: None,
                },
            })
            .await
            .map(|_| ())
            .map_err(|error| error.code);

        assert_eq!(answered, expected, "{name}");
    }
}

// Covers: each part of what a person chooses for the sessions a session
// starts is set and cleared on its own, each change told to clients, and
// clearing it again tells nothing; an unknown mode, and auto while the
// config has no classifier model, which every session started in it would
// fail to open with, are refused and leave the choice as it was. Another
// runtime is chosen with one of the models it lists, a model it does not
// list or of another runtime is refused, and rho's runtime is reported as
// no runtime; an unknown reasoning level is refused. None of it changes the
// session's own settings, which go on following the config.
// Owner: daemon session settings.
#[tokio::test]
async fn each_part_of_the_started_sessions_choice_changes_on_its_own() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Saved).await;
    // The one model the session surely runs: its own.
    let model = {
        let runtime = session.engine.try_lock().unwrap();
        let current = runtime.as_ref().unwrap().as_rho().unwrap().current_model();
        wire::ModelRef {
            provider: current.provider,
            model: current.model,
        }
    };
    let configure = |change| SessionConfigureParams {
        session: session_to_wire(session.id.clone()),
        change,
    };
    let mode = |mode| configure(SessionChange::StartedSessionPermissionMode { mode });
    let on = |runtime, model| configure(SessionChange::StartedSessionRuntime { runtime, model });
    let reason = |level| configure(SessionChange::StartedSessionReasoning { level });
    let high = Some(wire::ReasoningLevel::High);
    let claude = |model: &str| wire::ModelRef {
        provider: "claude-code".to_owned(),
        model: model.to_owned(),
    };
    let invalid = Err(wire::ErrorCode::InvalidParams.code());
    // Each change, with how the daemon answers it.
    let changes = [
        (mode(Some(wire::PermissionMode::Plan)), Ok(())),
        (
            configure(SessionChange::StartedSessionModel {
                model: Some(model.clone()),
            }),
            Ok(()),
        ),
        (
            on(wire::AgentRuntime::ClaudeCli, Some(claude("opus"))),
            Ok(()),
        ),
        (
            on(
                wire::AgentRuntime::ClaudeCli,
                Some(claude("claude-unlisted")),
            ),
            invalid,
        ),
        (
            on(wire::AgentRuntime::ClaudeCli, Some(model.clone())),
            invalid,
        ),
        (on(wire::AgentRuntime::Unknown, None), invalid),
        (on(wire::AgentRuntime::Rho, Some(model.clone())), Ok(())),
        (reason(high), Ok(())),
        (reason(Some(wire::ReasoningLevel::Unknown)), invalid),
        (mode(Some(wire::PermissionMode::Unknown)), invalid),
        (mode(Some(wire::PermissionMode::Auto)), invalid),
        (mode(None), Ok(())),
        (reason(None), Ok(())),
        (mode(None), Ok(())),
    ];
    let expected: Vec<_> = changes.iter().map(|(_, answer)| *answer).collect();

    let mut answered = Vec::new();
    for (change, _) in changes {
        let answer = sessions.configure(change).await;
        answered.push(answer.map(|_| ()).map_err(|error| error.code));
    }
    let told: Vec<_> = session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::StartedSessionDefaults(defaults) => Some(defaults),
            _ => None,
        })
        .collect();
    let follows_config = !session
        .engine
        .try_lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .as_rho()
        .unwrap()
        .keeps_settings_for_tests();
    let chosen = |permission_mode, runtime, model, reasoning| wire::StartedSessionDefaults {
        permission_mode,
        runtime,
        model,
        reasoning,
    };
    let plan = Some(wire::PermissionMode::Plan);
    let claude_code = Some(wire::AgentRuntime::ClaudeCli);
    assert_eq!(
        (answered, told, follows_config),
        (
            expected,
            vec![
                chosen(plan, None, None, None),
                chosen(plan, None, Some(model.clone()), None),
                chosen(plan, claude_code, Some(claude("opus")), None),
                chosen(plan, None, Some(model.clone()), None),
                chosen(plan, None, Some(model.clone()), high),
                chosen(None, None, Some(model.clone()), high),
                chosen(None, None, Some(model), None),
            ],
            true,
        )
    );
}

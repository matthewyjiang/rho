use std::{path::PathBuf, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, SessionChange, SessionConfigureParams};
use rho_sdk::ReasoningLevel;
use tempfile::TempDir;

use crate::app::daemon_host::{
    jobs::{JobRecord, JobRegistry, JobStore},
    sessions::{
        configure::{set_up_new_session, NewModel},
        options::started_session_defaults,
        test_sessions::{load, load_started, Load},
        Sessions,
    },
    wire::session_to_wire,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::{app::session_options::reasoning_to_wire, config::Config};

/// A daemon's sessions with nothing loaded, recording jobs under `home`.
fn new_sessions(home: &TempDir) -> Arc<Sessions> {
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    )
}

// Covers: a session started under a lead takes the choice of the nearest
// session a person opened: the lead's own when the lead starts it, and the
// lead's too when a subagent of the lead does, naming its own session,
// which the daemon never loads, as the parent. Otherwise the lead's model
// could start a looser session through a subagent.
// Owner: daemon session new.
#[tokio::test]
async fn a_session_a_subagent_starts_takes_its_leads_choice() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let lead = load(&sessions, &root, Load::Saved).await;
    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(lead.id.clone()),
            change: SessionChange::StartedSessionPermissionMode {
                mode: Some(wire::PermissionMode::Plan),
            },
        })
        .await
        .unwrap();
    // A subagent run of the lead's turn, under way, writing its own session.
    let subagent = rho_sdk::SessionId::new();
    sessions
        .jobs
        .register(JobRecord::new_subagent(
            lead.job.clone(),
            PathBuf::from("/work"),
            Some(subagent.clone()),
            "run".into(),
            /*worktree*/ None,
        ))
        .unwrap();

    let mut chosen = Vec::new();
    for parent in [&lead.id, &subagent] {
        let writer = sessions.job_writing(parent);
        let choosing = sessions
            .choosing_session(parent, writer.as_ref())
            .await
            .unwrap();
        let choice = sessions.chosen_by(&choosing).await.unwrap().unwrap();
        let linked = sessions
            .linked_child_mode(&session_to_wire(parent.clone()))
            .await
            .unwrap();
        assert_eq!(
            linked.map(wire::PermissionMode::from),
            choice.permission_mode
        );
        chosen.push((choosing.id, choice));
    }

    let leads = (
        lead.id.clone(),
        wire::StartedSessionDefaults {
            permission_mode: Some(wire::PermissionMode::Plan),
            runtime: None,
            model: None,
            reasoning: None,
        },
    );
    assert_eq!(chosen, vec![leads.clone(), leads]);
}

// Covers: deleting the starter during worktree setup must not turn a
// stale opening choice into the permanent choice for a new subtree.
// Owner: follower admission after worktree setup.
#[tokio::test]
async fn admission_refuses_a_starter_deleted_after_choice_resolution() {
    let Some(home) = super::super::test_sessions::isolated_delete_home() else {
        return;
    };
    let root = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
    let id = rho_sdk::SessionId::new();
    super::StoredSession::create_with_id_in_root_for_test(
        &home.join("sessions"),
        root.path(),
        id.as_str(),
    )
    .unwrap();
    let owner = super::owning_session(id.clone()).unwrap();
    assert_ne!(owner.owner, super::Owner::Missing);
    sessions.chosen_by(&owner).await.unwrap().unwrap();
    let _opening = sessions.choices.opening.read().await;
    let (job, mut opened) = super::super::test_sessions::opened_unadded(
        &sessions,
        &root,
        Load::Unsaved,
        Arc::new(rho_sessions::app::session_runtime::HangUntilCancel),
        /*parent*/ None,
    )
    .await;
    opened.local_starter = Some(super::super::choices::LocalStarter::New(id.clone()));
    // An independent store caller takes no daemon locks.
    assert!(matches!(
        super::StoredSession::delete_exact(id.as_str(), Default::default()).unwrap(),
        rho_sessions::session::ExactDelete::Deleted(_)
    ));
    let result = sessions
        .add(
            super::SessionJobRecord::Register(job),
            opened,
            super::FirstTurn::Daemon,
        )
        .await;
    assert_eq!(
        result.err().and_then(|error| error.error_code()),
        Some(wire::ErrorCode::SessionOpenFailed)
    );
}

// Covers: after opening but before registration the starter can tighten,
// clear or lose its mode. A grant can already make the new session safe.
// Owner: daemon session admission, shared by both kinds of engine.
#[tokio::test]
async fn admission_rechecks_the_mode_before_registering_a_follower() {
    use rho_other_agents::grant_limits::ModeCap;
    use rho_other_agents::permission::PermissionMode::Supervised;

    let refused = Err(Some(wire::ErrorCode::SessionOpenFailed));
    let supervised = r#"{"permission_mode":"supervised"}"#;
    let explicit = Some(rho_other_agents::permission::PermissionMode::Bypass);
    for (record, asked, cap, expected) in [
        (supervised, None, None, refused),
        ("{}", None, None, refused),
        ("unreadable", None, None, refused),
        (supervised, None, Some(ModeCap(Supervised)), Ok(())),
        (supervised, explicit, None, Ok(())),
        ("unreadable", explicit, None, refused),
    ] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = new_sessions(&home);
        let lead = load(&sessions, &root, Load::Saved).await;
        let (mut job, mut opened) = super::super::test_sessions::opened_unadded(
            &sessions,
            &root,
            Load::Unsaved,
            Arc::new(rho_sessions::app::session_runtime::HangUntilCancel),
            Some(&lead.job),
        )
        .await;
        job.grant.scope.max_mode = cap;
        opened.config.permission_mode = rho_other_agents::permission::PermissionMode::Bypass;
        opened
            .engine
            .as_rho_mut()
            .unwrap()
            .set_permission_mode(opened.config.permission_mode, &opened.config)
            .await
            .unwrap();
        if asked.is_some() {
            opened.local_starter = Some(super::super::choices::LocalStarter::Explicit(
                lead.id.clone(),
            ));
        }
        let choice = wire::StartedSessionDefaults {
            permission_mode: Some(wire::PermissionMode::Bypass),
            ..Default::default()
        };
        let child = opened.engine.session_id().clone();
        set_up_new_session(
            opened.engine.as_rho_mut().unwrap(),
            &opened.config,
            Some((&lead.id, choice)),
            NewModel::Chosen,
            asked,
        )
        .await
        .unwrap();
        std::fs::write(
            home.path().join("config.toml"),
            r#"[behavior]
permission_mode = "supervised"
"#,
        )
        .unwrap();
        lead.engine
            .try_lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .as_rho_mut()
            .unwrap()
            .reopen_with_started_sessions_record_for_tests(record);
        let result = sessions
            .add(
                super::SessionJobRecord::Register(job),
                opened,
                super::FirstTurn::Daemon,
            )
            .await
            .map(|session| {
                // The accepted capped start is not in its final mode yet.
                // Refreshing its copy cannot persist that opening mode.
                let engine = session.engine.try_lock().unwrap();
                let runtime = engine.as_ref().unwrap().as_rho().unwrap();
                assert!(runtime.saved_file().is_none());
            })
            .map_err(|error| error.error_code());
        assert_eq!(result, expected, "{record} under {cap:?}");
        assert_eq!(sessions.loaded().contains_key(&child), expected.is_ok());
    }
}

// Covers: concurrent edits must freeze one entire inherited choice, and
// removing that override must resume live delivery through an open child.
// Owner: the daemon's start and configure boundary.
#[tokio::test]
async fn an_override_pins_the_whole_choice_until_removed() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let lead = load(&sessions, &root, Load::Saved).await;
    let child = load_started(&sessions, &root, &lead).await;
    let worker = load_started(&sessions, &root, &child).await;
    let edit = |id: &rho_sdk::SessionId, change| {
        sessions.configure(SessionConfigureParams {
            session: session_to_wire(id.clone()),
            change,
        })
    };
    let mode = |mode| SessionChange::StartedSessionPermissionMode { mode: Some(mode) };
    edit(&lead.id, mode(wire::PermissionMode::Plan))
        .await
        .unwrap();
    let high = Some(wire::ReasoningLevel::High);
    let claude = wire::AgentRuntime::ClaudeCli;
    tokio::try_join!(
        edit(
            &child.id,
            SessionChange::StartedSessionReasoning { level: high }
        ),
        edit(
            &child.id,
            SessionChange::StartedSessionRuntime {
                runtime: claude,
                model: None
            }
        )
    )
    .unwrap();
    edit(&lead.id, mode(wire::PermissionMode::Bypass))
        .await
        .unwrap();
    let pinned = wire::StartedSessionDefaults {
        permission_mode: Some(wire::PermissionMode::Plan),
        runtime: Some(claude),
        reasoning: high,
        model: None,
    };
    assert_eq!(
        sessions
            .resolve_start(&worker.id, /*cwd*/ None)
            .await
            .unwrap(),
        Some(pinned)
    );
    let inherit = |id: &rho_sdk::SessionId| {
        sessions.inherit_started_sessions(wire::SessionStartedInheritParams {
            session: session_to_wire(id.clone()),
        })
    };
    assert_eq!(
        inherit(&lead.id).await.unwrap_err().error_code(),
        Some(wire::ErrorCode::InvalidParams)
    );
    inherit(&child.id).await.unwrap();
    let restored = wire::StartedSessionDefaults {
        permission_mode: Some(wire::PermissionMode::Bypass),
        ..Default::default()
    };
    assert_eq!(
        sessions
            .resolve_start(&worker.id, /*cwd*/ None)
            .await
            .unwrap(),
        Some(restored.clone())
    );
    let events = worker.feed.buffered_for_tests();
    assert_eq!(
        &events[events.len() - 2..],
        &[
            wire::SessionEvent::StartedSessionDefaults(restored),
            wire::SessionEvent::StartedSessionsSource(wire::StartedSessionsSource::new(
                Some(session_to_wire(lead.id.clone())),
                /*overridden*/ false
            )),
        ]
    );
}

// Covers: editing a rewound session must not move the leaf, add history,
// or let a later checkpoint revive an older copy of child settings.
// Owner: runtime persistence through the daemon's settings path.
#[tokio::test]
async fn child_settings_do_not_commit_another_tree_node() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let session = load(&sessions, &root, Load::Unsaved).await;
    let edit = |mode| {
        sessions.configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: SessionChange::StartedSessionPermissionMode { mode },
        })
    };
    edit(Some(wire::PermissionMode::Plan)).await.unwrap();
    let mut engine = session.engine.lock().await;
    let runtime = engine.as_mut().unwrap().as_rho_mut().unwrap();
    let file = runtime.saved_file().unwrap().clone();
    let first = file.tree_facts().unwrap().active_leaf_id.unwrap();
    runtime.save_state().unwrap();
    file.set_leaf(&first).unwrap();
    let before = file.tree_facts().unwrap();
    edit(None).await.unwrap();
    assert_eq!(file.tree_facts().unwrap(), before);
    assert_eq!(
        runtime.saved_started_sessions_record_for_tests().as_deref(),
        Some("{}")
    );
    runtime.save_state().unwrap();
    assert_eq!(
        runtime.saved_started_sessions_record_for_tests().as_deref(),
        Some("{}")
    );
}

// Covers: a choice for the sessions a session starts that this rho cannot
// use, a mode a newer rho named, a field it added, or a record it cannot
// read at all, fails every session started under it rather than open it on
// the config's, which may be looser, and a save keeps the record byte for
// byte, model included, so a rho that reads it still finds it.
// Owner: daemon session new.
#[tokio::test]
async fn a_saved_choice_this_rho_cannot_use_refuses_new_and_survives_a_save() {
    let saved = [
        r#"{"permission_mode":"paranoid"}"#,
        r#"{"permission_mode":{"name":"plan"},"model":{"provider":"openai","model":"gpt-5"}}"#,
        r#"{"permission_mode":"plan","sandbox":"strict"}"#,
        "[]",
    ];
    let mut outcomes = Vec::new();
    for record in saved {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = new_sessions(&home);
        let choosing = load(&sessions, &root, Load::Saved).await;
        let started = load(&sessions, &root, Load::Unsaved).await;
        let mut choosing_runtime = choosing.engine.try_lock().unwrap();
        let choosing_runtime = choosing_runtime.as_mut().unwrap().as_rho_mut().unwrap();
        let mut started_runtime = started.engine.try_lock().unwrap();
        choosing_runtime.reopen_with_started_sessions_record_for_tests(record);

        let chosen = started_session_defaults(&choosing_runtime.choice_editor().read().local());
        let opened = set_up_new_session(
            started_runtime.as_mut().unwrap().as_rho_mut().unwrap(),
            &Config::default(),
            Some((&choosing.id, chosen)),
            NewModel::Chosen,
            /*asked*/ None,
        )
        .await
        .map_err(|error| error.code);
        choosing_runtime.save_state().unwrap();
        outcomes.push((
            opened,
            choosing_runtime.saved_started_sessions_record_for_tests(),
        ));
    }

    let refused = Err(wire::ErrorCode::SessionOpenFailed.code());
    assert_eq!(
        outcomes,
        saved
            .map(|record| (refused, Some(record.to_owned())))
            .to_vec()
    );
}

// Covers: a chosen reasoning level runs a new session on rho's loop at it,
// whatever runtime the choice names, but not one on its starter's model,
// which reasons as its starter does; either way the session keeps the level
// for the sessions it starts.
// Owner: daemon session new.
#[tokio::test]
async fn a_chosen_level_applies_unless_the_session_reasons_as_its_starter() {
    let opus = wire::ModelRef {
        provider: "claude-code".to_owned(),
        model: "opus".to_owned(),
    };
    let cases = [
        ("rho's loop", None, None, NewModel::Chosen, true),
        (
            "another runtime",
            Some(wire::AgentRuntime::ClaudeCli),
            Some(opus),
            NewModel::Chosen,
            true,
        ),
        ("its starter's model", None, None, NewModel::Starters, false),
    ];
    let mut ran = Vec::new();
    let mut expected = Vec::new();
    for (case, on, model, new_model, applies) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = new_sessions(&home);
        let choosing = load(&sessions, &root, Load::Saved).await;
        let started = load(&sessions, &root, Load::Unsaved).await;
        let mut runtime = started.engine.try_lock().unwrap();
        let runtime = runtime.as_mut().unwrap().as_rho_mut().unwrap();
        let before = runtime.reasoning_level();
        // A level the session does not run at already.
        let level = match before {
            ReasoningLevel::High => ReasoningLevel::Low,
            _ => ReasoningLevel::High,
        };
        let chosen = wire::StartedSessionDefaults {
            permission_mode: None,
            runtime: on,
            model,
            reasoning: Some(reasoning_to_wire(level)),
        };

        set_up_new_session(
            runtime,
            &Config::default(),
            Some((&choosing.id, chosen)),
            new_model,
            /*asked*/ None,
        )
        .await
        .unwrap();
        let kept = started_session_defaults(&runtime.choice_editor().read().local()).reasoning;
        ran.push((case, runtime.reasoning_level(), kept));
        let runs_at = if applies { level } else { before };
        expected.push((case, runs_at, Some(reasoning_to_wire(level))));
    }
    assert_eq!(ran, expected);
}

// Covers: every session a linked machine opens waits for the agent budget,
// whatever starter it names, a machine with no session or none at all
// included, so a linked machine never runs past this machine's budget, and
// so does every session a trigger opens, with a parent or not; a client's
// only when it names a parent here.
// Owner: daemon session admission.
#[test]
fn every_session_nobody_here_waits_at_shares_the_agent_budget() {
    use super::{Admission, Opener, RemoteStarter};

    let machine = wire::MachineStarter::new(
        wire::DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap(),
        Some("grok".to_owned()),
    );
    let admitted = [
        Opener::LinkedMachine(RemoteStarter::Machine(machine)),
        Opener::LinkedMachine(RemoteStarter::Unnamed),
        Opener::Trigger,
        Opener::ApprovedWork,
        Opener::Client,
    ]
    .map(|opener| [false, true].map(|parented| opener.admission(parented)));

    assert_eq!(
        admitted,
        [
            [Admission::SharedBudget, Admission::SharedBudget],
            [Admission::SharedBudget, Admission::SharedBudget],
            [Admission::SharedBudget, Admission::SharedBudget],
            [Admission::SharedBudget, Admission::SharedBudget],
            [Admission::Immediate, Admission::SharedBudget],
        ]
    );
}

// Covers: a session whose opening waits for something else as the daemon
// begins to stop is refused before it opens, which can take many seconds and
// holds the stop. Its folder that is not there tells: opening finds it.
// Owner: daemon session new.
#[tokio::test]
async fn a_session_that_waits_as_the_daemon_stops_is_not_opened() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = new_sessions(&home);
    let starter = load(&sessions, &root, Load::Saved).await;
    let query = || {
        let setup = wire::SessionSetup {
            additional_directories: vec![root.path().join("missing")],
            ..Default::default()
        };
        let params = wire::SessionNewParams {
            cwd: root.path().to_path_buf(),
            environment: Default::default(),
            agent: None,
            setup,
            parent: Some(session_to_wire(starter.id.clone())),
            grant: None,
            worktree: false,
        };
        wire::SessionNewQuery::new(params, /*runtime*/ None)
    };
    let code = |opened: Result<wire::SessionNewResponse, wire::RpcError>| {
        opened.err().and_then(|error| error.error_code())
    };
    let opened = code(sessions.open_new(query()).await);

    let choosing = sessions.choices.opening.write().await;
    let (waited, ()) = tokio::join!(sessions.open_new(query()), async {
        // It counts itself in the same step as it finds no stop.
        assert_eq!(sessions.being_opened(), 1);
        sessions.begin_stop(wire::DetachReason::DaemonStopping);
        drop(choosing);
    });

    assert_eq!(
        (opened, code(waited)),
        (
            Some(wire::ErrorCode::InvalidParams),
            Some(wire::ErrorCode::DaemonStopping)
        )
    );
}

use pretty_assertions::assert_eq;

use super::{SubagentManager, SubagentTaskIdentity};
use crate::session::tree::SubagentLink;

// Covers: terminal status includes unconsumed findings and marks those exact
// queued notices consumed; later notices and explicit acknowledgements survive.
// Owner: delegated manager and its shared notice receipts.
#[test]
fn terminal_observation_reconciles_notices_and_cannot_be_undone_by_restore() {
    let root = tempfile::tempdir().unwrap();
    let manager = SubagentManager::new(
        crate::tools::sdk_registry::test_host(),
        crate::config::Config::default(),
        root.path().join("config.toml"),
        root.path().to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    );
    manager.insert_completed_status_for_test(
        "abc123",
        "session",
        rho_other_agents::subagent::RunStatus {
            state: rho_other_agents::subagent::RunState::Ok,
            ..Default::default()
        },
    );
    let bridge = manager.executor.notices();
    let (mut receiver, permits) = bridge.bind_parent();
    let notice = super::SubagentNotice {
        run_id: "abc123".into(),
        agent_id: "fixture".into(),
        parent_session_id: rho_sdk::SessionId::from_string("session").unwrap(),
        message: "substantive finding before completion".into(),
        delivery: crate::app::subagent_messaging::NoticeDelivery::NextTurn,
        acknowledged: Default::default(),
    };
    bridge.post(notice.clone()).unwrap();
    let queued = receiver.try_recv().unwrap();
    let reserved = manager.take_notifications("session");
    let snapshot = manager.observe("abc123").unwrap();
    assert_eq!(snapshot.prior_notices, vec![notice.message.clone()]);
    assert!(queued.is_acknowledged());
    manager.restore_notifications(&reserved);
    assert!(manager.take_notifications("session").is_empty());
    // Same text, new receipt: do not confuse a late arrival with an earlier ack.
    let late = super::SubagentNotice {
        acknowledged: Default::default(),
        ..notice
    };
    bridge.post(late.clone()).unwrap();
    assert!(!receiver.try_recv().unwrap().is_acknowledged());
    permits.release_notice(&queued);
    assert_eq!(bridge.pending_for_run("abc123"), vec![late.clone()]);
    permits.release_notice(&late);
    assert!(bridge.pending_for_run("abc123").is_empty());
}

// Covers: generated task titles take precedence, while blank/absent titles
// fall back without observing or consuming a completed result.
// Owner: delegated-run identity policy; PTY coverage exercises only the fallback.
#[test]
fn task_identity_prefers_nonblank_generated_titles() {
    let root = tempfile::tempdir().unwrap();
    let manager = SubagentManager::new(
        crate::tools::sdk_registry::test_host(),
        crate::config::Config::default(),
        root.path().join("config.toml"),
        root.path().to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    );
    for (title, fallback, expected) in [
        (
            Some("Generated title"),
            Some("Prompt line"),
            "Generated title",
        ),
        (Some(""), Some("Prompt line"), "Prompt line"),
        (Some(" \n\t"), Some("Prompt line"), "Prompt line"),
        (None, Some("Prompt line"), "Prompt line"),
        (None, None, "Delegated task"),
    ] {
        manager.insert_completed_status_for_test(
            "abc123",
            "session",
            rho_other_agents::subagent::RunStatus {
                state: rho_other_agents::subagent::RunState::Ok,
                title: title.map(str::to_owned),
                ..Default::default()
            },
        );
        manager
            .inner
            .lock()
            .unwrap()
            .get_mut("abc123")
            .unwrap()
            .task_fallback = fallback.map(str::to_owned);
        assert_eq!(
            manager.task_identity("abc123"),
            Some(SubagentTaskIdentity {
                run_id: "abc123".into(),
                agent_id: "fixture".into(),
                task: expected.into(),
                session: None,
            })
        );
        assert!(manager.inner.lock().unwrap()["abc123"]
            .delivery
            .is_waiting());
    }
    assert_eq!(manager.task_identity("def456"), None);
}

// Covers: an `agent` call names the run it started for the bound parent
// session, none when a provider reused the call's id for another run, and
// none started for another session, rather than a run that is not its own.
// Owner: delegated manager's call-to-run record.
#[test]
fn a_call_names_its_run_only_when_it_started_one() {
    let root = tempfile::tempdir().unwrap();
    let manager = SubagentManager::new(
        crate::tools::sdk_registry::test_host(),
        crate::config::Config::default(),
        root.path().join("config.toml"),
        root.path().to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    );
    manager.bind_parent_session(
        "session",
        /*storage*/ None,
        crate::session::SessionPersistence::Saved,
    );
    for (run, session, call) in [
        ("run-a", "session", "call-1"),
        ("run-b", "session", "call-2"),
        ("run-c", "session", "call-2"),
        ("run-d", "other", "call-4"),
    ] {
        manager.insert_completed_status_for_test(
            run,
            session,
            rho_other_agents::subagent::RunStatus {
                state: rho_other_agents::subagent::RunState::Ok,
                title: Some(format!("Title of {run}")),
                ..Default::default()
            },
        );
        manager.record_starter(run, call);
    }

    assert_eq!(
        ["call-1", "call-2", "call-3", "call-4"].map(|call| manager.run_started_by(call)),
        [
            Some(SubagentLink {
                run: "run-a".into(),
                session: None,
                title: Some("Title of run-a".into()),
            }),
            None,
            None,
            None
        ]
    );
}

// Covers: an `agent` call links its run as the run showed when the call
// finished, so a title the run takes later does not change what the call,
// or the save of its result, shows.
// Owner: delegated manager's call-to-run record.
#[test]
fn a_call_keeps_the_title_its_run_showed_when_it_finished() {
    let root = tempfile::tempdir().unwrap();
    let manager = SubagentManager::new(
        crate::tools::sdk_registry::test_host(),
        crate::config::Config::default(),
        root.path().join("config.toml"),
        root.path().to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    );
    manager.bind_parent_session(
        "session",
        /*storage*/ None,
        crate::session::SessionPersistence::Saved,
    );
    let running = |title: &str| rho_other_agents::subagent::RunStatus {
        state: rho_other_agents::subagent::RunState::Running,
        title: Some(title.into()),
        ..Default::default()
    };
    let (status, status_rx) = tokio::sync::watch::channel(running("Fix the parser"));
    let (_completion, completion_rx) = tokio::sync::watch::channel(false);
    manager.insert_handle_for_test(
        "run",
        "session",
        crate::app::agent_executor::AgentRunHandle::controlled_for_test(
            status_rx,
            completion_rx,
            rho_tools::cancellation::RunCancellation::new(),
        ),
    );
    manager.record_starter("run", "call");
    status.send(running("Parser fixed")).unwrap();

    assert_eq!(
        manager.run_started_by("call"),
        Some(SubagentLink {
            run: "run".into(),
            session: None,
            title: Some("Fix the parser".into()),
        })
    );
}

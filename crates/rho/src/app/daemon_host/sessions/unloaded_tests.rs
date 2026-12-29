use std::{path::Path, sync::Arc};

use rho_protocol as wire;
use rho_sdk::{model::ModelIdentity, SessionId};
use tempfile::TempDir;
use tokio::time::timeout;

use super::{
    super::{
        locate::Located,
        test_sessions::{isolated_delete_home, TEST_BUDGET},
        Sessions,
    },
    Unloaded,
};
use crate::{
    agent::DEFAULT_AGENT_ID,
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            wire::session_to_wire,
        },
        pull_requests::ScriptedForge,
    },
    session::{PromptRow, SavedAgent, Session, SessionOrigin, SessionProvenance},
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::subagent::{write_status, RunStatus, RESULT_FILE_NAME};

fn sessions_in(home: &Path) -> Arc<Sessions> {
    let config = "[model]\nprovider = \"openai\"\nmodel = \"gpt-5\"\nauth = \"api-key\"\n";
    std::fs::write(home.join("config.toml"), config).unwrap();
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home).unwrap())),
        home,
        ScriptedForge::new(),
    )
}

/// A session of Rho's loop, saved in `workspace` with a prompt and `reply`.
fn saved(workspace: &TempDir, reply: &str, starter: Option<&SessionId>) -> (SessionId, u64) {
    let id = SessionId::new();
    let stored = Session::create_with_id(
        workspace.path(),
        id.as_str(),
        &SavedAgent::named(DEFAULT_AGENT_ID, "any"),
        SessionProvenance {
            started_by: starter.map(ToString::to_string),
            ..SessionOrigin::Daemon.into()
        },
    )
    .unwrap();
    let model = ModelIdentity::new("openai", "openai", "gpt-5");
    stored
        .save_engine_reply("hello", reply, model, PromptRow::Unsaved)
        .unwrap();
    (id, std::fs::metadata(stored.path()).unwrap().len())
}

/// What a read of unloaded session `id` replays of its child settings.
async fn child_settings(sessions: &Sessions, id: &SessionId) -> Vec<wire::SessionEvent> {
    let Located::Unloaded { reopening, .. } = sessions.locate(id).await else {
        panic!("the session is not loaded");
    };
    let Unloaded::Saved { feed, .. } = sessions.read_unloaded(&reopening).await.unwrap() else {
        panic!("a session of Rho's loop");
    };
    feed.reset_replay_for_tests()
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                wire::SessionEvent::StartedSessionDefaults(_)
                    | wire::SessionEvent::StartedSessionsSource(_)
            )
        })
        .collect()
}

// Covers: a read of an unloaded session holds up every other session's open
// and child settings, or waits for them, over its own file.
// Owner: daemon reads of unloaded sessions.
#[tokio::test]
async fn an_unloaded_sessions_own_file_is_read_without_the_child_settings_lock() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let workspace = TempDir::new().unwrap();
    let sessions = sessions_in(&home);
    let (id, _) = saved(&workspace, "hello", /*starter*/ None);
    let changing = sessions.choices.changes.lock().await;
    timeout(TEST_BUDGET, child_settings(&sessions, &id))
        .await
        .expect("a session nobody started reads while another's settings change");
    drop(changing);

    let runtime = AgentRuntime::ClaudeCli;
    let id = SessionId::new();
    let (stored, folder) = Session::create_on_agent(
        workspace.path(),
        id.as_str(),
        SavedAgent::named(runtime.session_agent().unwrap(), "any"),
        runtime,
        SessionOrigin::Daemon.into(),
        wire::PermissionMode::Plan,
    )
    .unwrap();
    let model = ModelIdentity::new("claude-code", "claude-code", "opus");
    stored.save_engine_prompt("hello", model).unwrap();
    drop(stored);
    std::fs::create_dir_all(&folder).unwrap();
    write_status(&folder.join(RESULT_FILE_NAME), &RunStatus::default()).unwrap();
    // A pipe: its read lasts until this test has written the choice.
    let choice = folder.join("started_sessions.json");
    let made = std::process::Command::new("mkfifo").arg(&choice).status();
    assert!(made.unwrap().success());
    let params = wire::SessionObserveParams {
        session: session_to_wire(id),
        after: None,
    };
    let observed = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move { sessions.observe(params.into()).await.map(drop) }
    });
    // Opens once the read has. A thread of its own, so a read that never
    // comes fails the test rather than hang it.
    let (opened, pipe) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = opened.send(std::fs::OpenOptions::new().write(true).open(choice));
    });
    let mut pipe = timeout(TEST_BUDGET, pipe).await.unwrap().unwrap().unwrap();
    let free = sessions.choices.changes.try_lock().is_ok();
    std::io::Write::write_all(&mut pipe, b"{}").unwrap();
    drop(pipe);
    timeout(TEST_BUDGET, observed)
        .await
        .expect("the choice is read once")
        .unwrap()
        .unwrap();
    assert!(free, "the lock is held while the session's choice is read");
}

// Counts the bytes in `/proc/self/io`.
#[cfg(target_os = "linux")]
mod linux {
    use pretty_assertions::assert_eq;
    use rho_protocol::{SessionChange, SessionConfigureParams};

    use super::{
        super::super::test_sessions::{load, Load},
        *,
    };

    fn bytes_read() -> u64 {
        let io = std::fs::read_to_string("/proc/self/io").unwrap();
        let read = io.lines().find_map(|line| line.strip_prefix("rchar: "));
        read.unwrap().parse().unwrap()
    }

    // Covers: showing a saved session the daemon has not loaded reads its file
    // a second time for its child settings, on every open and older page.
    // Owner: daemon reads of unloaded sessions.
    #[tokio::test]
    async fn an_unloaded_session_is_read_once_to_show_it() {
        let Some(home) = isolated_delete_home() else {
            return;
        };
        let (root, workspace) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let lead = load(&sessions, &root, Load::Saved).await;
        let mode = Some(wire::PermissionMode::Plan);
        sessions
            .configure(SessionConfigureParams {
                session: session_to_wire(lead.id.clone()),
                change: SessionChange::StartedSessionPermissionMode { mode },
            })
            .await
            .unwrap();
        // Far more than the rest of an open reads. A reply, as the index keeps
        // a copy of the prompt.
        let (id, size) = saved(&workspace, &"word ".repeat(2 << 20), Some(&lead.id));
        // The first read may index the file.
        child_settings(&sessions, &id).await;

        let before = bytes_read();
        let shown = child_settings(&sessions, &id).await;
        let read = bytes_read() - before;

        assert_eq!(
            shown,
            [
                wire::SessionEvent::StartedSessionDefaults(wire::StartedSessionDefaults {
                    permission_mode: mode,
                    ..Default::default()
                }),
                wire::SessionEvent::StartedSessionsSource(wire::StartedSessionsSource::new(
                    Some(session_to_wire(lead.id.clone())),
                    /*overridden*/ false,
                )),
            ]
        );
        assert_eq!(read / size, 1, "read {read} bytes of a {size} byte file");
    }
}

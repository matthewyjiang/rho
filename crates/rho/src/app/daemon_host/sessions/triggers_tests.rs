use pretty_assertions::assert_eq;
use rho_protocol::{ChildThreads, Trigger, TriggerHold, TriggerRunAnswer, TriggerTarget};
use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::{
            jobs::JobStore,
            sessions::test_sessions::{load, Load},
            wire::session_to_wire,
        },
        triggers::By,
    },
    workspace::ProjectTrusts,
};
use rho_other_agents::permission::PermissionMode;
use rho_pull_requests::ScriptedForge;

// Covers: a run opening its closed session before the clients are back, which
// takes the session from the one that had it; one never opened after that; and
// one that can't be opened lost without a word.
// Owner: daemon trigger loop.
#[tokio::test]
async fn a_run_opens_its_closed_session_once_clients_had_time_to_come_back() {
    const RECONNECT: Duration = Duration::from_secs(60);
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Waking).await;
    let id = session_to_wire(session.id.clone());
    let target = TriggerTarget::Session {
        session: id.clone(),
    };
    let triggers = sessions.triggers().clone();
    let trigger = Trigger::new("ci", "Look at it.", target);
    triggers.save(trigger, By::Person).await.unwrap();
    // Closed, and last opened by a client that takes no daemon turns, so
    // opening it fails at once.
    let setup = SessionSetup {
        child_threads: ChildThreads::Host,
        ..SessionSetup::default()
    };
    let opening =
        SavedOpening::of_setup(&setup, ProjectTrusts::UNTRUSTED, PermissionMode::Supervised);
    sessions.jobs.set_opening(&session.job, opening);
    sessions.loaded().remove(&session.id);

    tokio::time::pause();
    let just_before = Instant::now() + RECONNECT - Duration::from_secs(1);
    let daemon = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move { sessions.run_triggers(RECONNECT).await }
    });
    let waiting = TriggerRunAnswer::Waiting { session: Some(id) };
    assert_eq!(triggers.run("ci", None).await, Ok(waiting));
    let not_opened = async {
        loop {
            let changed = triggers.changed();
            let held = triggers.list().triggers.remove(0).held;
            if let Some(TriggerHold::NotOpened { message }) = held {
                return message;
            }
            changed.await;
        }
    };
    tokio::pin!(not_opened);
    let early = tokio::time::timeout_at(just_before, &mut not_opened).await;
    assert!(early.is_err(), "tried too early: {early:?}");
    let message = not_opened.await;
    assert_eq!(message, NotUnattended::TakesNoTurns.to_string());
    daemon.abort();
}

// Covers: the daemon that never runs the user's hook for a held trigger, or
// doesn't tell it where it listens, so that a `rho` in it looks elsewhere
// Owner: daemon trigger loop.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_users_hook_runs_when_a_trigger_is_held() {
    use rho_host_process::child_env::daemon_runtime_root;
    use tokio::io::{AsyncBufReadExt, BufReader};

    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let pipe = home.path().join("heard");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let hooks = format!(
        "version = 1\n\n[[hook]]\nid = \"held\"\non = \"trigger_held\"\ncommand = [\"/bin/sh\", \"-c\", \"cat > '{0}'; echo > '{0}'; echo dir=${{RHO_DAEMON_RUNTIME_DIR-unset}} > '{0}'\"]\ntimeout = \"60s\"\n",
        pipe.display()
    );
    std::fs::write(home.path().join("hooks.toml"), hooks).unwrap();
    let mut heard = tokio::net::unix::pipe::OpenOptions::new();
    // Also open to write, so that it doesn't end before the hook writes.
    let heard = heard.read_write(true).open_receiver(&pipe).unwrap();

    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let triggers = sessions.triggers().clone();
    let path = root.path().to_path_buf();
    let mut trigger = Trigger::new("ci", "Look at it.", TriggerTarget::Workspace { path });
    let lines = root.path().join("lines");
    std::fs::write(&lines, "one\n").unwrap();
    trigger.check = Some("cat lines".to_owned());
    triggers.save(trigger, By::Person).await.unwrap();
    std::fs::remove_file(lines).unwrap();
    let daemon = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move { sessions.run_triggers(Duration::ZERO).await }
    });
    assert!(triggers.run("ci", None).await.is_err());

    let mut lines = BufReader::new(heard).lines();
    let read = async { [lines.next_line().await, lines.next_line().await] };
    let [event, dir] = tokio::time::timeout(Duration::from_secs(60), read)
        .await
        .expect("the hook never ran")
        .map(|line| line.unwrap().unwrap());
    let listens = daemon_runtime_root(|key| std::env::var_os(key)).unwrap_or_default();
    assert_eq!(dir, format!("dir={}", listens.display()));
    let event: serde_json::Value = serde_json::from_str(&event).unwrap();
    assert_eq!(event["payload"]["held"]["kind"], "check_failed");
    daemon.abort();
}

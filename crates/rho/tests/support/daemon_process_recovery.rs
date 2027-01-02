//! Unix daemon process ownership across restart, crash and deliberate stop.

use std::{fs, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionDelete, SessionMarkMethod},
    BackgroundStatus, Client, DeleteWork, IdleWake, NewSessionMark, SessionDeleteParams, SessionId,
    SessionMarkParams, SessionSetup,
};
use serde_json::json;

use super::{
    ended_background::{list, restart, stop, MODE},
    sessions::{settled_job, Sandbox, UNLOAD_SOON},
    tools::{running, Sleepers},
};

pub(super) async fn start(
    sandbox: &Sandbox,
    client: &Client,
    pids: &str,
    kind: &str,
    command: &str,
) -> (SessionId, Sleepers) {
    let setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox.new_session_with_setup(client, setup).await;
    let call = json!({
        "id": "start", "name": "process",
        "arguments": {"action": "start", "kind": kind, "command": command, "title": "Run fixture"},
    });
    sandbox.prompt_tool_call(client, &session, &call).await;
    let pids = sandbox
        .poll_until("the command to record its pids", async || {
            let line = fs::read_to_string(sandbox.workspace.join(pids)).ok()?;
            let line = line.strip_suffix('\n')?;
            Some(Sleepers(
                line.split_whitespace()
                    .map(|s| s.parse().unwrap())
                    .collect(),
            ))
        })
        .await;
    settled_job(sandbox, client, &session).await;
    (session, pids)
}

// Covers: the original service's output and cursor survive restart, but neither
// the shell nor its child survives an explicit stop of the replacement daemon.
// Owner: daemon process recovery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_preserves_the_stream_and_stop_ends_the_group() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), &[]).await;
    let command = "sleep 600 & echo $$ $! > service; printf B; \
                   until [ -e go ]; do sleep 0.05; done; printf A; wait";
    let (session, pids) = start(&sandbox, &client, "service", "service", command).await;
    let [shell, child] = pids.0[..] else {
        panic!("expected shell and child");
    };
    let listed = client
        .request::<rho_protocol::methods::SessionBackgroundListAnswered>(
            &rho_protocol::SessionBackgroundListParams {},
        )
        .await
        .unwrap();
    let row = &listed.sessions[0].work[0];
    assert_eq!(row.process_title.as_deref(), Some("Run fixture"));
    assert_eq!(row.work.title, command);
    let rho_protocol::BackgroundItem::Process { id } = &row.work.item else {
        panic!("expected a process");
    };
    let poll = |cursor: u64| {
        format!(
            r#"call_tool("process", {{"action": "poll", "process_id": "{id}", "cursor": {cursor}, "wait_seconds": 30}})["data"]"#
        )
    };
    let script = format!(
        r#"first = {}
call_tool("bash", {{"command": "echo " + str(first["next_cursor"]) + " > cursor"}})"#,
        poll(0)
    );
    let call = json!({"id": "before", "name": "codemode", "arguments": {"script": script}});
    sandbox.prompt_tool_call(&client, &session, &call).await;
    settled_job(&sandbox, &client, &session).await;
    let cursor = fs::read_to_string(sandbox.workspace.join("cursor")).unwrap();
    drop(client);

    // SIGTERM from a service manager is not the explicit stop RPC. The
    // child is ours and unreaped, so the kernel cannot have reused its pid.
    let pid = i32::try_from(daemon.id()).unwrap();
    // SAFETY: kill takes no pointers.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    assert!(daemon.wait().unwrap().success());
    assert!(running(shell) && running(child));
    drop(sandbox.start_daemon(MODE).await);
    let client = restart(&sandbox).await;
    fs::write(sandbox.workspace.join("go"), "").unwrap();
    let script = format!(
        r#"tail = {}
full = {}
suffix = "".join([c["text"] for c in tail["chunks"]])
stream = "".join([c["text"] for c in full["chunks"]])
if suffix == "A" and stream == "BA":
    call_tool("bash", {{"command": "touch matched"}})"#,
        poll(cursor.trim().parse().unwrap()),
        poll(0)
    );
    let call = json!({"id": "after", "name": "codemode", "arguments": {"script": script}});
    sandbox.prompt_tool_call(&client, &session, &call).await;
    settled_job(&sandbox, &client, &session).await;
    assert!(sandbox.workspace.join("matched").exists());
    let processes = client
        .request::<rho_protocol::methods::SessionProcessesAnswered>(
            &rho_protocol::SessionProcessesParams {
                session: session.clone(),
                output: Some(rho_protocol::ProcessOutputParams {
                    process: id.clone(),
                    from: cursor.trim().parse().unwrap(),
                }),
            },
        )
        .await
        .unwrap();
    let row = &processes.processes[0];
    assert_eq!(row.title.as_deref(), Some("Run fixture"));
    assert_eq!(row.process.command, command);
    assert_eq!(row.preview.as_deref(), Some("BA"));
    let output = processes.output.unwrap();
    assert_eq!(output.process.preview, row.preview);
    assert_eq!(output.process.title, row.title);
    assert!(running(shell) && running(child));
    drop(client);
    stop(&sandbox);
    sandbox
        .poll_until("both members of the group to exit", async || {
            (!running(shell) && !running(child)).then_some(())
        })
        .await;
}

// Covers: an offline exit wakes only the task. Crashing again after its saved
// notice cannot redeliver it, and the service waits for a worker prompt, as
// does the task of a session the person marked as done, also one that ends
// only once the next daemon went through the sessions.
// Owner: daemon process delivery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crashes_before_and_after_delivery_save_one_result() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), &[]).await;
    fs::write(sandbox.workspace.join("alive"), "").unwrap();
    let command =
        |kind| format!("echo $$ > {kind}; while [ -e alive ]; do sleep 0.05; done; exit 37");
    let (task, task_pid) = start(&sandbox, &client, "task", "task", &command("task")).await;
    let (service, service_pid) =
        start(&sandbox, &client, "service", "service", &command("service")).await;
    fs::write(sandbox.workspace.join("later"), "").unwrap();
    let later = "echo $$ > done; while [ -e later ]; do sleep 0.05; done; exit 37";
    let (done, done_pid) = start(&sandbox, &client, "done", "task", later).await;
    let mark = SessionMarkParams::new(done.clone(), Some(NewSessionMark::Done));
    client.request::<SessionMarkMethod>(&mark).await.unwrap();
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    assert!(running(task_pid.0[0]) && running(service_pid.0[0]) && running(done_pid.0[0]));
    fs::remove_file(sandbox.workspace.join("alive")).unwrap();
    sandbox
        .poll_until("both offline exits", async || {
            (!running(task_pid.0[0]) && !running(service_pid.0[0])).then_some(())
        })
        .await;

    let notices = |session: &SessionId| {
        sandbox
            .session_records(session)
            .iter()
            .filter(|record| {
                // Count the card, not copies of the model input in later snapshots.
                let text = record.to_string().replace('\\', "");
                text.contains("Failed (exit 37)") && text.contains(r#""outcome":"failed""#)
            })
            .count()
    };
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), &UNLOAD_SOON).await;
    sandbox
        .poll_until("the saved task notification", async || {
            (notices(&task) > 0).then_some(())
        })
        .await;
    settled_job(&sandbox, &client, &task).await;
    // timing-ok: nothing shows that a session stays closed
    tokio::time::sleep(Duration::from_secs(3)).await;
    fs::remove_file(sandbox.workspace.join("later")).unwrap();
    sandbox
        .poll_until("the exit in the done session", async || {
            (!running(done_pid.0[0])).then_some(())
        })
        .await;
    // timing-ok: as above
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        (notices(&task), notices(&service), notices(&done)),
        (1, 0, 0)
    );
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();

    let client = sandbox.start_daemon(MODE).await;
    for worker in [&service, &done] {
        let prompt = json!({
            "id": format!("prompt-{worker}"), "name": "sessions",
            "arguments": {"action": "prompt", "session": worker, "prompt": "hello"},
        });
        sandbox.prompt_tool_call(&client, &task, &prompt).await;
        settled_job(&sandbox, &client, &task).await;
    }
    sandbox
        .poll_until("both workers' notifications", async || {
            (notices(&service) > 0 && notices(&done) > 0).then_some(())
        })
        .await;
    for worker in [&service, &done] {
        settled_job(&sandbox, &client, worker).await;
    }
    for session in [&task, &service, &done] {
        let listed = list(&client, session).await;
        assert_eq!(listed.work.len(), 1);
        let work = &listed.work[0].work;
        assert_eq!(
            (work.status, work.exit_code),
            (BackgroundStatus::Completed, Some(37))
        );
        assert_eq!(notices(session), 1, "session {session:?}, task {task:?}");
    }
}

// Covers: an unresponsive owner cannot delay the first client. Even before
// its session reopens, an explicit daemon stop must reach the real service.
// Owner: daemon startup and process recovery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_before_reopening_processes_and_stop_during_grace() {
    use std::os::unix::{fs::OpenOptionsExt, net::UnixListener};
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), &[]).await;
    let (session, pids) = start(
        &sandbox,
        &client,
        "service",
        "service",
        "echo $$ > service; exec sleep 120",
    )
    .await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();

    let dir = sandbox.isolated.rho_home().join("state/process-v1");
    let silent = uuid::Uuid::new_v4();
    // macOS test homes can exceed sockaddr_un even before the UUID.
    let short = tempfile::tempdir_in("/tmp").unwrap();
    let alias = short.path().join("d");
    std::os::unix::fs::symlink(&dir, &alias).unwrap();
    let socket = alias.join(silent.simple().to_string());
    let owner = UnixListener::bind(&socket).unwrap();
    owner.set_nonblocking(true).unwrap();
    let file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(socket.with_extension("json"))
        .unwrap();
    serde_json::to_writer(
        file,
        &json!({
            "session": session, "id": silent.to_string(), "service": true,
            "started": std::time::SystemTime::now(), "end": null,
        }),
    )
    .unwrap();
    let client = sandbox.start_daemon(MODE).await;
    assert_eq!(
        owner.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(list(&client, &session).await.work.is_empty());
    drop(client);
    drop(owner);
    stop(&sandbox);
    assert!(!running(pids.0[0]));
}

// Covers: deleting a session nobody opened since a crash leaves its command
// running, or the helper of one that ended. One whose files are only away for a
// while keeps it.
// Owner: daemon session delete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_ends_the_command_of_a_session_nobody_opened() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), &[]).await;
    let command = "echo $$ > service; exec sleep 600";
    let (session, pids) = start(&sandbox, &client, "service", "service", command).await;
    fs::write(sandbox.workspace.join("alive"), "").unwrap();
    let command = "echo $$ > task; while [ -e alive ]; do sleep 0.05; done";
    let (ended, ended_pids) = start(&sandbox, &client, "task", "task", command).await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    fs::remove_file(sandbox.workspace.join("alive")).unwrap();
    sandbox
        .poll_until("the offline exit", async || {
            (!running(ended_pids.0[0])).then_some(())
        })
        .await;
    let client = sandbox.start_daemon(MODE).await;
    let home = sandbox.isolated.rho_home();
    let files = sandbox.session_dir(&session).unwrap();
    let delete = SessionDeleteParams {
        session,
        unless_attached: false,
        work: DeleteWork::Refuse,
    };

    let away = home.join("away");
    fs::rename(&files, &away).unwrap();
    // Finds nothing, so the daemon looks for sessions that are gone.
    client.request::<SessionDelete>(&delete).await.unwrap_err();
    sandbox
        .poll_until("the daemon to miss the session's files", async || {
            let log = sandbox.isolated.daemon_log();
            log.contains("nothing is saved under a session")
                .then_some(())
        })
        .await;
    // timing-ok: nothing shows that a command is left alone
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(running(pids.0[0]));

    fs::rename(&away, &files).unwrap();
    for session in [delete.session.clone(), ended] {
        let delete = SessionDeleteParams {
            session,
            ..delete.clone()
        };
        client.request::<SessionDelete>(&delete).await.unwrap();
    }
    sandbox
        .poll_until("the command, both helpers and receipts to go", async || {
            let left = fs::read_dir(home.join("state/process-v1")).unwrap().count();
            (left == 0 && !running(pids.0[0])).then_some(())
        })
        .await;
}

// Covers: the old daemon must not send a command to an installer's replacement
// or lose the ability to start a process while the path is absent.
// Owner: daemon process launch.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_or_replaced_daemon_starts_commands_directly() {
    let sandbox = Sandbox::new();
    let program = sandbox.isolated.path().join("rho");
    fs::hard_link(env!("CARGO_BIN_EXE_rho"), &program).unwrap();
    let (mut daemon, client) = sandbox
        .spawn_daemon(sandbox.rho_at(&program, MODE), &[])
        .await;
    fs::remove_file(&program).unwrap();
    let (_, service) = start(
        &sandbox,
        &client,
        "service",
        "service",
        "echo $$ > service; exec sleep 120",
    )
    .await;
    rho_tui_pty::write_program(&program, "#!/bin/sh\nexit 1\n");
    let (_, task) = start(
        &sandbox,
        &client,
        "task",
        "task",
        "echo $$ > task; exec sleep 120",
    )
    .await;
    drop(client);
    stop(&sandbox);
    assert!(daemon.wait().unwrap().success());
    assert!(!running(service.0[0]) && !running(task.0[0]));
}

// Covers: a background command's helper keeps what the daemon had open, such
// as a pipe whose reader then never sees its end, or stays in its session.
// Owner: process helper start.
#[cfg(target_os = "linux")]
#[test]
fn a_helper_leaves_the_daemons_files_and_session() {
    use std::{
        io::{pipe, Read},
        os::{
            fd::{AsRawFd, OwnedFd},
            unix::{net::UnixStream, process::CommandExt},
        },
        process::Command,
    };
    let (mut reader, writer) = pipe().unwrap();
    let (daemon, helper) = UnixStream::pair().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rho"));
    command.arg0("rho-process-v1").stdin(OwnedFd::from(helper));
    let inherited = writer.as_raw_fd();
    // SAFETY: fcntl is async-signal-safe. Only here, so no other test's child
    // inherits the pipe.
    unsafe {
        command.pre_exec(move || match libc::fcntl(inherited, libc::F_SETFD, 0) {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let mut child = command.spawn().unwrap();
    drop((command, writer));

    // Ends once the helper closed its end. It then waits for its command.
    reader.read_to_end(&mut Vec::new()).unwrap();

    let pid = i32::try_from(child.id()).unwrap();
    // SAFETY: getsid takes no pointer.
    let session = unsafe { libc::getsid(pid) };
    let runs = child.try_wait().unwrap().is_none();
    drop(daemon);
    child.wait().unwrap();
    assert_eq!((runs, session), (true, pid));
}

//! `rho daemon` through the real binary. Here: its lifecycle (status,
//! single instance, and stop), and a dropped test sandbox, or a killed test
//! process, stopping the daemon a client in it started. The sessions it
//! hosts are in [`sessions`], the agent and setup a client opens one with
//! in [`setup`], forks of them in [`forks`], changing their settings in
//! [`configure`], and listing,
//! renaming, and deleting them in [`catalog`],
//! `rho attach` following them in [`attach`], and `rho run --detach`
//! starting them in [`detach`], and cleaning up the git worktrees they
//! work in in [`worktrees`]; the tool processes the daemon's stop ends
//! are in [`tools`], signing it in and out over its socket in [`auth`],
//! and the interactive logins it relays to clients, `rho login` among
//! them, in [`login`], Bedrock's sign-ins in [`bedrock`], signing in where no OS credential store answers in
//! [`headless`]; `rho mcp serve` driving its sessions is in [`mcp`],
//! and the sessions a session starts, as its children, in [`started`];
//! reading and changing settings over its socket is in [`config`], and
//! listing the MCP servers and hooks its configuration sets up in
//! [`configured`];
//! re-executing the daemon in place, for an upgrade or `rho daemon
//! restart`, is in [`upgrade`]; what a client of another version hears at
//! the handshake is in [`skew`]; what a daemon takes from the client that
//! starts it, and each session's project trust, is in [`identity`]; what
//! `rho doctor` reports about it is in [`doctor`]; what `rho update` and
//! `rho uninstall` do about it is in [`install`]; a turn whose provider
//! cannot be reached is in [`unreachable`]; what a session records about
//! what follows a compaction is in [`compaction`]; what a loaded session
//! costs the daemon in memory is in [`memory`]; a session's pull requests,
//! which clients list, show, link and unlink, are in [`pull_requests`]; the
//! ids of a session's input requests across its reloads are in
//! [`input_ids`]; a session's ended background work, which a client that
//! came later lists, is in [`ended_background`]; a secret a person gives a
//! session's commands is in [`session_secrets`]; a daemon that runs out of
//! open files is in [`open_files`], and one that listens on the network
//! itself in [`network`]; the job of a session only looked at is in
//! [`unused_jobs`]; the messages a session keeps while a turn runs are in
//! [`queue`].

use std::{
    fs::File,
    io::{BufRead, BufReader},
    panic::AssertUnwindSafe,
    path::PathBuf,
    process::{Child, Output, Stdio},
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

#[path = "support/daemon_sessions.rs"]
mod sessions;

#[path = "support/daemon_guest.rs"]
mod guest;

#[path = "support/daemon_transcript.rs"]
mod transcript;

#[path = "support/daemon_setup.rs"]
mod setup;

// Unix: its agent is a shell shim that execs the scripted ACP agent.
#[cfg(unix)]
#[path = "support/daemon_acp_sessions.rs"]
mod acp_sessions;

#[cfg(unix)]
#[path = "support/daemon_acp_steer.rs"]
mod acp_steer;

// Unix: its agents are shell shims, one of which execs the scripted ACP
// agent.
#[cfg(unix)]
#[path = "support/daemon_runtime_sign_in.rs"]
mod runtime_sign_in;

// Unix: its agents are shell scripts.
#[cfg(unix)]
#[path = "support/daemon_runtime_login.rs"]
mod runtime_login;

// Unix: its `devin` is a shell shim that execs the scripted ACP agent.
#[cfg(unix)]
#[path = "support/daemon_devin_sessions.rs"]
mod devin_sessions;

// Unix: its agent is a shell shim that execs the scripted ACP agent.
#[cfg(unix)]
#[path = "support/daemon_kiro_sessions.rs"]
mod kiro_sessions;

// Unix: the agent it hands off to is a shell shim that execs the scripted
// ACP agent.
#[cfg(unix)]
#[path = "support/daemon_runtime_switch.rs"]
mod runtime_switch;

#[cfg(unix)]
#[path = "support/daemon_acp_children.rs"]
mod acp_children;

// Unix: its agent is a shell shim that execs the scripted ACP agent.
#[cfg(unix)]
#[path = "support/daemon_acp_leads.rs"]
mod acp_leads;

#[path = "support/daemon_forks.rs"]
mod forks;

#[path = "support/daemon_surfaces.rs"]
mod surfaces;

#[path = "support/daemon_configure.rs"]
mod configure;

#[path = "support/daemon_model_prompts.rs"]
mod model_prompts;

#[path = "support/daemon_catalog.rs"]
mod catalog;

#[path = "support/daemon_attach.rs"]
mod attach;

#[path = "support/daemon_detach.rs"]
mod detach;

#[path = "support/daemon_entries.rs"]
mod entries;

#[path = "support/daemon_input_ids.rs"]
mod input_ids;

#[path = "support/daemon_seen.rs"]
mod seen;

#[path = "support/daemon_unused_jobs.rs"]
mod unused_jobs;

// Unix: the receiver's turn blocks in a shell command for the steer.
#[cfg(unix)]
#[path = "support/daemon_message_origins.rs"]
mod message_origins;

// Unix: the turn blocks in a shell command for the steers.
#[cfg(unix)]
#[path = "support/daemon_steer_retries.rs"]
mod steer_retries;

#[cfg(unix)]
#[path = "support/daemon_linked_bot.rs"]
mod linked_bot;
#[path = "support/daemon_queue.rs"]
mod queue;
// Unix: the turns block in a shell command.
#[cfg(unix)]
#[path = "support/daemon_queue_steers.rs"]
mod queue_steers;

#[path = "support/git_repo.rs"]
mod git_repo;

#[path = "support/daemon_moved_home.rs"]
mod moved_home;
#[path = "support/daemon_tool_output.rs"]
mod tool_output;

#[path = "support/daemon_worktrees.rs"]
mod worktrees;

// Unix: its hooks are shell commands.
#[cfg(unix)]
#[path = "support/daemon_folder_of_worktrees.rs"]
mod folder_of_worktrees;

// Unix: the tool processes are shell commands, found by process group.
#[cfg(unix)]
#[path = "support/daemon_tools.rs"]
mod tools;

// Unix: the probe MCP server is a Python script run through `python3`.
#[cfg(unix)]
#[path = "support/daemon_mcp_reload.rs"]
mod mcp_reload;

// Unix: its commands are shell commands that use `rev`.
#[cfg(unix)]
#[path = "support/daemon_session_secrets.rs"]
mod session_secrets;

// Unix: its MCP servers are Python scripts run through `python3`.
#[cfg(unix)]
#[path = "support/daemon_mcp_probe.rs"]
mod mcp_probe;

// Unix: its MCP server is a Python script run through `python3`.
#[cfg(unix)]
#[path = "support/daemon_mcp_marks.rs"]
mod mcp_marks;

// Unix: it starts `mcp_reload`'s probe MCP server.
#[cfg(unix)]
#[path = "support/daemon_mcp_seen.rs"]
mod mcp_seen;

// Unix: its OAuth MCP server is a Python script run through `python3`.
#[cfg(unix)]
#[path = "support/daemon_mcp_login.rs"]
mod mcp_login;

#[path = "support/daemon_auth.rs"]
mod auth;

#[path = "support/daemon_provider_setup.rs"]
mod provider_setup;

#[path = "support/daemon_login.rs"]
mod login;

// Unix: its `aws` is a shell script.
#[cfg(unix)]
#[path = "support/daemon_bedrock.rs"]
mod bedrock;
// Unix: the programs are shell scripts, found by pid.
#[cfg(unix)]
#[path = "support/daemon_restart_programs.rs"]
mod restart_programs;

#[path = "support/daemon_starting_auth.rs"]
mod starting_auth;

// Linux: other systems' trust stores do not read `SSL_CERT_FILE`.
#[cfg(target_os = "linux")]
#[path = "support/daemon_no_certificates.rs"]
mod no_certificates;

#[path = "support/daemon_headless.rs"]
mod headless;

// Unix: its sessions run shell commands, and its servers are shell scripts.
#[cfg(unix)]
#[path = "support/daemon_mcp.rs"]
mod mcp;

// Unix: its children block in shell commands.
#[cfg(unix)]
#[path = "support/daemon_child_delivery.rs"]
mod child_delivery;

// Unix: its background process is a shell command.
#[cfg(unix)]
#[path = "support/daemon_ended_background.rs"]
mod ended_background;

#[cfg(target_os = "macos")]
#[path = "support/daemon_process_launchd.rs"]
mod process_launchd;

#[cfg(unix)]
#[path = "support/daemon_process_recovery.rs"]
mod process_recovery;

#[path = "support/daemon_agents.rs"]
mod agents;
#[path = "support/daemon_config.rs"]
mod config;
#[path = "support/daemon_config_secrets.rs"]
mod config_secrets;
#[path = "support/daemon_config_tables.rs"]
mod config_tables;
#[path = "support/daemon_configured.rs"]
mod configured;
#[path = "support/daemon_global_files.rs"]
mod global_files;
#[path = "support/daemon_hooks_config.rs"]
mod hooks_config;
#[path = "support/daemon_hooks_file.rs"]
mod hooks_file;
#[path = "support/daemon_plugins.rs"]
mod plugins;
#[path = "support/daemon_skills.rs"]
mod skills;
#[path = "support/daemon_sync.rs"]
mod sync;
// Unix: only there does `rho daemon bridge setup` record a bridge to pair
// devices with.
#[cfg(unix)]
#[path = "support/daemon_devices.rs"]
mod devices;
// Unix: it stands before a bridge `devices` sets up.
#[cfg(unix)]
#[path = "support/daemon_gate.rs"]
mod gate;
#[cfg(unix)]
#[path = "support/daemon_limits.rs"]
mod limits;
// Linux: only there can a test lower the open-file limit of a daemon that
// runs.
#[cfg(target_os = "linux")]
#[path = "support/daemon_open_files.rs"]
mod open_files;
// Unix: it links with a machine whose bridge `devices` sets up.
#[cfg(unix)]
#[path = "support/daemon_mesh.rs"]
mod mesh;
// Unix: both its machines have the bridges `devices` sets up.
#[cfg(unix)]
#[path = "support/daemon_mesh_vouch.rs"]
mod mesh_vouch;
// Unix: its machines have the bridges `devices` sets up.
#[cfg(unix)]
#[path = "support/daemon_mesh_join.rs"]
mod mesh_join;
// Unix: both its machines have the bridges `devices` sets up.
#[cfg(unix)]
#[path = "support/daemon_mesh_revoke.rs"]
mod mesh_revoke;
// Unix: its machines have the bridges `devices` sets up.
#[cfg(unix)]
#[path = "support/daemon_mesh_shared.rs"]
mod mesh_shared;
// Unix: its machines' bridges are the ones `devices` sets up, and its
// stand-ins are shell scripts.
#[cfg(unix)]
#[path = "support/daemon_machines.rs"]
mod machines;
// Unix: it runs on the machines of `machines`.
#[cfg(unix)]
#[path = "support/daemon_machines_join.rs"]
mod machines_join;
// Unix: it runs on the machines of `machines`.
#[cfg(unix)]
#[path = "support/daemon_machines_tui.rs"]
mod machines_tui;
// Unix: its machines have the bridges `devices` sets up.
#[cfg(unix)]
#[path = "support/daemon_machines_sync.rs"]
mod machines_sync;
// Unix: it runs on those machines too, at a PTY.
#[cfg(unix)]
#[path = "support/daemon_tui_sync.rs"]
mod tui_sync;
// Windows: setup registers the bridge as a task there, through the real
// Task Scheduler; `machines` covers systemd's and launchd's stand-ins.
#[cfg(windows)]
#[path = "support/daemon_bridge_task.rs"]
mod bridge_task;
// Unix: its sessions run shell commands.
#[cfg(unix)]
#[path = "support/daemon_started.rs"]
mod started;

// Unix: re-executing in place keeps the pid, lock and socket only on Unix.
#[cfg(unix)]
#[path = "support/daemon_upgrade.rs"]
mod upgrade;

// Windows: elsewhere a server re-executes in place, which `mcp`'s
// `upgrade` covers.
#[cfg(windows)]
#[path = "support/daemon_serve_relaunch.rs"]
mod serve_relaunch;

#[path = "support/daemon_serve_copy.rs"]
mod serve_copy;

#[path = "support/daemon_serve_again.rs"]
mod serve_again;

#[path = "support/serve_http.rs"]
mod serve_http;

#[path = "support/daemon_network.rs"]
mod network;

// Unix: it holds the daemon's reads up with the FIFOs `upgrade` makes.
#[cfg(unix)]
#[path = "support/daemon_start_config.rs"]
mod start_config;

// Unix: it holds turns open with the FIFOs `upgrade` makes.
#[cfg(unix)]
#[path = "support/daemon_skew.rs"]
mod skew;

// Unix: its hooks are shell scripts.
#[cfg(unix)]
#[path = "support/daemon_hooks.rs"]
mod hooks;

#[cfg(unix)]
#[path = "support/daemon_extensions.rs"]
mod extensions;

// Unix: its hooks and its `gh` are shell scripts.
#[cfg(unix)]
#[path = "support/daemon_hooks_trust.rs"]
mod hooks_trust;

#[path = "support/daemon_bot.rs"]
mod bot;

// Unix: its hooks are shell scripts, and it reads `/proc`.
#[cfg(unix)]
#[path = "support/daemon_identity.rs"]
mod identity;

// Unix: its sessions run shell commands.
#[cfg(unix)]
#[path = "support/daemon_grants.rs"]
mod grants;

// Unix: it opens its sessions as `trigger_shell` does.
#[cfg(unix)]
#[path = "support/daemon_trigger_mode.rs"]
mod trigger_mode;

// Unix: its sessions run shell commands.
#[cfg(unix)]
#[path = "support/daemon_trigger_shell.rs"]
mod trigger_shell;

#[path = "support/daemon_doctor.rs"]
mod doctor;

#[path = "support/daemon_install.rs"]
mod install;

#[path = "support/daemon_unreachable.rs"]
mod unreachable;

#[path = "support/daemon_compaction.rs"]
mod compaction;

// glibc on Linux: it reads `/proc` and tunes glibc's allocator.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "support/daemon_memory.rs"]
mod memory;

// Unix: the `gh` it reads pull requests with is a shell script.
#[cfg(unix)]
#[path = "support/daemon_pull_requests.rs"]
mod pull_requests;

// Unix: the `gh` it reads pull requests with is a shell script.
#[cfg(unix)]
#[path = "support/daemon_unattended.rs"]
mod unattended;

#[path = "support/key_checking_provider.rs"]
mod key_checking_provider;

#[path = "support/scripted_host.rs"]
mod scripted_host;

#[path = "support/daemon_suggestion.rs"]
mod suggestion;

use sessions::Sandbox;

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

// Covers: status, stop, and attach report a missing daemon without starting one; a
// running daemon reports its pid, refuses a second instance by name, and
// `rho daemon stop` makes it exit cleanly and remove its socket.
// Owner: CLI process (daemon lifecycle).
#[tokio::test]
async fn daemon_lifecycle_through_the_cli() {
    let sandbox = Sandbox::new();
    let output = |args: &[&str]| {
        sandbox
            .rho("fixed")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };
    for args in [
        ["daemon", "status"],
        ["daemon", "stop"],
        ["attach", "session"],
    ] {
        let output = output(&args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert_eq!(stderr(&output), "Error: rho daemon is not running\n");
    }
    assert_eq!(
        sandbox.isolated.daemon_socket(),
        None,
        "status, stop, and attach never spawn"
    );

    let mut daemon = sandbox.rho("fixed");
    sessions::own_process_group(daemon.args(["daemon", "run"]));
    let mut daemon = daemon.spawn().unwrap();
    let socket = sandbox
        .poll_until("the daemon socket", async || {
            sandbox.isolated.daemon_socket()
        })
        .await;

    let status = output(&["daemon", "status", "--json"]);
    assert!(status.status.success(), "{status:?}");
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["pid"], Value::from(daemon.id()));
    assert_eq!(status["socket"], Value::from(socket.to_str().unwrap()));

    let second = output(&["daemon", "run"]);
    assert_eq!(second.status.code(), Some(1), "{second:?}");
    assert_eq!(
        stderr(&second),
        format!(
            "Error: rho daemon is already running (pid {}, version {}, socket {})\n",
            daemon.id(),
            env!("CARGO_PKG_VERSION"),
            socket.display()
        )
    );

    let stop = output(&["daemon", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    let exit = sandbox
        .poll_until("the daemon to exit", async || daemon.try_wait().unwrap())
        .await;
    assert!(exit.success(), "daemon exit: {exit:?}");
    assert_eq!(
        sandbox.isolated.daemon_socket(),
        None,
        "socket removed on stop"
    );
}

// Covers: `rho/daemon/status` counts the other clients a stop or restart
// would disconnect, never the one asking (#1998), as `rho daemon status
// --json` reports them.
// Owner: CLI process (daemon status).
#[tokio::test]
async fn daemon_status_counts_the_other_clients() {
    let sandbox = Sandbox::new();
    let _first = sandbox.start_daemon("fixed").await;
    let clients = || {
        let output = sandbox
            .rho("fixed")
            .args(["daemon", "status", "--json"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        status["clients"].clone()
    };

    // The daemon notices a connection leave on its own time, as that of
    // the last `rho daemon status`, so each count is awaited. One that
    // counts the asker never reaches it.
    let counts = async |others: u64, what: &str| {
        sandbox
            .poll_until(what, async || (clients() == others).then_some(()))
            .await;
    };
    counts(1, "the daemon to count one other client").await;
    let _second = sandbox.connect().await;
    counts(2, "the daemon to count two other clients").await;
}

// Covers: the daemon names itself in its hello and in `rho daemon status
// --json` with the identity it made for its rho home, its machine named by
// the host name, and a daemon started again in that home names the same
// one.
// Owner: CLI process (daemon identity).
#[tokio::test]
async fn the_daemon_keeps_its_identity_across_restarts() {
    let sandbox = Sandbox::new();
    let status_identity = || {
        let output = sandbox
            .rho("fixed")
            .args(["daemon", "status", "--json"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        status["identity"].clone()
    };

    let first = sandbox.start_daemon("fixed").await;
    let identity = first
        .daemon_identity()
        .cloned()
        .expect("the hello names the daemon");
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    assert_eq!(identity.name, host.split('.').next().unwrap());
    assert_eq!(status_identity(), serde_json::to_value(&identity).unwrap());

    drop(first);
    let stop = sandbox
        .rho("fixed")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    let again = sandbox.start_daemon("fixed").await;
    assert_eq!(again.daemon_identity(), Some(&identity));
}

// Covers: `rho daemon start` starts a daemon when none runs and exits once
// it answers; run again, it exits 0 and leaves that daemon the only one
// (#1730), and with `--json` it reports that daemon as running (#1997).
// Owner: CLI process (daemon lifecycle).
#[test]
fn daemon_start_is_idempotent() {
    let sandbox = Sandbox::new();
    let start = |args: &[&str]| {
        let output = sandbox
            .rho("fixed")
            .args(["daemon", "start"])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        let pid = sandbox.isolated.daemon_pid();
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
            pid,
        )
    };

    let first = start(&[]);
    let pid = first.2.expect("the started daemon's record");
    let second = start(&[]);
    let (code, json, recorded) = start(&["--json"]);
    let json: Value = serde_json::from_str(&json).unwrap_or_else(|error| {
        panic!("{error}: {json:?}\nlog:\n{}", sandbox.isolated.daemon_log())
    });

    let running = format!("rho daemon is running (pid {pid})\n");
    assert_eq!(
        (first, second, (code, json, recorded)),
        (
            (Some(0), running.clone(), Some(pid)),
            (Some(0), running, Some(pid)),
            (
                Some(0),
                json!({
                    "outcome": "running",
                    "pid": pid,
                    "version": env!("CARGO_PKG_VERSION"),
                }),
                Some(pid)
            ),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a frontend's `rho_protocol::LocalDaemon` starts the stopped daemon
// of an isolated rho home through `rho daemon start` and connects to it, and
// a later one finds that daemon running, starting nothing.
// Owner: rho-protocol LocalDaemon against the real CLI.
#[tokio::test]
async fn a_frontend_starts_a_stopped_daemon_as_the_cli_does_then_finds_it() {
    use rho_protocol::{ClientHello, ClientInfo, LocalDaemon};

    let sandbox = Sandbox::new();
    let daemon = LocalDaemon::new(sandbox.isolated.rho_home())
        .with_xdg_runtime_dir(Some(sandbox.isolated.path().join("run")));
    let hello = || {
        ClientHello::frontend(ClientInfo {
            name: "local-daemon-test".into(),
            version: "0".into(),
        })
    };
    assert!(daemon.connect(hello()).await.unwrap().is_none(), "stopped");

    // An explicit runtime directory wins even when the frontend runs
    // inside a session whose commands would reach a different socket.
    let mut rho = sandbox.rho("fixed");
    rho.env("RHO_DAEMON_RUNTIME_DIR", "");
    let (_client, _notifications, started) = daemon.connect_or_start(rho, hello()).await.unwrap();
    let pid = sandbox
        .isolated
        .daemon_pid()
        .expect("the started daemon's record");
    let no_rho = std::process::Command::new(sandbox.isolated.path().join("no-such-rho"));
    let (_client, _notifications, found) = daemon.connect_or_start(no_rho, hello()).await.unwrap();

    assert_eq!((started.daemon.pid, found.daemon.pid), (pid, pid));
}

// Covers: a client whose environment sets an unknown RHO_CREDENTIAL_STORE
// starts no daemon, which would refuse its sessions and sign-ins for it,
// and names the variable at once; with a daemon already running it
// connects, and that daemon refuses what needs the store.
// Owner: CLI process (daemon ensure-running path).
#[test]
fn an_unknown_credential_store_stops_only_a_daemon_start() {
    let sandbox = Sandbox::new();
    let start = |store: &str| {
        let output = sandbox
            .rho("fixed")
            .env("RHO_CREDENTIAL_STORE", store)
            .args(["daemon", "start"])
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        (output.status.code(), stderr(&output))
    };

    let (code, refused) = start("fiel");
    assert_eq!(
        (
            code,
            refused.contains("RHO_CREDENTIAL_STORE"),
            sandbox.isolated.daemon_pid()
        ),
        (Some(1), true, None),
        "{refused}"
    );
    assert_eq!(start("file").0, Some(0));
    assert_eq!(start("fiel"), (Some(0), String::new()));
}

// Covers: `rho daemon restart` returns once a daemon answers again, however
// the platform restarts one: in place, where a client waits in the socket's
// backlog, or as a new process, where the old one must leave nothing a
// client could connect to in between.
// Owner: CLI process (daemon restart).
#[test]
fn restart_returns_once_a_daemon_answers_again() {
    let sandbox = Sandbox::new();
    let run = |args: &[&str]| {
        sandbox
            .rho("fixed")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };
    let started = run(&["daemon", "start"]);

    let restarted = run(&["daemon", "restart"]);
    let status = run(&["daemon", "status"]);

    assert_eq!(
        [started, restarted, status].map(|output| (output.status.code(), stderr(&output))),
        [
            (Some(0), String::new()),
            (Some(0), String::new()),
            (Some(0), String::new())
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: dropping a sandbox stops the daemon a client in it started, so a
// test that fails, or forgets to stop it, leaves no daemon running.
// Owner: daemon test sandbox teardown (process).
#[test]
fn a_dropped_sandbox_stops_the_daemon_a_client_started() {
    let sandbox = Sandbox::new();
    // `rho run --detach` starts a daemon, which outlives it.
    let detached = sandbox
        .rho("fixed")
        .args(["run", "--detach", "hello"])
        .status()
        .unwrap();
    assert!(
        detached.success(),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    // Kept open, it still probes the daemon's lock once the sandbox's
    // directory is deleted.
    let lock = File::open(sandbox.isolated.rho_home().join("daemon/daemon.lock")).unwrap();
    // Whether a shared lock is granted, which the daemon's exclusive one
    // refuses until it exits.
    let free = || fs2::FileExt::try_lock_shared(&lock).is_ok();
    assert!(!free(), "the daemon holds its lock");
    let pid = sandbox.isolated.daemon_pid().expect("the daemon's record");
    // SAFETY: `getsid` takes a plain integer.
    #[cfg(unix)]
    let session = unsafe { libc::getsid(libc::pid_t::try_from(pid).unwrap()) };

    // Caught so the daemon is killed below if the teardown panics because it
    // failed to stop it.
    let teardown = std::panic::catch_unwind(AssertUnwindSafe(|| drop(sandbox)));
    let released = free();
    if !released {
        // The daemon must not outlive a failed test.
        kill(pid);
    }
    if let Err(panic) = teardown {
        std::panic::resume_unwind(panic);
    }
    assert!(released, "the daemon (pid {pid}) still holds its lock");
    // A tool that ran the client would otherwise take the daemon along when
    // it is ended.
    #[cfg(unix)]
    assert_eq!(u32::try_from(session), Ok(pid), "not its session's leader");
}

/// Set on the test process [`a_killed_test_leaves_no_daemon_running`]
/// starts, so [`a_test_that_is_killed`] runs only there.
const KILLED_TEST: &str = "RHO_DAEMON_CLI_KILLED_TEST";

/// What [`a_test_that_is_killed`] prints, followed by its daemon's pid and
/// its sandbox's root, once a client in it started the daemon.
const KILLED_TEST_SANDBOX: &str = "killed test sandbox: ";

/// A test process that is killed, and reaped, when this drops, so a test
/// that fails early never leaves it, or the daemon it owns, running.
struct KilledOnDrop(Child);

impl Drop for KilledOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// Covers: a test process that dies without unwinding, as a killed or
// timed-out test run's does, still leaves no daemon running: its sandbox
// never drops, and the daemon a client in it started stops once the
// process is gone.
// Owner: daemon test sandbox teardown (process).
#[test]
fn a_killed_test_leaves_no_daemon_running() {
    let mut test = KilledOnDrop(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "a_test_that_is_killed",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env(KILLED_TEST, "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    // Anywhere on a line: a single-threaded libtest prints the test's name
    // on the line its output starts.
    let (pid, root) = BufReader::new(test.0.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .find_map(|line| {
            let (_, sandbox) = line.split_once(KILLED_TEST_SANDBOX)?;
            let (pid, root) = sandbox.split_once(' ')?;
            Some((pid.parse::<u32>().ok()?, PathBuf::from(root)))
        })
        .expect("the killed test names its daemon before it exits");
    // Whether a shared lock is granted, which the daemon's exclusive one
    // refuses until it exits.
    let lock = File::open(root.join("home/.rho/daemon/daemon.lock")).unwrap();
    let free = || fs2::FileExt::try_lock_shared(&lock).is_ok();
    let held = !free();

    drop(test);
    let started = Instant::now();
    while !free() && started.elapsed() < sessions::DEADLINE {
        // The interval the harness polls the same lock at
        // (`DAEMON_POLL_INTERVAL` in `rho-tui-pty`).
        // timing-ok: poll interval of a DEADLINE tripwire loop
        std::thread::sleep(Duration::from_millis(10));
    }

    let released = free();
    if !released {
        // The daemon must not outlive a failed test either.
        kill(pid);
    }
    drop(lock);
    // The killed test never deleted it. Best effort, as its own teardown is.
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        (held, released),
        (true, true),
        "whether the daemon (pid {pid}) held its lock before the kill, and let go after"
    );
}

/// The test process [`a_killed_test_leaves_no_daemon_running`] kills: a
/// client in its sandbox starts the daemon, it names that daemon and the
/// sandbox, and it waits to be killed.
#[test]
#[ignore = "a_killed_test_leaves_no_daemon_running runs it, in a process it kills"]
fn a_test_that_is_killed() {
    if std::env::var_os(KILLED_TEST).is_none() {
        return;
    }
    let sandbox = Sandbox::new();
    let detached = sandbox
        .rho("fixed")
        .args(["run", "--detach", "hello"])
        .status()
        .unwrap();
    assert!(
        detached.success(),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    let pid = sandbox.isolated.daemon_pid().expect("the daemon's record");
    println!(
        "{KILLED_TEST_SANDBOX}{pid} {}",
        sandbox.isolated.path().display()
    );
    loop {
        std::thread::park();
    }
}

/// Ends process `pid` at once.
fn kill(pid: u32) {
    #[cfg(unix)]
    // SAFETY: `kill` takes no pointers.
    unsafe {
        libc::kill(libc::pid_t::try_from(pid).unwrap(), libc::SIGKILL);
    }
    #[cfg(windows)]
    if let Err(error) = rho_tui_pty::end_process(pid) {
        // Not a panic: a test that failed calls this before it says why.
        eprintln!("could not end process {pid}: {error}");
    }
}

#[path = "support/daemon_uploads.rs"]
mod uploads;

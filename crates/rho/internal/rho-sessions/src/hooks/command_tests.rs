//! Handler execution against real child processes.
//!
//! These stay Unix-only because they need a shell script to model the failure
//! modes that matter (background descendants, partial stdin reads, huge output).
//! The Windows job-object path is exercised by the shared shell-tool suite.
#![cfg(unix)]

use std::{collections::BTreeMap, ffi::OsString, path::Path, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::hooks::{
    catalog::{HookCatalog, ProjectTrust},
    config::HookDefinition,
};

/// Writes an executable script and returns a hook that runs it.
fn hook_running(script: &str, timeout: &str, env: &[&str], home: &TempDir) -> HookDefinition {
    let program = home.path().join("handler.sh");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();

    let env_list = env
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(
        home.path().join("hooks.toml"),
        format!(
            "version = 1\n\n[[hook]]\nid = \"handler\"\non = \"after_tool_use\"\ncommand = [\"/bin/sh\", \"{}\"]\ntimeout = \"{timeout}\"\nenv = [{env_list}]\n",
            program.display()
        ),
    )
    .unwrap();
    HookCatalog::discover(Some(home.path()), None, ProjectTrust::Untrusted).hooks()[0].clone()
}

async fn run(hook: &HookDefinition, event: &str) -> Result<HookRunOutput, HookRunError> {
    run_hook(
        hook,
        event,
        &Ambient::ThisProcess,
        rho_sdk::CancellationToken::new(),
    )
    .await
}

#[tokio::test]
async fn the_event_arrives_on_stdin_and_stdout_comes_back() {
    let home = TempDir::new().unwrap();
    let hook = hook_running("cat", "10s", &[], &home);

    let output = run(&hook, r#"{"event":"after_tool_use"}"#).await.unwrap();

    assert!(output.succeeded());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        r#"{"event":"after_tool_use"}"#
    );
}

#[tokio::test]
async fn a_handler_that_never_reads_stdin_still_completes() {
    let home = TempDir::new().unwrap();
    let hook = hook_running("echo ok", "10s", &[], &home);

    let output = run(&hook, &"x".repeat(200_000)).await.unwrap();

    assert!(output.succeeded());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}

#[tokio::test]
async fn a_nonzero_exit_is_reported_with_its_code_and_stderr() {
    let home = TempDir::new().unwrap();
    let hook = hook_running("echo boom >&2; exit 3", "10s", &[], &home);

    let output = run(&hook, "{}").await.unwrap();

    assert!(!output.succeeded());
    assert_eq!(output.exit_code, Some(3));
    assert_eq!(output.stderr_summary(), "boom");
}

// Covers: a hook that outlives its timeout fails with `TimedOut`, and its
// background descendants die with it instead of leaking.
// Owner: hook process supervision.
#[tokio::test]
async fn a_timed_out_handler_takes_its_descendants_with_it() {
    let home = TempDir::new().unwrap();
    let marker = home.path().join("descendant.pid");
    // `$!` is the background sleep itself. `$$` would name the hook's own
    // shell, which dies with the direct child even when the group survives.
    let hook = hook_running(
        &format!("sleep 300 & echo $! > {}; wait", marker.display()),
        "60s",
        &[],
        &home,
    );

    let running = run(&hook, "{}");
    tokio::pin!(running);
    // Once the descendant exists, pause the clock so the 60 s hook timeout
    // fires as soon as the runtime idles, without a real wait.
    let pid = tokio::select! {
        biased;
        pid = wait_for_pid(&marker) => pid,
        result = &mut running => panic!("the hook ended before its descendant started: {result:?}"),
    };
    tokio::time::pause();
    let error = running.await.unwrap_err();
    tokio::time::resume();
    assert_eq!(
        error,
        HookRunError::TimedOut {
            timeout: Duration::from_secs(60)
        }
    );

    // The group kill is asynchronous; bound the wait with the tripwire.
    tokio::time::timeout(TRIPWIRE, async {
        while rho_tui_pty::process_is_running(pid) {
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("descendant {pid} outlived its hook by the {TRIPWIRE:?} tripwire"));
}

#[tokio::test]
async fn cancellation_stops_a_running_handler() {
    let home = TempDir::new().unwrap();
    let marker = home.path().join("handler.pid");
    let hook = hook_running(
        &format!("echo $$ > {}; sleep 30", marker.display()),
        "60s",
        &[],
        &home,
    );
    let cancellation = rho_sdk::CancellationToken::new();
    let running = run_hook(&hook, "{}", &Ambient::ThisProcess, cancellation.clone());
    tokio::pin!(running);
    tokio::select! {
        biased;
        _ = wait_for_pid(&marker) => {}
        result = &mut running => panic!("the hook ended before it was cancelled: {result:?}"),
    }
    cancellation.cancel();
    let error = running.await.unwrap_err();

    assert_eq!(error, HookRunError::Cancelled);
}

#[tokio::test]
async fn a_missing_program_reports_a_spawn_failure() {
    let home = TempDir::new().unwrap();
    let mut hook = hook_running("true", "10s", &[], &home);
    hook.executable = home.path().join("gone");
    hook.command = vec![rho_other_agents::paths::display(&hook.executable)];

    let error = run(&hook, "{}").await.unwrap_err();

    assert!(matches!(error, HookRunError::Spawn(_)));
}

#[tokio::test]
async fn output_larger_than_the_bound_is_captured_up_to_the_bound_and_flagged() {
    let home = TempDir::new().unwrap();
    let hook = hook_running(
        "head -c 200000 /dev/zero | tr '\\0' 'a'; head -c 100000 /dev/zero | tr '\\0' 'e' >&2",
        "30s",
        &[],
        &home,
    );

    let output = run(&hook, "{}").await.unwrap();

    assert!(output.truncated);
    assert!(output.stdout.len() <= crate::hooks::protocol::MAX_DECISION_BYTES + 1);
    assert!(
        output.stderr.len()
            <= rho_other_agents::cli_runtime::MAX_STDERR_BYTES + rho_sdk::ELLIPSIS.len()
    );
    assert!(output.stderr.starts_with(rho_sdk::ELLIPSIS));
}

// Covers: a hook's command gets exactly its session's base set, where the
// session's daemon is, and allowlist, read from the session's environment,
// such as a daemon client's, and nothing else of it; an unset allowlisted
// name stays absent, and an allowlist cannot override the recursion marker
// (#1659).
// Owner: hook spawn contract (`build_command`)
#[test]
fn a_handler_gets_exactly_its_sessions_base_set_and_allowlist() {
    let home = TempDir::new().unwrap();
    let hook = hook_running(
        "true",
        "10s",
        &["MY_HOOK_TOKEN", "NOT_SET", crate::hooks::IN_HOOK_ENV],
        &home,
    );
    let session = Ambient::client(&[
        ("PATH", "/client/bin"),
        ("HOME", "/home/client"),
        ("MY_HOOK_TOKEN", "token"),
        (crate::hooks::IN_HOOK_ENV, "0"),
        ("OPENAI_API_KEY", "secret"),
        ("UNRELATED", "value"),
        // As the client spelled it, relative to its own directory.
        ("RHO_HOME", "rho-dev"),
        ("XDG_RUNTIME_DIR", "/run/user/client"),
        ("RHO_DAEMON_RUNTIME_DIR", "/run/daemon"),
    ]);

    let command = build_command(&hook, &session, Some(Path::new("/srv/rho")));

    let environment = command
        .as_std()
        .get_envs()
        .map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned)))
        .collect::<BTreeMap<_, _>>();
    let expected = [
        ("PATH", "/client/bin"),
        ("HOME", "/home/client"),
        ("RHO_HOME", "/srv/rho"),
        ("XDG_RUNTIME_DIR", "/run/user/client"),
        ("RHO_DAEMON_RUNTIME_DIR", "/run/daemon"),
        ("MY_HOOK_TOKEN", "token"),
        (crate::hooks::IN_HOOK_ENV, "1"),
    ]
    .map(|(name, value)| (OsString::from(name), Some(OsString::from(value))));
    assert_eq!(environment, BTreeMap::from(expected));
}

// Covers: a running hook sees exactly what its command was given from a
// client's environment and this process's rho home, so nothing else of this
// process's own reaches it through the spawn, such as `CARGO_MANIFEST_DIR`,
// which only the test process has (#1659). `env` runs directly, not through
// a shell that would export variables of its own.
// Owner: hook spawn (`run_hook`)
// The lock keeps a test that sets `RHO_HOME` from changing it between the
// spawn's read and the expectation's.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn a_running_handler_sees_only_its_clients_base_set_and_allowlist() {
    let _env = crate::paths::process_env_lock();
    let home = TempDir::new().unwrap();
    let mut hook = hook_running("true", "10s", &["MY_HOOK_TOKEN"], &home);
    hook.executable = which::which("env").expect("the test machine has `env`");
    hook.command = vec![rho_other_agents::paths::display(&hook.executable)];
    let client = Ambient::client(&[
        ("PATH", "/usr/bin:/bin"),
        ("MY_HOOK_TOKEN", "token"),
        ("UNRELATED", "value"),
    ]);

    let output = run_hook(&hook, "{}", &client, rho_sdk::CancellationToken::new())
        .await
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let environment = stdout
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect::<BTreeMap<_, _>>();
    let rho_home = rho_host_process::child_env::rho_home().map(|home| home.display().to_string());
    let expected = [
        ("PATH", "/usr/bin:/bin"),
        ("MY_HOOK_TOKEN", "token"),
        (crate::hooks::IN_HOOK_ENV, "1"),
    ]
    .into_iter()
    .chain(rho_home.as_deref().map(|home| ("RHO_HOME", home)))
    .collect::<BTreeMap<_, _>>();
    assert_eq!(environment, expected);
}

#[tokio::test]
async fn a_handler_runs_in_its_configured_working_directory() {
    let home = TempDir::new().unwrap();
    let hook = hook_running("pwd", "10s", &[], &home);

    let output = run(&hook, "{}").await.unwrap();

    assert_eq!(
        std::fs::canonicalize(String::from_utf8_lossy(&output.stdout).trim()).unwrap(),
        std::fs::canonicalize(hook.working_directory()).unwrap()
    );
}

/// How long a test waits for a hook's child to report in or die before failing.
const TRIPWIRE: Duration = Duration::from_secs(10);

async fn wait_for_pid(path: &Path) -> i32 {
    tokio::time::timeout(TRIPWIRE, async {
        loop {
            if let Ok(contents) = std::fs::read_to_string(path) {
                if let Ok(pid) = contents.trim().parse::<i32>() {
                    return pid;
                }
            }
            // timing-ok: poll interval inside the tripwire timeout
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!("the hook's child never reported its PID within the {TRIPWIRE:?} tripwire")
    })
}

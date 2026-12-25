//! `rho daemon restart` while a program prints a credential.

use std::os::unix::fs::PermissionsExt;

use super::{
    bedrock::{client_with_aws, prompt, start_bedrock_daemon},
    sessions::Sandbox,
    tools::{running, Sleepers},
};

/// Prompts a session whose sign-ins run a program that records its pid and
/// its child's in `pids`, waits for `count` of them, restarts the daemon,
/// and expects none left.
async fn restart_leaves_none(
    sandbox: &Sandbox,
    environment: rho_protocol::ClientEnvironment,
    count: usize,
) {
    let pids = sandbox.workspace.join("pids");
    let client = sandbox.connect().await;
    let session = sandbox
        .new_session_with_environment(&client, environment.clone())
        .await;
    prompt(&client, &session, environment).await;
    let started = sandbox
        .poll_until("the programs to start", async || {
            let written = std::fs::read_to_string(&pids).ok()?;
            (written.ends_with('\n') && written.lines().count() == count).then(|| {
                written
                    .split_whitespace()
                    .map(|pid| pid.parse::<i32>().unwrap())
                    .collect::<Vec<_>>()
            })
        })
        .await;
    let _killed_on_failure = Sleepers(started.clone());

    let restarted = sandbox
        .rho("fixed")
        .args(["daemon", "restart"])
        .status()
        .unwrap();

    assert!(restarted.success());
    let left: Vec<i32> = started.into_iter().filter(|pid| running(*pid)).collect();
    assert!(
        left.is_empty(),
        "{left:?} left; daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

fn hanging(sandbox: &Sandbox) -> String {
    let pids = sandbox.workspace.join("pids");
    format!(
        "PATH=/usr/bin:/bin\nsleep 300 &\necho $$ $! >> '{}'\nwait",
        pids.display()
    )
}

// Covers: a restart ends the `aws` of the turn under way and the one of the
// session's title, which no turn waits for.
// Owner: daemon restart
#[tokio::test]
async fn a_restart_leaves_no_aws_behind() {
    let sandbox = Sandbox::new();
    let environment = client_with_aws(&sandbox, &hanging(&sandbox));
    start_bedrock_daemon(&sandbox).await;
    restart_leaves_none(&sandbox, environment, 2).await;
}

// Covers: a restart ends a custom host's credential command, which goes on
// when no turn waits for it any more.
// Owner: daemon restart
#[tokio::test]
async fn a_restart_leaves_no_credential_command_behind() {
    let sandbox = Sandbox::new();
    let token = sandbox.workspace.join("token");
    std::fs::write(&token, format!("#!/bin/sh\n{}\n", hanging(&sandbox))).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        &sandbox.isolated.config_path,
        format!(
            r#"[model]
provider = "lab"
model = "local"

[providers.custom.lab]
base_url = "http://127.0.0.1:9/v1"
auth = {{ command = ["{}"] }}

[behavior]
credential_store = "file"
permission_mode = "bypass"

[web_search]
mode = "off"
"#,
            token.display()
        ),
    )
    .unwrap();
    let mut command = sandbox.rho("fixed");
    command.env_remove("RHO_AUTOMATION_TEST_MODE");
    sandbox.spawn_daemon(command, &[]).await;
    restart_leaves_none(&sandbox, sandbox.client_environment(), 1).await;
}

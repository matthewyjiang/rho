//! A machine without CA certificates, such as a minimal container, through
//! the real binary and its socket (#2661).

use pretty_assertions::assert_eq;

use super::{
    scripted_host::{Reply, ScriptedHost},
    sessions::{settled_job, Sandbox},
};

// Covers: building an HTTP client without CA certificates keeps a session
// from opening, though its model server speaks plain HTTP and nothing has
// asked for HTTPS.
// Owner: daemon session opening.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_opens_and_answers_without_ca_certificates() {
    let host = ScriptedHost::spawn(&["mock-model"], |_| Reply::Text("answered"));
    let sandbox = Sandbox::new();
    // Web search stays on, so the session builds the web tools' clients too.
    std::fs::write(
        &sandbox.isolated.config_path,
        format!(
            "[model]\nprovider = \"mock\"\nmodel = \"mock-model\"\nauth = \"none\"\n\n{}",
            host.provider_table("mock")
        ),
    )
    .unwrap();
    let mut command = sandbox.rho("fixed");
    // The host answers, not the fixture provider. Naming a bundle keeps the
    // machine's own from being looked for.
    command.env_remove("RHO_AUTOMATION_TEST_MODE").env(
        "SSL_CERT_FILE",
        sandbox.isolated.rho_home().join("no-such-bundle.pem"),
    );
    let (_daemon, client) = sandbox.spawn_daemon(command, &[]).await;

    let session = sandbox.new_session(&client).await;
    sandbox.prompt(&client, &session).await.unwrap();
    let job = settled_job(&sandbox, &client, &session).await;

    assert_eq!(
        job.state,
        rho_protocol::JobState::Completed,
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

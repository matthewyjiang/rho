//! The service's process whose start fails, through the real binary.

use std::os::unix::fs::DirBuilderExt as _;

use super::sessions::Sandbox;

// Covers: a daemon that fails at every start must not have the service's
// manager start it every second for good: it stays a while before it ends.
// Asked to stop meanwhile, it ends at once and as stopped, or launchd would
// start it again and `systemctl stop` would hang.
// Owner: rho's own service, a start that failed.
#[tokio::test]
async fn a_failed_start_of_the_service_waits_until_asked_to_stop() {
    let sandbox = Sandbox::new();
    let state = sandbox.isolated.rho_home().join("daemon");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&state)
        .unwrap();
    std::fs::write(state.join("identity.json"), "{damaged").unwrap();
    let mut daemon = sandbox
        .rho("fixed")
        .args(["daemon", "run"])
        .env("RHO_SERVICE", "1")
        .spawn()
        .unwrap();

    // Logged once it listens for signals.
    sandbox
        .poll_until("the failed start to wait", async || {
            assert_eq!(daemon.try_wait().unwrap(), None, "it ended at once");
            sandbox
                .isolated
                .daemon_log()
                .contains("FAILED_START_WAIT")
                .then_some(())
        })
        .await;
    // SAFETY: `daemon` is this test's child, not waited for yet.
    let asked = unsafe { libc::kill(daemon.id().try_into().unwrap(), libc::SIGTERM) };
    assert_eq!(asked, 0);

    let ended = sandbox
        .poll_until("the process to end", async || daemon.try_wait().unwrap())
        .await;
    assert!(ended.success(), "{ended}");
}

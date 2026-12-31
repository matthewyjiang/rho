//! The daemon's push notifications as a whole: reading push's setup at
//! start and on `rho/device/push/reload` (`devices.rs`) turns them on or
//! off. The sessions schedule each push (`sessions/push.rs`).

impl super::DaemonHost {
    /// Turns push on if it is set up, reading its setup once, off the async
    /// workers: at the daemon's start, beside serving, so hellos name push
    /// from when it has read.
    pub(in crate::app) async fn load_push(&self) {
        let push = std::sync::Arc::clone(&self.push);
        match tokio::task::spawn_blocking(move || reload_push(&push)).await {
            Ok(Ok(true)) => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::push", "push notifications are set up")
            }
            Ok(Ok(false)) => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::push", "push notifications are off")
            }
            Ok(Err(error)) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::push", "push stays off: {error:#}")
            }
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::push", "push stays off: {error}")
            }
        }
        // Also with push off, which leaves nothing due.
        self.sessions.push_what_still_waits();
    }
}

/// Reads push's setup from the credential store rho opened and turns
/// `push` on or off to match, sending to Apple: at the daemon's start and
/// on `rho/device/push/reload`. Blocks on the store.
pub(super) fn reload_push(push: &crate::app::push::Push) -> anyhow::Result<bool> {
    push.reload(
        &rho_sessions::credential_store::UntrackedCredentialStore,
        crate::app::push::sender::Endpoints::apple(),
    )
}

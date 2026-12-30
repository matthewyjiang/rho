//! A recovered process belongs to the same session that started it. Use
//! the normal reopen lock and idle watcher, never a second delivery path.

use rho_protocol::RpcError;
use rho_sdk::SessionId;

use super::{open_failed, unattended::OpenedFor, OpenedSession, Sessions};
use rho_sessions::{session::SessionPersistence, tools::process::helper};

impl Sessions {
    pub(in crate::app::daemon_host) async fn scan_processes(&self) {
        #[cfg(not(target_os = "linux"))]
        helper::image::remember();
        let home = self.rho_home.clone();
        let owners = tokio::task::spawn_blocking(move || helper::Inventory::scan(&home)).await;
        let owners = match owners {
            Ok(Ok(owners)) => owners,
            _ => {
                tracing::warn!("could not scan background process receipts");
                helper::Inventory::default()
            }
        };
        self.background_history.processes().get_or_init(|| owners);
    }

    /// A client or lost-task wake that opens first binds the same receipts
    /// under the session's reopen lock, before its idle watcher starts.
    pub(in crate::app::daemon_host) async fn recover_processes(
        &self,
        reconnect: std::time::Duration,
    ) {
        if self
            .unless_stopping(tokio::time::sleep(reconnect))
            .await
            .is_none()
        {
            return;
        }
        for id in self.unbound_processes() {
            if self.stopping.is_cancelled() {
                return;
            }
            if let Err(error) = self.session_unattended(&id, OpenedFor::Queue).await {
                tracing::warn!(session = %id, %error, "could not reopen session for its background processes");
            }
        }
    }

    pub(super) async fn bind_processes(&self, opened: &OpenedSession) -> Result<(), RpcError> {
        let home = &self.rho_home;
        let (Some(owners), Some(runtime)) = (
            self.background_history.processes().get(),
            opened.engine.as_rho(),
        ) else {
            return Ok(());
        };
        let Some(manager) = runtime.tools().processes() else {
            return Ok(());
        };
        if runtime.persistence() == SessionPersistence::Ephemeral {
            return Ok(());
        }
        let id = runtime.session_id();
        let (receipts, consumed) = super::in_place(|| -> anyhow::Result<_> {
            let receipts = owners.read(home, id)?;
            let consumed = match runtime.saved_file() {
                Some(saved) if !receipts.is_empty() => {
                    saved.consumed_processes(|process| receipts.iter().any(|r| r.id == process))?
                }
                _ => Vec::new(),
            };
            Ok((receipts, consumed))
        })
        .map_err(open_failed)?;
        manager
            .bind_helpers(home, id, receipts, &consumed)
            .await
            .map_err(|error| open_failed(anyhow::Error::msg(error)))
    }

    pub(in crate::app::daemon_host) fn unbound_processes(&self) -> Vec<SessionId> {
        let Some(inventory) = self.background_history.processes().get() else {
            return Vec::new();
        };
        let loaded = self.loaded();
        inventory
            .sessions()
            .into_iter()
            .filter(|id| !loaded.contains_key(id))
            .collect()
    }

    pub(in crate::app::daemon_host) async fn stop_unbound_processes(
        &self,
        ids: Vec<SessionId>,
    ) -> bool {
        let Some(inventory) = self.background_history.processes().get() else {
            return true;
        };
        futures_util::future::join_all(ids.into_iter().map(|id| async move {
            let result = async {
                let receipts = super::in_place(|| inventory.read(&self.rho_home, &id))?;
                helper::stop_unbound(&self.rho_home, &id, receipts).await
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(session = %id, %error, "could not stop background processes");
                return false;
            }
            true
        }))
        .await
        .into_iter()
        .all(|stopped| stopped)
    }

    pub(in crate::app::daemon_host) fn detach_processes(&self) {
        for session in self.loaded().values() {
            if let Some(manager) = session.background.processes() {
                manager.detach_helpers();
            }
        }
    }
}

//! A recovered process belongs to the same session that started it. Use
//! the normal reopen lock and idle watcher, never a second delivery path.

use std::time::Duration;

use rho_protocol::RpcError;
use rho_sdk::SessionId;

use super::{
    super::jobs::SessionJob, engine::Engine, open_failed, unattended::OpenedFor, LoadedSession,
    OpenedSession, Sessions,
};
use rho_sessions::{
    app::triggers::START_GAP,
    session::SessionPersistence,
    tools::process::{helper, ProcessManager},
};

impl Sessions {
    pub(in crate::app::daemon_host) async fn scan_processes(&self) {
        #[cfg(not(target_os = "linux"))]
        helper::image::remember();
        let home = self.rho_home.clone();
        let owners = tokio::task::spawn_blocking(move || helper::Inventory::scan(&home)).await;
        let owners = match owners {
            Ok(Ok(owners)) => owners,
            _ => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::process_recovery", "could not scan background process receipts");
                helper::Inventory::default()
            }
        };
        self.background_history.processes().get_or_init(|| owners);
    }

    /// A client or lost-task wake that opens first binds the same receipts
    /// under the session's reopen lock, before its idle watcher starts.
    pub(in crate::app::daemon_host) async fn recover_processes(&self, reconnect: Duration) {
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
            if self.rests(&id).await {
                continue;
            }
            match self.session_unattended(&id, OpenedFor::Queue).await {
                Ok(session) if self.wakes_for_process(&session) => {
                    let gap = tokio::time::sleep(Duration::from_secs(START_GAP));
                    if self.unless_stopping(gap).await.is_none() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::process_recovery", session = %id, %error, "could not reopen session for its background processes");
                }
            }
        }
    }

    /// Whether just opened `session` starts a turn for a command that ended.
    fn wakes_for_process(&self, session: &LoadedSession) -> bool {
        let ended = |processes: ProcessManager| processes.has_task_result();
        session.idle_wake.is_some()
            && (matches!(self.jobs.session_job(&session.id), SessionJob::Busy(_))
                || session.background.processes().is_some_and(ended))
    }

    pub(super) async fn bind_processes(&self, opened: &OpenedSession) -> Result<(), RpcError> {
        let home = &self.rho_home;
        let engine = &opened.engine;
        let (Some(owners), Some(manager)) = (
            self.background_history.processes().get(),
            engine.processes(),
        ) else {
            return Ok(());
        };
        if engine.persistence() == SessionPersistence::Ephemeral {
            return Ok(());
        }
        let id = engine.session_id();
        let (receipts, consumed) = super::in_place(|| -> anyhow::Result<_> {
            let receipts = owners.read(home, id)?;
            let consumed = match engine.saved_file() {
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

    /// Has the background processes a helper runs for `engine`, of session
    /// `id`, go on without it, for the session's next engine to connect to
    /// ([`Self::bind_processes`]).
    pub(super) fn hand_over_processes(&self, id: &SessionId, engine: &Engine) {
        let (Some(inventory), Some(manager)) = (
            self.background_history.processes().get(),
            engine.processes(),
        ) else {
            return;
        };
        // One just started may not be tracked yet.
        for kept in manager.kept_summaries() {
            if kept.helper && !kept.told {
                inventory.track(id, &kept.summary.process_id);
            }
        }
        manager.detach_helpers();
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
                helper::stop_unbound(&self.rho_home, &id, receipts, &[]).await
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::process_recovery", session = %id, %error, "could not stop background processes");
                return false;
            }
            true
        }))
        .await
        .into_iter()
        .all(|stopped| stopped)
    }

    /// Ends the commands of `deleted` sessions that no daemon opened since the
    /// one that started them, and drops their receipts.
    pub(super) fn end_unbound_processes(&self, deleted: &[&SessionId]) {
        let mut ids = self.unbound_processes();
        ids.retain(|id| deleted.contains(&id));
        let Some(sessions) = self.myself.upgrade().filter(|_| !ids.is_empty()) else {
            return;
        };
        tokio::spawn(async move {
            for id in ids {
                if let Err(error) = sessions.end_processes_of(&id).await {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::process_recovery", session = %id, %error, "could not end a deleted session's background processes");
                }
            }
        });
    }

    async fn end_processes_of(&self, id: &SessionId) -> std::io::Result<()> {
        let Some(inventory) = self.background_history.processes().get() else {
            return Ok(());
        };
        let home = &self.rho_home;
        let receipts = super::in_place(|| inventory.read(home, id))?;
        let processes: Vec<_> = receipts.iter().map(|receipt| receipt.id.clone()).collect();
        helper::stop_unbound(home, id, receipts, &processes).await?;
        super::in_place(|| {
            processes
                .iter()
                .try_for_each(|process| inventory.retire(home, id, process))
        })
    }

    pub(in crate::app::daemon_host) fn detach_processes(&self) {
        for session in self.loaded().values() {
            if let Some(manager) = session.background.processes() {
                manager.detach_helpers();
            }
        }
    }
}

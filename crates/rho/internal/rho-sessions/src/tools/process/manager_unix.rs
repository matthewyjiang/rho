use super::{Got, ProcessManager};
use crate::tools::process::helper::Binding;
use rho_sdk::SessionId;
use std::path::Path;

impl ProcessManager {
    pub async fn bind_helpers(
        &self,
        home: &Path,
        session: &SessionId,
        receipts: Vec<super::super::helper::Receipt>,
        consumed: &[String],
    ) -> Result<(), String> {
        let _bind = self.binding.lock().await;
        if let Some(binding) = &self.inner.lock().unwrap().helpers {
            return if binding.home == home && binding.session == *session {
                Ok(())
            } else {
                Err("process manager already bound to another session".into())
            };
        }
        #[cfg(target_os = "linux")]
        if receipts.is_empty() && !Path::new("/proc/self/exe").exists() {
            tracing::warn!(target: "rho_coding_agent::tools::process::manager::unix", "no /proc/self/exe; background commands in this session cannot survive a daemon restart");
            return Ok(());
        }
        let binding = Binding::new(home, session);
        let records = binding
            .recover(receipts, consumed, self.exited.clone())
            .await
            .map_err(|error| format!("could not reconnect process helper: {error}"))?;
        let mut inner = self.inner.lock().unwrap();
        if inner.detached {
            return Err("process manager detached".into());
        }
        inner.helpers = Some(binding);
        for record in records {
            let id = record.lock().unwrap().id.clone();
            inner.records.entry(id).or_insert(record);
        }
        self.started.notify_waiters();
        self.exited.notify_waiters();
        Ok(())
    }

    /// Restart disconnects rather than shutting down the helper's command.
    pub fn detach_helpers(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.helpers = None;
        for record in inner.records.values() {
            let mut record = record.lock().unwrap();
            if record.is_helper_backed() {
                record.stop = None;
                record.notify.notify_waiters();
            }
        }
        inner.detached = true;
    }

    pub(crate) fn pending_helper_results(&self, notices_only: bool) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .records
            .values()
            .filter_map(|record| {
                let record = record.lock().unwrap();
                let saved = if notices_only {
                    record.got == Got::AsNotice
                } else {
                    record.got != Got::NotYet
                };
                (record.is_helper_backed() && !record.told && saved).then(|| record.id.clone())
            })
            .collect()
    }
}

//! Shared settings need the document as it is now and a write that
//! refuses any intervening change, even outside the named settings.

use rho_protocol::{ErrorCode, RpcError};

use super::{being_saved, file, AgentFile, ConfigStore, ConfigUnloaded, Contents, WriterRun};
use rho_atomic_file::{ReplaceError, Replacement};
use rho_sessions::{config::ConfigDocument, settled_file};

/// A failed replacement may have displaced a hand edit. Only a fresh
/// read can tell whether our change landed in that case.
#[derive(Debug)]
pub(in crate::app::daemon_host) enum WriteOutcome {
    Saved,
    Stranded(RpcError),
}

/// A save in progress delays every item in an exchange. Other failures
/// may affect only the item being written.
#[derive(Debug)]
pub(in crate::app::daemon_host) enum SnapshotError {
    StillSaving(RpcError),
    Other(RpcError),
}

impl From<ConfigUnloaded> for SnapshotError {
    fn from(error: ConfigUnloaded) -> Self {
        match error {
            ConfigUnloaded::Saving { .. } => Self::StillSaving(being_saved(error)),
            ConfigUnloaded::Invalid { .. } | ConfigUnloaded::From2x(_) => {
                Self::Other(RpcError::new(ErrorCode::ConfigInvalid, error.to_string()))
            }
        }
    }
}

impl From<RpcError> for SnapshotError {
    fn from(error: RpcError) -> Self {
        Self::Other(error)
    }
}

impl From<SnapshotError> for RpcError {
    fn from(error: SnapshotError) -> Self {
        match error {
            SnapshotError::StillSaving(error) | SnapshotError::Other(error) => error,
        }
    }
}

#[cfg(test)]
use super::super::shared_setup::saving_tests::replace;
#[cfg(not(test))]
use settled_file::replace;

impl ConfigStore {
    /// Keep absence distinct from empty text, both for conditional creation
    /// and when a failed replacement left the whole file in a backup.
    async fn shared_text(
        &self,
        file: &mut AgentFile,
        recovery: Option<&str>,
    ) -> Result<Option<String>, SnapshotError> {
        let read = settled_file::read_async(&self.agent_path).await;
        file.saving_at = read
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ResourceBusy)
            .then(std::time::Instant::now);
        if file.saving_at.is_some() {
            return Err(self.saving().into());
        }
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                let why = error.to_string();
                // Told to those who show the settings, as any read does.
                self.take_read(Contents::Unreadable(why.clone()))?;
                return Err(RpcError::new(ErrorCode::InternalError, why).into());
            }
        };
        if let (None, Some(message)) = (&read, recovery) {
            return Err(RpcError::new(ErrorCode::ConfigConflict, message).into());
        }
        Ok(read)
    }

    pub(in crate::app::daemon_host) async fn shared_document(
        &self,
        recovery: Option<&str>,
    ) -> Result<ConfigDocument, SnapshotError> {
        let mut file = self.lock_agent().await?;
        let text = self
            .shared_text(&mut file, recovery)
            .await?
            .unwrap_or_default();
        let doc = ConfigDocument::parse(&text);
        self.take_read(Contents::Text(text))?;
        doc.map_err(|_| RpcError::new(ErrorCode::ConfigInvalid, "invalid config.toml").into())
    }

    /// Writes `next`, a checked edit of `expected`. A decision made against
    /// a snapshot can depend on more than the settings revision (e.g. an
    /// alias or provider table). Compare the
    /// entire document under both locks, with no writer-run exemption.
    pub(in crate::app::daemon_host) async fn set_agent_if_unchanged(
        &self,
        expected: &ConfigDocument,
        next: &ConfigDocument,
        recovery: Option<&str>,
    ) -> Result<WriteOutcome, SnapshotError> {
        let changed = || {
            RpcError::new(
                ErrorCode::ConfigConflict,
                "config.toml changed; read the settings again",
            )
        };
        let mut file = self.lock_agent().await?;
        let path = &self.agent_path;
        let _lock = file::edit_lock(path)?;
        let read = self.shared_text(&mut file, recovery).await?;
        if read.as_deref().unwrap_or_default() != expected.source() {
            return Err(changed().into());
        }
        // Even a disjoint hand edit can change what requires approval.
        // Never merge this decision into a document we didn't check.
        let text = next.text();
        let outcome = match replace(path, read.as_deref(), &text) {
            Ok(Replacement::Changed) => return Err(changed().into()),
            Ok(Replacement::Done) => {
                self.take_read(Contents::Text(text))?;
                WriteOutcome::Saved
            }
            Err(ReplaceError::Io(error)) => {
                return Err(RpcError::new(ErrorCode::InternalError, error.to_string()).into())
            }
            Err(ReplaceError::Stranded { kept, error }) => {
                *self.seen() = None;
                tracing::error!(target: "rho_coding_agent::app::daemon_host::settings::shared", %error, path = %kept.display(), "another edit could not be put back after writing shared settings");
                WriteOutcome::Stranded(RpcError::new(
                    ErrorCode::InternalError,
                    format!(
                        "Restore your saved settings from {} to {} before choosing a value.",
                        kept.display(),
                        self.shown_path()
                    ),
                ))
            }
        };
        file.run = WriterRun::default();
        Ok(outcome)
    }
}

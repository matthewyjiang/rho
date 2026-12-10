//! The models an ACP agent offers, as its sessions last showed them, kept so
//! a client can pick one before a session on its runtime runs.
//!
//! Some agents name their models only in a select option of a session
//! (agy's `model`, Devin's `devin_version`). Every new session Rho opens on
//! such an agent, by any Rho process, records the options it offered before
//! Rho set any (`AcpAgentPolicy::config_seen`), into the runtime's
//! [`SeenModelsCache`].

use std::path::PathBuf;

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigSelectOption, SessionConfigSelectOptions,
};
use serde::{Deserialize, Serialize};

/// Where one runtime keeps the models its agent last offered, and the
/// select option that names them.
pub(crate) struct SeenModelsCache {
    /// The select option whose values are the agent's models.
    pub(crate) option: &'static str,
    /// The file under rho's cache directory.
    pub(crate) file: &'static str,
    /// The runtime, as its log lines name it.
    pub(crate) runtime: &'static str,
}

/// An agent's models as one session offered them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SeenModels {
    pub(crate) models: Vec<SeenModel>,
    /// The model the session was on before Rho chose one, which a new
    /// session opens on.
    pub(crate) default: String,
    /// Unix seconds.
    pub(crate) seen_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SeenModel {
    /// The option's value, the id a session takes.
    pub(crate) model: String,
    /// The agent's name for it.
    pub(crate) name: String,
}

impl SeenModels {
    /// The models in `options`' select `option`, grouped or not; `None`
    /// without one.
    pub(crate) fn from_options(
        options: &[SessionConfigOption],
        option: &str,
        seen_at: u64,
    ) -> Option<Self> {
        let option = options
            .iter()
            .find(|candidate| candidate.id.0.as_ref() == option)?;
        let SessionConfigKind::Select(select) = &option.kind else {
            return None;
        };
        let seen = |option: &SessionConfigSelectOption| SeenModel {
            model: option.value.to_string(),
            name: option.name.clone(),
        };
        let models = match &select.options {
            SessionConfigSelectOptions::Ungrouped(options) => options.iter().map(seen).collect(),
            SessionConfigSelectOptions::Grouped(groups) => groups
                .iter()
                .flat_map(|group| &group.options)
                .map(seen)
                .collect(),
            _ => return None,
        };
        Some(Self {
            models,
            default: select.current_value.to_string(),
            seen_at,
        })
    }
}

impl SeenModelsCache {
    /// Keeps the models in `options`, if they name any, as the last seen.
    /// A failure is logged: the cache never fails a run.
    pub(crate) fn record(&self, options: &[SessionConfigOption]) {
        let Some(seen) =
            SeenModels::from_options(options, self.option, crate::export::now_unix_secs())
        else {
            return;
        };
        // Losing it to a crash only lists the models as unlisted again.
        let written = self.path().and_then(|path| {
            let bytes = serde_json::to_vec(&seen)?;
            crate::config_writer::write_bytes_atomically_with_durability(
                &path,
                &bytes,
                crate::config_writer::WriteDurability::Replaceable,
            )?;
            Ok(())
        });
        if let Err(error) = written {
            tracing::warn!(
                "{}: could not keep the models it offered: {error:#}",
                self.runtime
            );
        }
    }

    /// The models [`Self::record`] last kept, if any.
    pub(crate) fn last_seen(&self) -> Option<SeenModels> {
        let path = self.path().ok()?;
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(
                    "{}: could not read {}: {error}",
                    self.runtime,
                    path.display()
                );
                return None;
            }
        };
        serde_json::from_slice(&bytes)
            .inspect_err(|error| {
                tracing::warn!(
                    "{}: could not read {}: {error}",
                    self.runtime,
                    path.display()
                );
            })
            .ok()
    }

    fn path(&self) -> anyhow::Result<PathBuf> {
        Ok(crate::paths::rho_dir()?.join("cache").join(self.file))
    }
}

#[cfg(test)]
#[path = "seen_models_tests.rs"]
mod tests;

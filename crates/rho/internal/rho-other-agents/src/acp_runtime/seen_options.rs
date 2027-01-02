//! The select options an ACP agent offers a new session, as its sessions
//! last showed them, kept so a client can choose among them before a
//! session on its runtime runs: its models, and the options a session opens
//! with (`crate::runtime_options`).
//!
//! Every new session Rho opens on such an agent, by any Rho process,
//! records the options it offered, each as it was before Rho set it
//! (`AcpAgentPolicy::config_seen`, or `AcpAgentPolicy::new_session_told` for
//! an agent that offers some late), into the runtime's
//! [`SeenOptionsCache`].

use std::path::PathBuf;

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions,
};
use serde::{Deserialize, Serialize};

use super::seen_models::SeenModels;

/// Where one runtime keeps the select options its agent last offered.
pub struct SeenOptionsCache {
    /// The file under rho's cache directory.
    pub(crate) file: &'static str,
    /// The runtime, as its log lines name it.
    pub(crate) runtime: &'static str,
}

/// An agent's options as one new session offered them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeenOptions {
    /// As the agent sent them, before Rho set any.
    pub options: Vec<SessionConfigOption>,
    /// Unix seconds.
    pub seen_at: u64,
}

impl SeenOptions {
    /// The models in the select option `option`, if they offered it.
    pub fn models(&self, option: &str) -> Option<SeenModels> {
        SeenModels::from_options(&self.options, option, self.seen_at)
    }
}

/// One select option an agent offers, read: the only kind of option a
/// session sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub(crate) category: Option<SessionConfigOptionCategory>,
    /// The value a session is on, before Rho set any for a new one.
    pub current: String,
    /// Every value it takes, grouped or not, in the agent's order.
    pub values: Vec<SelectValue>,
}

/// One value a [`SelectOption`] takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectValue {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

impl SelectOption {
    /// `option` read, `None` for another kind than a select, including a
    /// kind a later ACP adds.
    pub(crate) fn read(option: &SessionConfigOption) -> Option<Self> {
        let SessionConfigKind::Select(select) = &option.kind else {
            return None;
        };
        let value = |value: &SessionConfigSelectOption| SelectValue {
            value: value.value.to_string(),
            name: value.name.clone(),
            description: value.description.clone(),
        };
        let values = match &select.options {
            SessionConfigSelectOptions::Ungrouped(values) => values.iter().map(value).collect(),
            SessionConfigSelectOptions::Grouped(groups) => groups
                .iter()
                .flat_map(|group| &group.options)
                .map(value)
                .collect(),
            _ => return None,
        };
        Some(Self {
            id: option.id.to_string(),
            name: option.name.clone(),
            description: option.description.clone(),
            category: option.category.clone(),
            current: select.current_value.to_string(),
            values,
        })
    }
}

/// The model a session is on, which its select option of category or id
/// `model` among `options` shows, if it offers one: agy gives it no category.
pub(crate) fn current_model(options: &[SessionConfigOption]) -> Option<String> {
    options
        .iter()
        .filter_map(SelectOption::read)
        .find(|option| {
            option.category == Some(SessionConfigOptionCategory::Model) || option.id == "model"
        })
        .map(|option| option.current)
}

impl SeenOptionsCache {
    /// Keeps `options` as the last seen, unless the agent offered none,
    /// which keeps the ones seen before. A failure is logged: the cache
    /// never fails a run.
    pub(crate) fn record(&self, options: &[SessionConfigOption]) {
        if options.is_empty() {
            return;
        }
        let seen = SeenOptions {
            options: options.to_vec(),
            seen_at: crate::subagent::unix_now_secs(),
        };
        // Losing it to a crash only lists the options as unseen again.
        let written = self.path().and_then(|path| {
            let bytes = serde_json::to_vec(&seen)?;
            rho_atomic_file::write_bytes_atomically_with_durability(
                &path,
                &bytes,
                rho_atomic_file::WriteDurability::Replaceable,
            )?;
            Ok(())
        });
        if let Err(error) = written {
            tracing::warn!(target: "rho_coding_agent::acp_runtime::seen_options",
                "{}: could not keep the options it offered: {error:#}",
                self.runtime
            );
        }
    }

    /// The options [`Self::record`] last kept, if any.
    pub fn last_seen(&self) -> Option<SeenOptions> {
        let path = self.path().ok()?;
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::acp_runtime::seen_options",
                    "{}: could not read {}: {error}",
                    self.runtime,
                    path.display()
                );
                return None;
            }
        };
        serde_json::from_slice(&bytes)
            .inspect_err(|error| {
                tracing::warn!(target: "rho_coding_agent::acp_runtime::seen_options",
                    "{}: could not read {}: {error}",
                    self.runtime,
                    path.display()
                );
            })
            .ok()
    }

    fn path(&self) -> anyhow::Result<PathBuf> {
        Ok(crate::paths::state_path(&crate::paths::rho_dir()?, "cache").join(self.file))
    }
}

//! What an MCP server is set to: by `rho mcp serve`'s flags, or by the
//! daemon's private listen record (`app::daemon_listen`) for the one it runs
//! itself. What neither says is the same default.

use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

use super::watch;
use crate::{
    app::{
        config_repository::ConfigRepository,
        session_control::{Limits, DEFAULT_MAX_SESSIONS},
    },
    config::DEFAULT_MAX_SESSION_DEPTH,
};

/// What was set, as the record's `mcp` says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// What the server calls itself; the host's name when absent.
    #[serde(
        default,
        deserialize_with = "name",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) name: Option<String>,
    /// How many sessions each token may have running at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_sessions: Option<u32>,
    /// The deepest a session a call starts may run;
    /// `behavior.max_session_depth` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_depth: Option<u32>,
    /// How many sessions each token may watch at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_watches: Option<u32>,
}

/// What a server runs with.
#[derive(Clone, Debug)]
pub(crate) struct Terms {
    /// The name webhook news says it is from.
    pub(crate) name: String,
    /// What every call is held to.
    pub(crate) limits: Limits,
    pub(crate) max_watches: u32,
}

impl Settings {
    /// These, with the defaults for what was not set, reading the config at
    /// `config`, or the user's. Blocking.
    pub(crate) fn resolve(self, config: Option<PathBuf>) -> Terms {
        let max_sessions = self.max_sessions.unwrap_or(DEFAULT_MAX_SESSIONS);
        Terms {
            name: self
                .name
                .unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned()),
            limits: Limits {
                max_sessions: Some(max_sessions),
                max_depth: self
                    .max_depth
                    .unwrap_or_else(|| configured_max_depth(config)),
            },
            max_watches: self
                .max_watches
                .unwrap_or_else(|| watch::default_max_watches(max_sessions)),
        }
    }
}

/// The config's `behavior.max_session_depth`. A config that does not load
/// leaves the default, said in a warning, as it leaves the credential store
/// unread: a stdio host still drives this machine's sessions.
fn configured_max_depth(config: Option<PathBuf>) -> u32 {
    match ConfigRepository::new(config).load() {
        Ok(config) => config.max_session_depth,
        Err(error) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                max_depth = DEFAULT_MAX_SESSION_DEPTH,
                "could not read `behavior.max_session_depth`; an MCP server that was given no depth of its own starts sessions no deeper than the default"
            );
            DEFAULT_MAX_SESSION_DEPTH
        }
    }
}

/// A name, which says something.
fn name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let name = String::deserialize(deserializer)?;
    if name.trim().is_empty() {
        return Err(serde::de::Error::custom("an empty name"));
    }
    Ok(Some(name))
}

//! What a person chose for the sessions a session starts through session
//! control (the `sessions` tool's `new`): the permission mode, the
//! runtime and model, and the reasoning level, they open with. A host sets it
//! (`rho/session/configure`), never a tool the model calls; the daemon
//! applies it to each session it opens under this one
//! (`daemon_host/sessions/new.rs`), and that session keeps it as its own
//! choice, so the sessions it starts in turn open with it too: in this
//! record on rho's loop, in its folder on another runtime
//! (`daemon_host/sessions/acp_turns/started.rs`). A
//! fork keeps the choice of the session it forks. A session takes a copy
//! of the choice as it opens: changing the starter's choice later does not
//! change what the sessions it already started hand to the sessions they
//! start.
//!
//! The choice rides in snapshot metadata under a key of its own, which
//! every durable save rewrites, apart from the session's own settings
//! (`saved_settings.rs`): setting it never makes a session that follows the
//! config keep its own settings. Every host that opens the session restores
//! it, so none of their saves drops it. A record this rho cannot read is
//! kept as it was saved ([`StartedSessions::Unreadable`]).

use rho_sdk::{ReasoningLevel, SessionSnapshot};
use serde::{Deserialize, Serialize};

use super::{SessionRuntime, SettingChangeError};
use crate::{
    agent::{configured_model, configured_model::ConfiguredModel, AgentRuntime, ModelPolicy},
    config::Config,
    permission::PermissionMode,
    session::Session as StoredSession,
};

/// The snapshot metadata key of a session's [`StartedSessionDefaults`].
pub(super) const STARTED_SESSION_DEFAULTS_METADATA: &str = "rho.session.started_session_defaults";

/// The permission mode, runtime, model and reasoning level the sessions a
/// session starts open with, as its file keeps them. A part left `None`
/// leaves it to the config those sessions open with. A record with a field
/// this rho does not know, as a newer one may save, does not read: reading
/// it would drop that field, so a rho that predates `runtime` refuses to
/// start sessions under a choice of another runtime rather than start them
/// on its own loop, and one that predates `reasoning` those under a chosen
/// level. Each part is saved only when chosen, so a choice without it reads
/// in a rho that predates it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartedSessionDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) permission_mode: Option<StartedMode>,
    /// The runtime they run on, on another than rho's as its built-in agent
    /// or the agent that reports to its starter; saved only then, so a choice of rho's loop reads in a rho that
    /// predates the field.
    #[serde(default, skip_serializing_if = "is_rho")]
    pub(crate) runtime: AgentRuntime,
    /// One of `runtime`'s models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<StartedModel>,
    /// The level they reason at, each at the nearest its model takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning: Option<ReasoningLevel>,
}

fn is_rho(runtime: &AgentRuntime) -> bool {
    *runtime == AgentRuntime::Rho
}

/// A chosen permission mode, saved as [`PermissionMode::as_str`] names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(crate) enum StartedMode {
    Known(PermissionMode),
    /// A name this rho does not know, as a newer one may have saved. Kept
    /// as it was read, so a save does not erase it, and no session opens in
    /// it: the daemon refuses to start one under it.
    Unknown(String),
}

impl From<String> for StartedMode {
    fn from(name: String) -> Self {
        PermissionMode::ALL
            .into_iter()
            .find(|mode| mode.as_str() == name)
            .map_or(Self::Unknown(name), Self::Known)
    }
}

impl From<StartedMode> for String {
    fn from(mode: StartedMode) -> Self {
        match mode {
            StartedMode::Known(mode) => mode.as_str().to_owned(),
            StartedMode::Unknown(name) => name,
        }
    }
}

/// A model by its provider and the provider's model id. Each started
/// session runs it on an auth that has credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartedModel {
    pub(crate) provider: String,
    pub(crate) model: String,
}

/// What the sessions a session starts open with, as the session holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StartedSessions {
    /// A choice this rho reads; [`StartedSessionDefaults::default`] when
    /// nothing is chosen.
    Chosen(StartedSessionDefaults),
    /// A record the session's file keeps that this rho could not read, as
    /// it was saved, or `None` when the file itself did not read. Every
    /// save writes it back as it was, so a rho that reads it still finds
    /// it, and the daemon starts no session under it: it may choose a
    /// stricter mode than the config's. Setting the mode for the sessions
    /// this one starts replaces it, and clearing that mode removes it.
    Unreadable(Option<String>),
}

impl Default for StartedSessions {
    fn default() -> Self {
        Self::Chosen(StartedSessionDefaults::default())
    }
}

impl StartedSessions {
    /// What the session saved under `id` in workspace `cwd` keeps, read
    /// without opening it, which another process may hold. An error when
    /// nothing is saved there or its file does not read.
    pub(crate) fn saved_by_id(cwd: &std::path::Path, id: &str) -> anyhow::Result<Self> {
        StoredSession::session_metadata_by_id(cwd, id, STARTED_SESSION_DEFAULTS_METADATA)
            .map(Self::read)
    }

    /// What `stored`'s file keeps; [`Self::Unreadable`] when the file does
    /// not read.
    pub(crate) fn saved_in(stored: &StoredSession) -> Self {
        match stored.session_metadata(STARTED_SESSION_DEFAULTS_METADATA) {
            Ok(record) => Self::read(record),
            Err(error) => {
                tracing::warn!(
                    error = format!("{error:#}"),
                    "could not read what the sessions this one starts open with; none will start until a person sets their permission mode again"
                );
                Self::Unreadable(None)
            }
        }
    }

    /// The choice `record` holds: none without a record, and
    /// [`Self::Unreadable`], keeping it, for one this rho cannot read,
    /// such as one with a field it does not know or one that is not a JSON
    /// object (serde would read `[]` as a struct with nothing chosen).
    pub(crate) fn read(record: Option<String>) -> Self {
        let Some(record) = record else {
            return Self::default();
        };
        let decoded = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&record)
            .and_then(|object| serde_json::from_value(serde_json::Value::Object(object)));
        match decoded {
            Ok(defaults) => Self::Chosen(defaults),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "could not read the saved choice of what the sessions this one starts open with; it is kept as saved, and none will start until a person sets their permission mode again"
                );
                Self::Unreadable(Some(record))
            }
        }
    }

    /// `snapshot` with this choice in its metadata. Nothing chosen writes
    /// no record where the snapshot has none, and an empty one where it
    /// has one, as a reopened session's snapshot does, so a cleared choice
    /// stays cleared. An unreadable record is written back as it was read.
    pub(super) fn decorate(&self, snapshot: SessionSnapshot) -> SessionSnapshot {
        let record = match self {
            Self::Chosen(defaults) => {
                if *defaults == StartedSessionDefaults::default()
                    && !snapshot
                        .metadata()
                        .contains_key(STARTED_SESSION_DEFAULTS_METADATA)
                {
                    return snapshot;
                }
                serde_json::to_string(defaults).expect("the choice holds only plain values")
            }
            Self::Unreadable(Some(record)) => record.clone(),
            Self::Unreadable(None) => return snapshot,
        };
        snapshot.with_metadata(STARTED_SESSION_DEFAULTS_METADATA, record)
    }

    /// This choice with `mode` as its permission mode, the config's when
    /// `None`. One that did not read is replaced whole, its model and
    /// reasoning level included.
    pub(crate) fn with_permission_mode(&self, mode: Option<PermissionMode>) -> Self {
        let kept = match self {
            Self::Chosen(defaults) => defaults.clone(),
            Self::Unreadable(_) => StartedSessionDefaults::default(),
        };
        Self::Chosen(StartedSessionDefaults {
            permission_mode: mode.map(StartedMode::Known),
            ..kept
        })
    }

    /// This choice with `runtime`, and `model` as its model there, that
    /// runtime's default when `None`, as [`Self::updated`] takes it.
    pub(crate) fn with_runtime(
        &self,
        runtime: AgentRuntime,
        model: Option<StartedModel>,
    ) -> Result<Self, SettingChangeError> {
        self.updated(|defaults| StartedSessionDefaults {
            runtime,
            model,
            ..defaults
        })
    }

    /// This choice with `reasoning` as its level, the config's when `None`,
    /// as [`Self::updated`] takes it.
    pub(crate) fn with_reasoning(
        &self,
        reasoning: Option<ReasoningLevel>,
    ) -> Result<Self, SettingChangeError> {
        self.updated(|defaults| StartedSessionDefaults {
            reasoning,
            ..defaults
        })
    }

    /// The choice `update` makes of this one. One that did not read is
    /// [`SettingChangeError::Unsupported`]: keeping its mode is not
    /// possible, and dropping it could loosen it; only a permission mode
    /// replaces it.
    fn updated(
        &self,
        update: impl FnOnce(StartedSessionDefaults) -> StartedSessionDefaults,
    ) -> Result<Self, SettingChangeError> {
        match self {
            Self::Chosen(defaults) => Ok(Self::Chosen(update(defaults.clone()))),
            Self::Unreadable(_) => Err(SettingChangeError::Unsupported(
                UNREADABLE_CHOICE_CHANGE.to_owned(),
            )),
        }
    }
}

/// Why a change to part of the choice for started sessions, other than
/// their permission mode, is refused while the saved choice does not read.
const UNREADABLE_CHOICE_CHANGE: &str = "could not read the choice saved for the sessions this one starts, as when a newer rho saved it; set their permission mode first, which replaces it";

impl SessionRuntime {
    /// What the sessions this session starts open with.
    pub(crate) fn started_session_defaults(&self) -> &StartedSessions {
        &self.started_sessions
    }

    /// The override from the same config the agent bound with, not a later
    /// process config or the conversation model it may have inherited.
    fn agent_model_override(&self) -> Option<ConfiguredModel> {
        let config = self.agent.rho_config()?;
        configured_model(self.agent.definition(), &config.internal_agents)
            .expect("binding checked the agent's configured model")
    }

    /// Whether the agent the session runs as names its own reasoning level,
    /// which a chosen level for started sessions does not replace.
    pub(crate) fn agent_pins_reasoning(&self) -> bool {
        self.agent.definition().reasoning().is_some()
            || self
                .agent_model_override()
                .is_some_and(|entry| entry.reasoning.is_some())
    }

    /// Whether the agent the session runs as names its own model, which a
    /// chosen model for started sessions does not replace: any agent that
    /// names one, preferred ([`ModelPolicy::Prefer`]) or required, keeps it.
    pub(crate) fn agent_pins_model(&self) -> bool {
        !matches!(
            self.agent.definition().model_policy().as_ref(),
            ModelPolicy::Inherit
        ) || self.agent_model_override().is_some()
    }

    /// Opens the sessions this session starts in `mode`, or as the config
    /// says when `None`, and saves the choice when it changed. A mode this
    /// session's config could not run, such as auto without a
    /// permission-classifier model, is [`SettingChangeError::Unsupported`],
    /// and the choice stays as it was: every session it starts would fail
    /// to open in it. A saved choice that did not read is replaced whole,
    /// its model and reasoning level included.
    pub(crate) fn set_started_session_permission_mode(
        &mut self,
        mode: Option<PermissionMode>,
        process_config: &Config,
    ) -> Result<(), SettingChangeError> {
        if let Some(mode) = mode {
            self.config_for_mode(mode, process_config)?;
        }
        self.change_started_sessions(self.started_sessions.with_permission_mode(mode))
    }

    /// Opens the sessions this session starts on `runtime` and on `model`,
    /// that runtime's default when `None`, and
    /// saves the choice when it changed. The caller has checked that `model`
    /// is one of `runtime`'s. While a saved choice does not read,
    /// [`SettingChangeError::Unsupported`]: keeping its mode is not
    /// possible, and dropping it could loosen it.
    pub(crate) fn set_started_session_runtime(
        &mut self,
        runtime: AgentRuntime,
        model: Option<StartedModel>,
    ) -> Result<(), SettingChangeError> {
        self.change_started_sessions(self.started_sessions.with_runtime(runtime, model)?)
    }

    /// Runs the sessions this session starts at `level`, or the config's
    /// when `None`, and saves the choice when it changed. While a saved
    /// choice does not read, [`SettingChangeError::Unsupported`], as
    /// [`Self::set_started_session_runtime`] is.
    pub(crate) fn set_started_session_reasoning(
        &mut self,
        level: Option<ReasoningLevel>,
    ) -> Result<(), SettingChangeError> {
        self.change_started_sessions(self.started_sessions.with_reasoning(level)?)
    }

    /// Takes `started` and saves it, unless it is what the session has: a
    /// change that changes nothing writes nothing. A failed save keeps the
    /// choice as it was, so no client is told of one that was not saved.
    fn change_started_sessions(
        &mut self,
        started: StartedSessions,
    ) -> Result<(), SettingChangeError> {
        if self.started_sessions == started {
            return Ok(());
        }
        let previous = std::mem::replace(&mut self.started_sessions, started);
        if let Err(error) = self.save_state() {
            self.started_sessions = previous;
            return Err(SettingChangeError::Apply(error));
        }
        Ok(())
    }

    /// Takes `saved`, the choice a file keeps ([`StartedSessions::saved_in`]):
    /// the session's own or, for a fork, that of the session it forks. A
    /// mode this rho does not know is kept as it was read (see
    /// [`StartedMode::Unknown`]), and so is a record that does not read
    /// (see [`StartedSessions::Unreadable`]).
    pub(super) fn restore_started_session_defaults(&mut self, saved: StartedSessions) {
        if let StartedSessions::Chosen(StartedSessionDefaults {
            permission_mode: Some(StartedMode::Unknown(name)),
            ..
        }) = &saved
        {
            tracing::warn!(
                permission_mode = %name,
                "the permission mode chosen for the sessions this one starts is unknown to this rho; none will start until a person chooses another"
            );
        }
        self.started_sessions = saved;
    }
}

//! The record for future children. A follower keeps a downgrade copy in
//! the original format. An older writer that changes it invalidates the mark.

use std::sync::{Arc, Mutex, Weak};

use rho_sdk::{ReasoningLevel, SessionSnapshot};
use serde::{Deserialize, Serialize};

use super::{SessionRuntime, SettingChangeError};
use crate::{
    agent::{configured_model, configured_model::ConfiguredModel, AgentRuntime, ModelPolicy},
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
    /// or the agent that reports to its starter; saved only then, so a
    /// choice of rho's loop reads in a rho that predates the field.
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

const FOLLOWING: &str = "rho.session.follows_starter";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChildChoice {
    #[default]
    Unset,
    Own(StartedSessions),
    Following(StartedSessionDefaults),
}

impl ChildChoice {
    pub(crate) fn read(record: Option<String>, mark: Option<&str>) -> Self {
        let Some(record) = record else {
            return Self::Unset;
        };
        let follows = mark == Some(record.as_str());
        match StartedSessions::read(Some(record)) {
            StartedSessions::Chosen(choice) if follows => Self::Following(choice),
            choice => Self::Own(choice),
        }
    }

    pub(crate) fn saved_in(stored: &StoredSession) -> anyhow::Result<Self> {
        stored.with_session_tree(|tree| {
            Ok(Self::read(
                tree.newest_node_metadata(STARTED_SESSION_DEFAULTS_METADATA)
                    .map(str::to_owned),
                tree.newest_node_metadata(FOLLOWING),
            ))
        })
    }

    pub(crate) fn saved_by_id(cwd: &std::path::Path, id: &str) -> anyhow::Result<Self> {
        let [record, mark] =
            StoredSession::metadata_by_id(cwd, id, [STARTED_SESSION_DEFAULTS_METADATA, FOLLOWING])?;
        Ok(Self::read(record, mark.as_deref()))
    }

    pub(crate) fn local(&self) -> StartedSessions {
        match self {
            Self::Own(choice) => choice.clone(),
            Self::Unset => StartedSessions::default(),
            Self::Following(copy) => StartedSessions::Chosen(copy.clone()),
        }
    }

    pub(crate) fn record(&self) -> Option<String> {
        match self {
            Self::Own(StartedSessions::Chosen(choice)) | Self::Following(choice) => {
                Some(serde_json::to_string(choice).expect("plain values"))
            }
            Self::Own(StartedSessions::Unreadable(record)) => record.clone(),
            Self::Unset => None,
        }
    }

    fn metadata<'a>(&self, record: &'a str) -> [(&'static str, &'a str); 2] {
        let mark = if matches!(self, Self::Following(_)) {
            record
        } else {
            ""
        };
        [
            (STARTED_SESSION_DEFAULTS_METADATA, record),
            (FOLLOWING, mark),
        ]
    }

    fn decorate(&self, mut snapshot: SessionSnapshot) -> SessionSnapshot {
        if let Some(record) = self.record() {
            for (key, value) in self.metadata(&record) {
                snapshot = snapshot.with_metadata(key, value);
            }
        }
        snapshot
    }

    pub(crate) fn save(
        &self,
        stored: &StoredSession,
        initial: Option<&SessionSnapshot>,
    ) -> anyhow::Result<()> {
        let record = self
            .record()
            .ok_or_else(|| anyhow::anyhow!("missing child settings"))?;
        if !stored.replace_session_metadata(&self.metadata(&record))? {
            let snapshot = initial.ok_or_else(|| anyhow::anyhow!("session has no snapshot"))?;
            stored.save_snapshot(&self.decorate(snapshot.clone()), &[])?;
        }
        Ok(())
    }
}

/// Shared with the turn's checkpoint store. The lock spans decoration AND
/// commit, so even an already-prepared checkpoint cannot undo a change.
#[derive(Clone, Default)]
pub(super) struct SharedChoice(Arc<Mutex<ChildChoice>>);

impl SharedChoice {
    pub(super) fn commit<T>(
        &self,
        snapshot: SessionSnapshot,
        save: impl FnOnce(&SessionSnapshot) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let choice = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        save(&choice.decorate(snapshot))
    }
}

/// The daemon can edit the record during a turn but cannot keep the
/// session's writer lease alive after unload.
pub(crate) struct ChoiceEditor {
    choice: SharedChoice,
    storage: Weak<super::SessionStorage>,
    initial: Option<SessionSnapshot>,
}

impl ChoiceEditor {
    pub(crate) fn read(&self) -> ChildChoice {
        self.choice
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn save(&self, next: ChildChoice) -> anyhow::Result<()> {
        let mut choice = self
            .choice
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let storage = self
            .storage
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("session unloaded"))?;
        if let Some(stored) = storage.ensure_file()? {
            next.save(stored, self.initial.as_ref())?;
        }
        *choice = next;
        Ok(())
    }
}

impl SessionRuntime {
    pub(crate) fn choice_editor(&self) -> ChoiceEditor {
        ChoiceEditor {
            choice: self.started_sessions.clone(),
            storage: Arc::downgrade(&self.storage),
            initial: self
                .storage
                .file()
                .is_none_or(|stored| {
                    stored
                        .with_session_tree(|tree| Ok(tree.active_leaf_id().is_none()))
                        .unwrap_or(false)
                })
                .then(|| self.durable_snapshot()),
        }
    }

    pub(crate) fn restore_child_choice(&mut self, choice: ChildChoice) {
        *self
            .started_sessions
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = choice;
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
}

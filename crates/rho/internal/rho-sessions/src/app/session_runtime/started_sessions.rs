//! The record for future children. A follower keeps a downgrade copy in
//! the original format. An older writer that changes it invalidates the mark.

use std::sync::{Arc, Mutex, Weak};

use rho_sdk::{ReasoningLevel, SessionSnapshot};

use super::{SessionRuntime, SettingChangeError};
use crate::{
    agent::{configured_model, configured_model::ConfiguredModel, ModelPolicy},
    session::Session as StoredSession,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::permission::PermissionMode;

use crate::session::child_choice::{SavedChoice, STARTED_SESSION_DEFAULTS_METADATA};
pub use crate::session::child_choice::{StartedMode, StartedModel, StartedSessionDefaults};

/// What the sessions a session starts open with, as the session holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartedSessions {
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
                tracing::warn!(target: "rho_coding_agent::app::session_runtime::started_sessions",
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
        let decoded = SavedChoice::decode(&record);
        match decoded {
            Ok(defaults) => Self::Chosen(defaults),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::session_runtime::started_sessions",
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
    pub fn with_permission_mode(&self, mode: Option<PermissionMode>) -> Self {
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
    pub fn with_runtime(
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
    pub fn with_reasoning(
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ChildChoice {
    #[default]
    Unset,
    Own(StartedSessions),
    Following(StartedSessionDefaults),
}

impl ChildChoice {
    pub fn from_saved(saved: SavedChoice) -> Self {
        if saved.record.is_none() {
            return Self::Unset;
        }
        match StartedSessions::read(saved.record) {
            StartedSessions::Chosen(choice) if saved.follows => Self::Following(choice),
            choice => Self::Own(choice),
        }
    }

    pub fn saved_in(stored: &StoredSession) -> anyhow::Result<Self> {
        stored.with_session_tree(|tree| Ok(Self::from_saved(SavedChoice::in_tree(tree))))
    }

    pub fn local(&self) -> StartedSessions {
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

    pub fn saved(&self) -> SavedChoice {
        SavedChoice {
            record: self.record(),
            follows: !matches!(self, Self::Own(_)),
        }
    }
}

/// Shared with the turn's checkpoint store. The lock spans decoration AND
/// commit, so even an already-prepared checkpoint cannot undo a change.
#[derive(Clone, Default)]
pub(super) struct SharedChoice(Arc<Mutex<ChoiceState>>);

#[derive(Default)]
struct ChoiceState {
    local: ChildChoice,
    // A child edit may be the session's first save. Keep this current
    // until then, including a grant that tightened the opening mode.
    initial: Option<SessionSnapshot>,
}

impl SharedChoice {
    fn state(&self) -> std::sync::MutexGuard<'_, ChoiceState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A refusal moves back to the previous prompt. A choice edit may
    /// rewrite that very record; serialize it as for a checkpoint commit.
    pub(super) fn select_leaf(
        &self,
        stored: &StoredSession,
        target: &crate::session::tree::NodeId,
    ) -> anyhow::Result<()> {
        rho_daemon_records::in_place(|| {
            let _choice = self.state();
            stored.set_leaf(target)
        })
    }

    pub(super) fn refresh_initial(&self, runtime: &SessionRuntime) {
        let mut state = self.state();
        if state.initial.is_some() {
            state.initial = Some(runtime.durable_snapshot());
        }
    }

    /// Runs `save`, which waits for the disk, with the choice added to
    /// `snapshot`. The calling task waits; its worker's other tasks move to
    /// another thread.
    pub(super) fn commit<T>(
        &self,
        snapshot: SessionSnapshot,
        save: impl FnOnce(&SessionSnapshot) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        rho_daemon_records::in_place(|| {
            let mut state = self.state();
            let result = save(&state.local.saved().decorate(snapshot))?;
            state.initial = None;
            Ok(result)
        })
    }
}

/// The daemon can edit the record during a turn but cannot keep the
/// session's writer lease alive after unload.
pub struct ChoiceEditor {
    choice: SharedChoice,
    storage: Weak<super::SessionStorage>,
}

pub enum ChoiceWrite {
    Edit,
    Refresh,
}

impl ChoiceEditor {
    pub fn read(&self) -> ChildChoice {
        self.choice.state().local.clone()
    }

    /// Creates the session's file, unless it has one or is never saved.
    pub fn ensure_file(&self) -> anyhow::Result<()> {
        if let Some(storage) = self.storage.upgrade() {
            storage.ensure_file()?;
        }
        Ok(())
    }

    /// A person's edit creates a file immediately; a follower copy is
    /// kept in memory until the session itself has something to save.
    /// In particular a refresh cannot persist an uncapped opening mode.
    pub fn save(&self, next: ChildChoice, write: ChoiceWrite) -> anyhow::Result<()> {
        let mut state = self.choice.state();
        if state.local == next {
            return Ok(());
        }
        let storage = self
            .storage
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("session unloaded"))?;
        let file = match write {
            ChoiceWrite::Edit => storage.ensure_file()?,
            ChoiceWrite::Refresh => storage.file(),
        };
        if let Some(stored) = file {
            next.saved().save_metadata(stored, state.initial.as_ref())?;
            state.initial = None;
        }
        state.local = next;
        Ok(())
    }
}

impl SessionRuntime {
    pub fn choice_editor(&self) -> ChoiceEditor {
        if self.storage.file().is_none_or(|stored| {
            stored
                .with_session_tree(|tree| Ok(tree.active_leaf_id().is_none()))
                .unwrap_or(false)
        }) {
            self.started_sessions.state().initial = Some(self.durable_snapshot());
        }
        ChoiceEditor {
            choice: self.started_sessions.clone(),
            storage: Arc::downgrade(&self.storage),
        }
    }

    pub fn child_choice(&self) -> ChildChoice {
        self.started_sessions.state().local.clone()
    }

    pub fn restore_child_choice(&mut self, choice: ChildChoice) {
        self.started_sessions.state().local = choice;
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
    pub fn agent_pins_reasoning(&self) -> bool {
        self.agent.definition().reasoning().is_some()
            || self
                .agent_model_override()
                .is_some_and(|entry| entry.reasoning.is_some())
    }

    /// Whether the agent the session runs as names its own model, which a
    /// chosen model for started sessions does not replace: any agent that
    /// names one, preferred ([`ModelPolicy::Prefer`]) or required, keeps it.
    pub fn agent_pins_model(&self) -> bool {
        !matches!(
            self.agent.definition().model_policy().as_ref(),
            ModelPolicy::Inherit
        ) || self.agent_model_override().is_some()
    }
}

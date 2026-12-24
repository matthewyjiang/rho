//! `/child-sessions` follows the daemon's choice, including while a turn runs.
//! Replies finish edits. Only the replay and live events supply the values.

mod catalog;
mod pages;
mod requests;

use rho_protocol::{
    AgentRuntime, DaemonFeature, ModelRef, PermissionMode, ReasoningLevel, RuntimeInfo, SessionId,
    StartedSessionDefaults, StartedSessionsSource,
};
use serde::{Deserialize, Serialize};

use self::catalog::Chosen;
use super::{settings_screen::ConfigPage, App, ComposerMode, Entry};

#[derive(Default)]
pub(super) struct ChildSessions {
    defaults: StartedSessionDefaults,
    source: Option<StartedSessionsSource>,
    source_title: Option<String>,
    /// None until the daemon listed them.
    runtimes: Option<Vec<RuntimeInfo>>,
    /// Whether a change still waits for its answer.
    pub(super) saving: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Lookup {
    Runtimes,
    Title(SessionId),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Update {
    Defaults(StartedSessionDefaults),
    Source(StartedSessionsSource),
    Runtimes(Result<Vec<RuntimeInfo>, String>),
    Title(SessionId, Option<String>),
    Saved(Result<(), String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Field {
    Model,
    Reasoning,
    Mode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Edit {
    Model {
        runtime: Option<AgentRuntime>,
        model: Option<ModelRef>,
    },
    Reasoning(Option<ReasoningLevel>),
    Mode(Option<PermissionMode>),
    Inherit,
}

impl App {
    fn supports_children(&self, feature: DaemonFeature) -> bool {
        self.info
            .session
            .daemon
            .settings_link()
            .is_some_and(|link| link.names(feature))
    }

    fn showing_child_sessions(&self) -> bool {
        matches!(self.input_ui.composer(), ComposerMode::Picker(picker)
            if matches!(picker.config_page(), Some(ConfigPage::ChildSessions(_))))
    }

    pub(super) fn open_child_sessions(&mut self) -> anyhow::Result<()> {
        if let Some(picker) = self.config_page_picker(&ConfigPage::ChildSessions(None)) {
            self.input_ui.set_composer(ComposerMode::Picker(picker));
            self.read_child_catalog();
            self.read_source_title();
        }
        Ok(())
    }

    fn read_child_catalog(&mut self) {
        if self.supports_children(DaemonFeature::StartedSessionRuntimes) {
            if let Err(error) = self
                .info
                .session
                .daemon
                .read_child_sessions(Lookup::Runtimes)
            {
                self.insert_entry(&Entry::Error(format!("could not list runtimes: {error}")));
            }
        }
    }

    fn read_source_title(&self) {
        if let Some(source) = &self.child_sessions.source {
            if let Some(session) = source.session.as_ref().filter(|_| !source.overridden) {
                // The title is optional. A failed lookup keeps “another session”.
                let _ = self
                    .info
                    .session
                    .daemon
                    .read_child_sessions(Lookup::Title(session.clone()));
            }
        }
    }

    pub(super) fn reset_child_source(&mut self) {
        // The replay always brings the defaults, but omits a missing source.
        // Keep any edit awaiting its own reply.
        self.child_sessions.source = None;
        self.child_sessions.source_title = None;
        if self.showing_child_sessions() {
            self.read_child_catalog();
        }
    }

    pub(super) fn show_child_sessions(&mut self, update: Update) {
        let open = self.showing_child_sessions();
        let state = &mut self.child_sessions;
        match update {
            Update::Defaults(value) => state.defaults = value,
            Update::Source(source) => {
                if state.source.as_ref() == Some(&source) {
                    return;
                }
                let moved = state.source.as_ref().map(|s| &s.session) != Some(&source.session);
                if moved {
                    state.source_title = None;
                }
                state.source = Some(source);
                if open && state.source_title.is_none() {
                    self.read_source_title();
                }
            }
            Update::Title(id, title) => {
                if state.source.as_ref().and_then(|s| s.session.as_ref()) != Some(&id) {
                    return;
                }
                state.source_title = title;
            }
            Update::Runtimes(Ok(list)) => state.runtimes = Some(list),
            Update::Runtimes(Err(reason)) => {
                self.show_settings_error(format!("could not list runtimes: {reason}"));
            }
            Update::Saved(result) => {
                state.saving = false;
                if let Err(reason) = result {
                    let message = format!("could not change child settings: {reason}");
                    if open {
                        // First, as it closes a page that can't show now,
                        // and the error with it.
                        self.refresh_open_config_page();
                        self.show_settings_error(message);
                        return;
                    }
                    self.insert_entry(&Entry::Error(message));
                }
            }
        }
        if open {
            self.refresh_open_config_page();
        }
    }

    pub(super) fn save_child_choice(&mut self, edit: Edit) {
        if self.child_sessions.saving {
            return;
        }
        let edit = match edit {
            // The row in force keeps a floating alias, not today's listed id.
            Edit::Model { runtime, model }
                if Chosen::saved(&self.child_sessions.defaults).is(runtime, model.as_ref()) =>
            {
                Edit::Model {
                    runtime,
                    model: self.child_sessions.defaults.model.clone(),
                }
            }
            edit => edit,
        };
        match self.info.session.daemon.edit_child_sessions(edit) {
            Ok(()) => {
                self.child_sessions.saving = true;
                self.refresh_open_config_page();
            }
            Err(error) => self.show_child_sessions(Update::Saved(Err(error.to_string()))),
        }
    }
}

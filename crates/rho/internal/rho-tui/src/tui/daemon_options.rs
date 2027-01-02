//! Daemon-owned settings rendered through the existing TUI controls.
//!
//! Only attach and session events update displayed state. No provider is
//! replaced here and no local config default is written on behalf of a session.

use super::permission_mode::SaveWait;
use rho_protocol::{ModelRef, SessionCapability, SessionChange, SessionOptions};
use rho_providers::model::favorites::{CycleDirection, FavoriteModel};
use rho_sessions::config::Config;
use std::sync::Arc;

use super::{
    config_row::{permission_mode_picker, ConfigRow},
    model_switch::{SwitchOutcome, SwitchRequest, SwitchTrigger},
    setting_command::SettingCommand,
    settings_screen::ConfigPage,
    App, CommandInvocation, ComposerMode, Entry, UiPicker,
};
use rho_other_agents::permission::PermissionMode;
use rho_sessions::app::{reasoning_from_wire, OfferedModels};

/// Resolve only advertised identities (or their unique labels). Local aliases,
/// credentials and catalog capabilities are not the daemon's choices; a
/// current alias's row also answers to its listed id (see [`OfferedModels`]).
fn model_choice(options: &rho_protocol::ModelOptions, reference: &str) -> anyhow::Result<ModelRef> {
    let offered = OfferedModels::new(options);
    if let Some(choice) = offered.by_reference(reference) {
        return Ok(choice.model.clone());
    }
    let matches: Vec<_> = options
        .available
        .iter()
        .filter(|choice| offered.answers(choice, reference) || reference == choice.label)
        .collect();
    match matches.as_slice() {
        [choice] => Ok(choice.model.clone()),
        [] => anyhow::bail!("model '{reference}' is not offered by the daemon session"),
        _ => anyhow::bail!("model '{reference}' is ambiguous; use provider/model"),
    }
}

/// The setting `change` changes, as an error names it.
pub(super) fn setting_name(change: &SessionChange) -> &'static str {
    match change {
        SessionChange::Model { .. } | SessionChange::ModelAfterCompaction { .. } => "model",
        SessionChange::Reasoning { .. } => "reasoning level",
        SessionChange::FastMode { .. } => "fast mode",
        SessionChange::PersistentReasoning { .. } => "persistent reasoning",
        SessionChange::PermissionMode { .. } => "permission mode",
        SessionChange::Context { .. } => "session context",
        SessionChange::AgentCatalog => "agent catalog",
        SessionChange::AddDirectory { .. } | SessionChange::RemoveDirectory { .. } => {
            "added directories"
        }
        SessionChange::ModelCatalog => "model lists",
        SessionChange::SelectNode { .. } => "conversation state",
        SessionChange::RewindWorkspace { .. } => "workspace",
        // `SessionChange` is non-exhaustive; the TUI sends only the above.
        _ => "session setting",
    }
}

/// How an error says `change` was not made, naming the model a refused
/// switch asked for.
pub(super) fn change_failure(change: &SessionChange) -> String {
    match change {
        SessionChange::Model { model, .. } | SessionChange::ModelAfterCompaction { model, .. } => {
            format!(
                "could not switch to {}",
                rho_providers::provider::model_reference(&model.provider, &model.model)
            )
        }
        _ => format!("could not change the {}", setting_name(change)),
    }
}

fn next_choice<T: Copy + PartialEq>(current: T, available: &[T]) -> Option<T> {
    let index = available.iter().position(|value| *value == current)?;
    available.get((index + 1) % available.len()).copied()
}

/// The mode to request and the config that offered it.
struct PermissionChoice {
    mode: PermissionMode,
    made_on: Arc<Config>,
}

/// The offered model pin cycling moves to from `current`, in pin order, or
/// `None` when no pin is offered. A pin of a listed id names the row a
/// current alias holds in its place.
fn next_pinned_model<'a>(
    offered: &'a [rho_protocol::ModelChoice],
    favorites: &[FavoriteModel],
    current: &ModelRef,
    direction: CycleDirection,
) -> Option<&'a ModelRef> {
    let pinned: Vec<_> = favorites
        .iter()
        .filter_map(|favorite| {
            offered
                .iter()
                .find(|choice| favorite.matches(&choice.model.provider, &choice.model.model))
        })
        .map(|choice| &choice.model)
        .collect();
    let last = pinned.len().checked_sub(1)?;
    let index = pinned.iter().position(|model| *model == current);
    let next = match (direction, index) {
        (CycleDirection::Forward, Some(index)) => (index + 1) % pinned.len(),
        (CycleDirection::Backward, Some(index)) => (index + last) % pinned.len(),
        (CycleDirection::Forward, None) => 0,
        (CycleDirection::Backward, None) => last,
    };
    Some(pinned[next])
}

/// What a change asked for mid-turn says when it has no wording of its own.
const QUEUED_CHANGE: &str = "the change applies after the current turn";

/// Requests finish in order, but an options report may reach the TUI on
/// either side of the reply. Only the reply confirms a local pick for `/new`.
#[derive(Default)]
pub(super) struct OptionRequests {
    pending: std::collections::VecDeque<(SessionChange, SwitchNotice)>,
    /// Replies drained together can precede their ordered options reports.
    confirmed: std::collections::VecDeque<ModelRef>,
    /// Both signals arrived, but a later pick is still pending.
    ready: Option<ModelRef>,
}

enum SwitchNotice {
    AwaitingOptions,
    Observed,
    Superseded,
    Silent,
}

impl OptionRequests {
    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = &SessionChange> {
        self.pending.iter().map(|(change, _)| change)
    }

    pub(super) fn len(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn push_back(&mut self, change: SessionChange) {
        let notice = if matches!(change, SessionChange::Model { .. }) {
            // A fresh request needs only the last unreported destination
            // from an earlier batch, not a history of session switches.
            self.confirmed
                .drain(..self.confirmed.len().saturating_sub(1));
            SwitchNotice::AwaitingOptions
        } else {
            SwitchNotice::Silent
        };
        self.pending.push_back((change, notice));
    }

    /// An automatic login already named its model and stored credentials.
    pub(super) fn named_by_login(&mut self) {
        if let Some((SessionChange::Model { .. }, notice)) = self.pending.back_mut() {
            *notice = SwitchNotice::Silent;
        }
    }

    fn take_ready(&mut self) -> bool {
        // Even a repeat of the same model may be a pick on newer config.
        if self
            .iter()
            .any(|change| matches!(change, SessionChange::Model { .. }))
        {
            return false;
        }
        self.ready.take().is_some()
    }

    fn observed_switch(&mut self, previous: Option<&ModelRef>, current: &ModelRef) -> bool {
        if previous.is_none_or(|model| model == current) {
            return false;
        }
        self.ready = None;
        if let Some(index) = self.confirmed.iter().position(|model| model == current) {
            self.confirmed.drain(..=index);
            if self.confirmed.is_empty() {
                self.ready = Some(current.clone());
            }
            return self.take_ready();
        }
        self.confirmed.clear();
        // In B → C → B the second transition to B belongs to a later
        // request, even if C came from another client. A refusal, unlike
        // another transition, leaves the observation for the next B.
        let mut matching = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, (change, notice))| {
                !matches!(notice, SwitchNotice::Superseded)
                    && matches!(change, SessionChange::Model { model, .. } if model == current)
            });
        let first = match matching.next() {
            None => return false,
            Some((index, (_, SwitchNotice::Observed))) => {
                matching.next().map_or(index, |(next, _)| next)
            }
            Some((index, _)) => index,
        };
        for (index, (change, notice)) in self.pending.iter_mut().enumerate() {
            let SessionChange::Model { model, .. } = change else {
                continue;
            };
            if index < first {
                *notice = SwitchNotice::Superseded;
            } else if matches!(
                notice,
                SwitchNotice::AwaitingOptions | SwitchNotice::Observed
            ) {
                *notice = if model == current {
                    SwitchNotice::Observed
                } else {
                    SwitchNotice::AwaitingOptions
                };
            }
        }
        false
    }

    fn consume_switch(&mut self, target: &ModelRef) {
        for (change, notice) in &mut self.pending {
            if matches!(notice, SwitchNotice::Observed)
                && matches!(change, SessionChange::Model { model, .. } if model == target)
            {
                *notice = SwitchNotice::AwaitingOptions;
            }
        }
    }
}

impl App {
    pub(super) fn show_daemon_options(&mut self, options: SessionOptions) {
        // The session runs on another provider or auth than the one last
        // read as signed out: the launch config's at first, since a resumed
        // session keeps its own, and after a switch the one it left. What
        // it runs on now is not known to lack credentials, and the daemon
        // says so at the prompt if it does.
        let runtime = &self.info.runtime;
        let model_changed = runtime.provider != options.model.current.provider
            || runtime.model != options.model.current.model;
        let updated_proxy_login = !model_changed
            && self.daemon_options.is_some()
            && runtime.auth != options.model.auth
            && self.is_proxy_profile(&runtime.provider);
        if runtime.provider != options.model.current.provider || runtime.auth != options.model.auth
        {
            self.info.services.auth_unavailable = None;
        }
        self.info
            .runtime
            .provider
            .clone_from(&options.model.current.provider);
        self.info
            .runtime
            .model
            .clone_from(&options.model.current.model);
        self.info.runtime.auth.clone_from(&options.model.auth);
        if updated_proxy_login {
            self.insert_entry(&super::Entry::Notice(
                "updated CLIProxyAPI sign-in for the current model".into(),
            ));
        }
        let reasoning = options
            .reasoning
            .as_ref()
            .and_then(|reasoning| reasoning_from_wire(reasoning.current))
            .unwrap_or(rho_providers::reasoning::ReasoningLevel::Off);
        // A level that moved with the model is the daemon's rounding, not
        // one the user asked for; otherwise it is as explicit as it was.
        let source = if model_changed && reasoning != self.info.runtime.reasoning {
            rho_providers::model::ReasoningRequestSource::PersistedOrDefault
        } else {
            self.info.runtime.reasoning_source
        };
        self.info.set_reasoning(reasoning, source);
        let announce = self.daemon_option_requests.observed_switch(
            self.daemon_options
                .as_ref()
                .map(|shown| &shown.model.current),
            &options.model.current,
        );
        if let Ok(mode) = PermissionMode::try_from(options.permission_mode.current) {
            self.info.runtime.permission_mode = mode;
        }
        self.info.runtime.service_tier = options
            .fast_mode
            .as_ref()
            .filter(|fast| fast.enabled)
            .map(|_| rho_sdk::model::ServiceTier::Priority);
        self.info.runtime.added_dirs =
            rho_sessions::added_dirs::AddedDirs::reported(options.added_dirs.clone());
        // Metadata is display-only; the daemon's options are never normalized
        // here.
        self.model_metadata = super::reasoning_metadata::cached_metadata(
            &options.model.current.provider,
            &options.model.current.model,
        )
        .map(|(metadata, _)| metadata);
        self.daemon_options = Some(options);
        if announce {
            self.announce_model_switch();
        }
        self.command_refresh.options_shown();
        self.refresh_open_config_page();
        // Only the general setup list follows the session. A provider's
        // post-login picker belongs to that login, even after a retry.
        if model_changed
            && self.setup_step() == Some(super::setup_screen::SetupStep::ChooseModel)
            && self.setup_login().is_none()
        {
            self.show_setup_model_picker();
        }
    }

    fn announce_model_switch(&mut self) {
        let Some(options) = &self.daemon_options else {
            return;
        };
        let current = &options.model.current;
        self.set_status(format!(
            "model switched to {} with reasoning {}",
            super::model_names::ModelNames::new(&options.model.available)
                .reference(&current.provider, &current.model),
            self.info.runtime.reasoning,
        ));
    }

    pub(super) fn finish_daemon_option_request(&mut self, refused: bool) {
        let Some((change, notice)) = self.daemon_option_requests.pending.pop_front() else {
            return;
        };
        if refused && matches!(change, SessionChange::PersistentReasoning { .. }) {
            self.give_back_held_turns();
            self.forget_own_change();
        }
        if let SessionChange::Model { model, .. } = change {
            let requests = &mut self.daemon_option_requests;
            if !refused && !matches!(notice, SwitchNotice::Superseded) {
                requests.ready.take_if(|ready| *ready != model);
                requests.consume_switch(&model);
                let shown = self
                    .daemon_options
                    .as_ref()
                    .is_some_and(|options| options.model.current == model);
                match notice {
                    SwitchNotice::AwaitingOptions => {
                        if requests
                            .confirmed
                            .back()
                            .map_or(!shown, |last| *last != model)
                        {
                            requests.confirmed.push_back(model);
                        }
                    }
                    SwitchNotice::Observed if shown => requests.ready = Some(model),
                    SwitchNotice::Silent => requests.ready = None,
                    SwitchNotice::Superseded | SwitchNotice::Observed => {}
                }
            }
            if requests.take_ready() {
                self.announce_model_switch();
            }
        }
    }

    pub(super) fn configure_daemon(&mut self, change: SessionChange) -> anyhow::Result<()> {
        let made_on = self.info.session.daemon.launch().made_on(&change);
        self.configure_daemon_on(change, made_on)
    }

    fn configure_daemon_on(
        &mut self,
        change: SessionChange,
        made_on: Option<Arc<Config>>,
    ) -> anyhow::Result<()> {
        match self.info.session.daemon.configure(change.clone(), made_on) {
            Ok(()) => {
                if self.turn.is_provider_turn() {
                    self.set_status(match &change {
                        SessionChange::PermissionMode { mode } => {
                            match PermissionMode::try_from(*mode) {
                                Ok(mode) => format!(
                                    "permission mode {} queued for next turn",
                                    mode.as_str()
                                ),
                                Err(_) => QUEUED_CHANGE.to_owned(),
                            }
                        }
                        SessionChange::Model { model, .. } => self.queued_switch_status(model),
                        SessionChange::PersistentReasoning { enabled } => {
                            let mode = if *enabled { "on" } else { "off" };
                            format!("persistent reasoning {mode} queued for next turn")
                        }
                        _ => QUEUED_CHANGE.to_owned(),
                    });
                }
                // Only cycling intent is projected through pending requests.
                // Visible state remains the daemon's acknowledged options.
                self.daemon_option_requests.push_back(change);
            }
            Err(error) => self.insert_entry(&Entry::Error(format!(
                "{}: {error}",
                change_failure(&change)
            ))),
        }
        Ok(())
    }

    /// Whether the session names the model it runs on. The protocol sends an
    /// empty current model while none is set up.
    pub(super) fn daemon_session_names_model(&self) -> bool {
        self.daemon_options.as_ref().is_some_and(|options| {
            let current = &options.model.current;
            !current.provider.is_empty() && !current.model.is_empty()
        })
    }

    /// Whether a daemon session's first launch has a model to choose: one
    /// offered besides its own, or its own when it names one, signed in.
    pub(super) fn daemon_setup_can_choose_model(&self) -> bool {
        let Some(options) = &self.daemon_options else {
            return self.setup_state().signed_in;
        };
        let current = &options.model.current;
        options
            .model
            .available
            .iter()
            .any(|choice| choice.model != *current)
            || (self.daemon_session_names_model() && self.setup_state().signed_in)
    }

    /// The model picker over the models the daemon offers: pins, scope and
    /// badges are the TUI's own, as the pin list is.
    pub(super) fn daemon_model_picker(&self) -> Option<UiPicker> {
        let options = self.daemon_options.as_ref()?;
        let offered = super::model_picker::offered_models(&options.model);
        let scope = self.conversation_model_picker_scope();
        let picker = if self.is_provider_turn_ui() {
            let pending =
                self.daemon_option_requests
                    .iter()
                    .rev()
                    .find_map(|change| match change {
                        SessionChange::Model { model, .. } => Some(model),
                        _ => None,
                    });
            super::model_picker::offered_model_picker_during_run(
                &self.info.runtime,
                pending,
                offered,
                scope,
            )
        } else {
            super::model_picker::offered_model_picker(&self.info.runtime, offered, scope)
        };
        Some(picker.with_config_page(ConfigPage::SessionModel))
    }

    /// Switches the session to the offered model `reference` names, as
    /// `trigger` asked (see [`Self::request_model_switch`]). `None` when
    /// none was asked for, as the reference names no offered model.
    pub(super) fn select_daemon_model(
        &mut self,
        reference: &str,
        trigger: SwitchTrigger,
    ) -> anyhow::Result<Option<SwitchOutcome>> {
        // A login publishes the draft's new options asynchronously. The picker
        // already shows the new list, so Enter can beat that notification.
        let draft = self
            .setup_login()
            .and_then(|_| self.info.session.daemon.draft_options());
        let Some(options) = draft.as_ref().or(self.daemon_options.as_ref()) else {
            return Ok(None);
        };
        match model_choice(&options.model, reference) {
            Ok(model) => {
                // The daemon rounds a level the model lacks, as a pin cycle
                // wants. A model picked by name keeps a level the user
                // asked for, or is refused.
                let capabilities = rho_providers::model::models_dev::current_reasoning_capabilities(
                    &model.provider,
                    &model.model,
                );
                // A level asked for and not yet confirmed is the one the
                // daemon applies before this switch.
                let reasoning = self
                    .daemon_option_requests
                    .iter()
                    .rev()
                    .find_map(|change| match change {
                        SessionChange::Reasoning { level } => reasoning_from_wire(*level),
                        _ => None,
                    })
                    .unwrap_or(self.info.runtime.reasoning);
                if let Err(requested) = super::reasoning_metadata::resolve_model_switch_reasoning(
                    &capabilities,
                    reasoning,
                    self.info.runtime.reasoning_source,
                ) {
                    self.insert_entry(&Entry::Error(format!(
                        "could not switch to {}: reasoning level '{requested}' is not supported",
                        rho_providers::provider::model_reference(&model.provider, &model.model)
                    )));
                    self.set_status("model switch rejected");
                    return Ok(None);
                }
                let auth = self
                    .setup_login()
                    .filter(|t| t.provider == model.provider)
                    .map(|t| t.auth.clone());
                self.request_model_switch(SwitchRequest { model, auth }, trigger)
                    .map(Some)
            }
            Err(error) => {
                self.insert_entry(&Entry::Error(format!("could not switch model: {error}")));
                Ok(None)
            }
        }
    }

    /// Moves the session to the next pin after the one it is headed to,
    /// or after the one an open cycle question offers. A question cycled
    /// back to where the session is headed closes.
    pub(super) fn cycle_daemon_model(&mut self, direction: CycleDirection) -> anyhow::Result<()> {
        let asking = self.cycle_switch_target().cloned();
        if asking.is_none() && !self.message_focused() {
            return Ok(());
        }
        let (Some(options), Some(settled)) = (&self.daemon_options, self.settled_model()) else {
            return Ok(());
        };
        let favorites = rho_providers::model::favorites::normalized_favorite_models(
            &self.info.runtime.favorite_models,
        );
        let from = asking.as_ref().unwrap_or(settled);
        let Some(next) = next_pinned_model(&options.model.available, &favorites, from, direction)
        else {
            self.notify_status("no pinned models offered by the daemon session");
            return Ok(());
        };
        let back = asking.is_some() && next == settled;
        let next = next.clone();
        if back {
            self.close_model_switch();
            return Ok(());
        }
        self.input_ui.set_composer(ComposerMode::Input);
        self.request_model_switch(SwitchRequest::to(next), SwitchTrigger::Cycle)?;
        Ok(())
    }

    pub(super) fn cycle_daemon_reasoning(&mut self) -> anyhow::Result<()> {
        if self.refuse_capability(SessionCapability::ModelSettings) {
            return Ok(());
        }
        let Some(reasoning) = self
            .daemon_options
            .as_ref()
            .and_then(|options| options.reasoning.as_ref())
        else {
            return Ok(());
        };
        let available: Vec<_> = reasoning
            .available
            .iter()
            .copied()
            .filter(|level| reasoning_from_wire(*level).is_some())
            .collect();
        let current = self
            .daemon_option_requests
            .iter()
            .rev()
            .find_map(|change| match change {
                SessionChange::Reasoning { level } => Some(*level),
                _ => None,
            })
            .unwrap_or(reasoning.current);
        if let Some(level) = next_choice(current, &available) {
            self.configure_daemon(SessionChange::Reasoning { level })?;
            // Asked for by name: a later `/model` keeps it or is refused.
            self.info.runtime.reasoning_source =
                rho_providers::model::ReasoningRequestSource::Explicit;
        }
        Ok(())
    }

    /// Whether offering Auto needs the classifier `config.toml` names: only
    /// Rho's own loop has one, and a session in Auto keeps it.
    fn auto_needs_a_classifier(&self) -> bool {
        self.session_engine.is_rho()
            && self.daemon_options.as_ref().is_some_and(|options| {
                options.permission_mode.current != rho_protocol::PermissionMode::Auto
            })
    }

    /// Only Rho's own loop gates Auto on the saved classifier. Keep restricted
    /// offers intact: a full native list can be missing only Auto for this reason.
    /// A config that does not load leaves Auto in: picking it reads the
    /// config again.
    fn permission_choices(
        &mut self,
        file: Option<&Config>,
    ) -> Option<rho_protocol::PermissionModeOptions> {
        let mut modes = self.daemon_options.as_ref()?.permission_mode.clone();
        if self.auto_needs_a_classifier() {
            let auto = rho_protocol::PermissionMode::Auto;
            if let Some(file) = file {
                rho_sessions::config::take_permission_classifier_models(
                    &mut self.info.runtime.internal_agents,
                    file,
                );
            }
            if file.is_some() && !self.permission_classifier_model_configured() {
                modes.available.retain(|mode| *mode != auto);
            } else if PermissionMode::ALL.iter().all(|mode| {
                modes.available.contains(&(*mode).into()) || *mode == PermissionMode::Auto
            }) && !modes.available.contains(&auto)
            {
                modes.available.push(auto);
            }
        }
        Some(modes)
    }

    pub(super) fn cycle_daemon_permission(&mut self) -> anyhow::Result<()> {
        if self.refuse_capability(SessionCapability::PermissionMode) {
            return Ok(());
        }
        match self.next_permission_mode() {
            Ok(Some(PermissionChoice { mode, made_on })) => self.configure_daemon_on(
                SessionChange::PermissionMode { mode: mode.into() },
                Some(made_on),
            ),
            Ok(None) => Ok(()),
            Err(error) => {
                self.show_permission_mode_error(&error);
                Ok(())
            }
        }
    }

    fn show_permission_mode_error(&mut self, error: &anyhow::Error) {
        self.insert_entry(&Entry::Error(format!(
            "could not change the permission mode: {error:#}"
        )));
    }

    /// The mode cycling goes to, or why it cannot tell whether that is Auto:
    /// skipping Auto would go from Allow edits to Bypass.
    ///
    /// When checking the classifier, refuse a recent save: keys pressed during
    /// a wait would each move a mode after it, unseen. A file that lost text
    /// long ago still holds up one press for a quarter of a second.
    fn next_permission_mode(&mut self) -> anyhow::Result<Option<PermissionChoice>> {
        let read = if self.auto_needs_a_classifier() {
            match self.permission_config(SaveWait::RefuseRecent) {
                Err(error) if rho_sessions::settled_file::is_still_saving(&error) => {
                    return Err(error)
                }
                read => read,
            }
        } else {
            self.permission_config(SaveWait::Wait)
        };
        let Some(modes) = self.permission_choices(read.as_deref().ok()) else {
            return Ok(None);
        };
        let available = PermissionMode::strictest_first(
            modes
                .available
                .into_iter()
                .filter_map(|mode| PermissionMode::try_from(mode).ok()),
        );
        let current = self
            .daemon_option_requests
            .iter()
            .rev()
            .find_map(|change| match change {
                SessionChange::PermissionMode { mode } => Some(*mode),
                _ => None,
            })
            .unwrap_or(modes.current);
        let next = PermissionMode::try_from(current)
            .ok()
            .and_then(|current| next_choice(current, &available));
        let Some(mode) = next else { return Ok(None) };
        let made_on = if mode == PermissionMode::Auto
            && self.auto_needs_a_classifier()
            && !self.permission_classifier_model_configured()
        {
            read?
        } else {
            read.unwrap_or_else(|_| Arc::clone(&self.info.session.daemon.launch().config_file))
        };
        Ok(Some(PermissionChoice { mode, made_on }))
    }

    pub(super) fn execute_daemon_option_command(
        &mut self,
        invocation: &CommandInvocation,
    ) -> anyhow::Result<()> {
        let command = match SettingCommand::parse(invocation) {
            Some(Ok(command)) => command,
            Some(Err(usage)) => {
                self.say_refused(usage);
                return Ok(());
            }
            None => unreachable!("only daemon option commands reach option dispatch"),
        };
        match command {
            SettingCommand::Model(None) => {
                if let Some(picker) = self.daemon_model_picker() {
                    self.input_ui.set_composer(ComposerMode::Picker(picker));
                }
            }
            SettingCommand::Model(Some(reference)) => {
                self.select_daemon_model(&reference, SwitchTrigger::Command)?;
            }
            SettingCommand::Permissions(None) => self.open_daemon_permission_picker(),
            SettingCommand::Permissions(Some(mode)) => self.set_daemon_permission(mode)?,
            SettingCommand::Persistent(on) => self.set_persistent_reasoning(on)?,
            SettingCommand::Fast(on) => self.set_daemon_fast(on)?,
            SettingCommand::Advisor(argument) => self.execute_daemon_advisor_command(argument),
            SettingCommand::Codemode(mode) => self.execute_daemon_codemode_command(mode),
        }
        Ok(())
    }

    pub(super) fn set_daemon_permission(&mut self, mode: PermissionMode) -> anyhow::Result<()> {
        // Auto runs only with a classifier model, which the person picks
        // first. The session reads the saved one anew for a mode change,
        // while the Auto its options offer follows the config it opened
        // with, so one saved since is judged by the session, not them.
        if mode == PermissionMode::Auto {
            let loaded = self.load_permission_classifier_models();
            if !self.permission_classifier_model_configured() {
                match loaded {
                    Ok(_) => self.offer_auto_classifier_setup(),
                    Err(error) => self.show_permission_mode_error(&error),
                }
                return Ok(());
            }
            let file = loaded
                .unwrap_or_else(|_| Arc::clone(&self.info.session.daemon.launch().config_file));
            return self.configure_daemon_on(
                SessionChange::PermissionMode { mode: mode.into() },
                Some(file),
            );
        }
        if self
            .daemon_options
            .as_ref()
            .is_some_and(|options| options.permission_mode.available.contains(&mode.into()))
        {
            self.configure_daemon(SessionChange::PermissionMode { mode: mode.into() })
        } else {
            self.insert_entry(&Entry::Error(format!(
                "permission mode '{}' is not offered by the daemon session",
                mode.as_str()
            )));
            Ok(())
        }
    }

    /// Turns fast mode on or off, or over with `None`.
    pub(super) fn set_daemon_fast(&mut self, on: Option<bool>) -> anyhow::Result<()> {
        let current = self
            .daemon_options
            .as_ref()
            .and_then(|options| options.fast_mode.as_ref());
        let requested = self
            .daemon_option_requests
            .iter()
            .rev()
            .find_map(|change| match change {
                SessionChange::FastMode { enabled } => Some(*enabled),
                _ => None,
            })
            .unwrap_or_else(|| current.is_some_and(|fast| fast.enabled));
        let enabled = on.unwrap_or(!requested);
        let supported = current.is_some();
        if enabled && !supported {
            self.refuse_fast_mode();
            return Ok(());
        }
        // The preference outlives a switch to a model with no fast mode,
        // so turning it off is always sent.
        let asked = self.daemon_option_requests.len();
        self.configure_daemon(SessionChange::FastMode { enabled })?;
        // A change that was not sent has said why, and one sent mid-turn
        // has said it is queued.
        if self.daemon_option_requests.len() > asked && !self.turn.is_provider_turn() {
            self.report_fast_mode(enabled, supported);
        }
        Ok(())
    }

    pub(super) fn open_daemon_permission_picker(&mut self) {
        if let Some(picker) = self.daemon_permission_picker() {
            self.input_ui.set_composer(ComposerMode::Picker(picker));
        }
    }

    pub(super) fn daemon_permission_picker(&mut self) -> Option<UiPicker> {
        let file = self
            .auto_needs_a_classifier()
            .then(|| self.permission_config(SaveWait::Wait).ok())
            .flatten();
        let modes = self.permission_choices(file.as_deref())?;
        let mut picker = permission_mode_picker(self.info.runtime.permission_mode);
        picker
            .items
            .retain(|item| match ConfigRow::parse(&item.value) {
                Some(ConfigRow::SetPermissionMode { mode }) => {
                    modes.available.contains(&mode.into())
                }
                _ => false,
            });
        picker.select_badged();
        Some(picker.with_config_page(ConfigPage::SessionPermissionMode))
    }
}

#[cfg(test)]
#[path = "daemon_options_tests.rs"]
mod tests;

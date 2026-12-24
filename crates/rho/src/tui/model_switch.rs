//! Switching a daemon session to another model, which hands its
//! conversation off: the model it leaves writes a summary, and the new one
//! starts from it. Every switch a person makes comes through
//! [`App::request_model_switch`], which asks first when the switch would
//! hand conversation off, and nothing goes to the daemon until they say
//! yes: Esc leaves the session as it was.
//!
//! It asks only on rho's own loop, for another model than the session
//! runs, once something was said since the session opened or its last
//! handoff ([`super::handoff_need`]). A reasoning level, fast mode, an auth
//! on the same model, a session on an agent runtime (Claude Code,
//! Antigravity, Devin, Kiro), whose agent keeps its own conversation, and
//! `/handoff`, which is the ask, never do.

use crossterm::event::KeyEvent;
use rho_protocol::{ModelRef, SessionChange};
use rho_providers::provider::model_reference;

use super::{
    App, ComposerMode, DefaultTerminal, InlineChoice, InlineChoiceModal, InlineChoicePending,
    UiPicker,
};
use crate::agent::AgentRuntime;

/// A model to switch a session to, on `auth` when it names one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SwitchRequest {
    pub(super) model: ModelRef,
    pub(super) auth: Option<String>,
}

impl SwitchRequest {
    /// `model` on whichever auth the daemon picks.
    pub(super) fn to(model: ModelRef) -> Self {
        Self { model, auth: None }
    }
}

/// What a person did that asks for a switch, which decides what follows it
/// and where Esc returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SwitchTrigger {
    /// A row of the `/model` picker: Esc returns to it, and a yes to the
    /// `/config` page it was opened from, if any.
    Picker,
    /// `/model <name>`.
    Command,
    /// A pin cycle key: the key again moves the question to the next pin.
    Cycle,
    /// Signing in with no model usable, which moves the session to the
    /// provider's default model.
    SignIn,
    /// The launch's `--model` on a saved session, held in
    /// [`App::launch_switch`] with the settings that wait for it.
    Launch,
}

/// What [`App::request_model_switch`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SwitchOutcome {
    /// The question is open; nothing was sent.
    Asked,
    /// The switch went to the daemon, as nothing would be handed off.
    Sent,
    /// The composer shows something the question must not replace, so
    /// nothing happened.
    Busy,
}

/// A switch waiting for a person's yes.
#[derive(Debug)]
pub(in crate::tui) struct PendingSwitch {
    request: SwitchRequest,
    trigger: SwitchTrigger,
}

/// The model a launch asked for on a saved session, held until its replay
/// says whether switching hands conversation off, and then until the
/// person answers.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LaunchSwitch {
    pub(super) request: SwitchRequest,
    /// The launch's settings that depend on the model, as a reasoning
    /// level, in order: they follow the answer either way.
    pub(super) rest: Vec<SessionChange>,
}

impl App {
    /// Switches the daemon session to `request`'s model as `trigger` asked,
    /// once the person says yes when the switch hands conversation off.
    /// The question opens over the plain composer, or for a pick over the
    /// model picker, which stays under it for Esc to return to.
    pub(super) fn request_model_switch(
        &mut self,
        request: SwitchRequest,
        trigger: SwitchTrigger,
    ) -> anyhow::Result<SwitchOutcome> {
        let Some(from) = self.handoff_from(&request.model) else {
            let sent = self.send_model_switch(request, trigger)?;
            if sent && trigger == SwitchTrigger::SignIn {
                self.daemon_option_requests.named_by_login();
            }
            return Ok(SwitchOutcome::Sent);
        };
        let free = match trigger {
            SwitchTrigger::Picker => matches!(self.input_ui.composer(), ComposerMode::Picker(_)),
            SwitchTrigger::Command
            | SwitchTrigger::Cycle
            | SwitchTrigger::SignIn
            | SwitchTrigger::Launch => matches!(self.input_ui.composer(), ComposerMode::Input),
        };
        if !free {
            return Ok(SwitchOutcome::Busy);
        }
        let from = model_reference(&from.provider, &from.model);
        let to = model_reference(&request.model.provider, &request.model.model);
        let when = if self.is_provider_turn_ui() {
            "after this turn, "
        } else {
            ""
        };
        let hints = match trigger {
            SwitchTrigger::Cycle => vec![format!(
                "{} next",
                self.info.runtime.keybindings.cycle_pinned_model.hint()
            )],
            SwitchTrigger::Picker
            | SwitchTrigger::Command
            | SwitchTrigger::SignIn
            | SwitchTrigger::Launch => Vec::new(),
        };
        let choice = InlineChoice::confirm(
            format!("Switch to {to}?"),
            format!(
                "{when}{from} summarizes the conversation so far, and {to} picks up from the summary"
            ),
            "switch",
            hints,
        );
        let pending = InlineChoicePending::SwitchModel(PendingSwitch { request, trigger });
        match trigger {
            SwitchTrigger::Picker => {
                self.open_choice_over_picker(choice, pending, "confirm model switch")?;
            }
            SwitchTrigger::Command
            | SwitchTrigger::Cycle
            | SwitchTrigger::SignIn
            | SwitchTrigger::Launch => {
                self.input_ui
                    .set_composer(ComposerMode::InlineChoice(InlineChoiceModal {
                        choice,
                        pending,
                        parent_picker: None,
                    }));
                self.set_status("confirm model switch");
            }
        }
        Ok(SwitchOutcome::Asked)
    }

    /// The model the session would hand conversation off from on a switch
    /// to `model`, as far as the TUI can tell: its own, on rho's own loop,
    /// for another model, once something was said. `None` when the switch
    /// keeps the conversation.
    fn handoff_from(&self, model: &ModelRef) -> Option<&ModelRef> {
        let current = &self.daemon_options.as_ref()?.model.current;
        let on_rho = AgentRuntime::of_model_provider(&current.provider) == AgentRuntime::Rho;
        (on_rho && current != model && self.info.session.daemon.has_conversation())
            .then_some(current)
    }

    /// The status line for a switch to `model` waiting for the running
    /// turn's end.
    pub(super) fn queued_switch_status(&self, model: &ModelRef) -> String {
        let to = model_reference(&model.provider, &model.model);
        match self.handoff_from(model) {
            Some(_) => format!("handoff to {to} after this turn"),
            None => format!("model change to {to} queued for after this run"),
        }
    }

    /// The model the session lands on with no other change: the last one
    /// asked of the daemon, else its own.
    pub(super) fn settled_model(&self) -> Option<&ModelRef> {
        self.daemon_option_requests
            .iter()
            .rev()
            .find_map(|change| match change {
                SessionChange::Model { model, .. } => Some(model),
                _ => None,
            })
            .or_else(|| {
                self.daemon_options
                    .as_ref()
                    .map(|options| &options.model.current)
            })
    }

    /// Closes the switch question with the session staying where it was
    /// headed: on its model, or on one asked for before.
    pub(super) fn close_model_switch(&mut self) {
        self.input_ui.set_composer(ComposerMode::Input);
        let queued = self.settled_model().filter(|settled| {
            self.daemon_options
                .as_ref()
                .is_some_and(|options| options.model.current != **settled)
        });
        let status = match queued {
            Some(model) => self.queued_switch_status(model),
            None => "model unchanged".to_owned(),
        };
        self.set_status(status);
    }

    /// The person said yes: the switch goes to the daemon. The model
    /// picker under a pick's question then closes as any pick closes it.
    pub(super) fn confirm_model_switch(
        &mut self,
        pending: PendingSwitch,
        parent: Option<Box<UiPicker>>,
    ) -> anyhow::Result<()> {
        let PendingSwitch { request, trigger } = pending;
        match parent {
            Some(picker) => self.input_ui.set_composer(ComposerMode::Picker(*picker)),
            None => self.input_ui.set_composer(ComposerMode::Input),
        }
        self.send_model_switch(request, trigger)?;
        match trigger {
            SwitchTrigger::Picker => self.close_model_picker(),
            SwitchTrigger::SignIn
            | SwitchTrigger::Command
            | SwitchTrigger::Cycle
            | SwitchTrigger::Launch => Ok(()),
        }
    }

    /// The person said no: the session stays on its model.
    pub(super) fn cancel_model_switch(
        &mut self,
        pending: PendingSwitch,
        parent: Option<Box<UiPicker>>,
    ) -> anyhow::Result<()> {
        if !self.restore_choice_parent(parent) {
            self.close_model_switch();
        }
        match pending.trigger {
            SwitchTrigger::Launch => {
                self.set_status("kept the session's model; --model was not applied");
                self.apply_launch_rest()?;
            }
            SwitchTrigger::Picker
            | SwitchTrigger::Command
            | SwitchTrigger::Cycle
            | SwitchTrigger::SignIn => {}
        }
        Ok(())
    }

    /// Asks the daemon for the switch, then does what `trigger` does once
    /// it is asked. Returns whether the request was queued.
    fn send_model_switch(
        &mut self,
        request: SwitchRequest,
        trigger: SwitchTrigger,
    ) -> anyhow::Result<bool> {
        let SwitchRequest { model, auth } = request;
        let asked = self.daemon_option_requests.len();
        self.configure_daemon(SessionChange::Model {
            model: model.clone(),
            auth,
            // The launch sets the session up, as it would without asking.
            setup: match trigger {
                SwitchTrigger::Launch => true,
                SwitchTrigger::Picker
                | SwitchTrigger::Command
                | SwitchTrigger::Cycle
                | SwitchTrigger::SignIn => false,
            },
        })?;
        let sent = self.daemon_option_requests.len() > asked;
        match trigger {
            // First-run setup ends with its model, once the daemon was
            // asked for it: a change that could not be sent leaves the
            // step open under its error. One the daemon then refuses shows
            // as an error row in the session.
            SwitchTrigger::Picker | SwitchTrigger::Command if sent => {
                if self.setup_step() == Some(super::setup_screen::SetupStep::ChooseModel) {
                    self.save_setup_model(&model);
                }
                self.finish_setup_screen();
            }
            // Asked for, the switch counts as made: the daemon builds the
            // provider from the credential it just saved, and says so in
            // the session if it cannot.
            SwitchTrigger::SignIn if sent => {
                self.info.services.auth_unavailable = None;
            }
            SwitchTrigger::Launch => {
                self.apply_launch_rest()?;
            }
            SwitchTrigger::Picker
            | SwitchTrigger::Command
            | SwitchTrigger::SignIn
            | SwitchTrigger::Cycle => {}
        }
        Ok(sent)
    }

    /// Sends the launch's settings that waited for its switch's answer.
    fn apply_launch_rest(&mut self) -> anyhow::Result<()> {
        let rest = self.launch_switch.take().map(|launch| launch.rest);
        for change in rest.into_iter().flatten() {
            self.configure_daemon(change)?;
        }
        Ok(())
    }

    /// Whether the launch's `--model` still waits, for the replay's end or
    /// for the person's answer. A launch prompt and held turns wait behind
    /// it, so they run on the model the person chose.
    pub(super) fn launch_switch_waits(&self) -> bool {
        self.launch_switch.is_some() || self.info.session.daemon.holds_launch_switch()
    }

    /// Asks the launch's held switch once the composer is plain: the
    /// question must not replace a daemon prompt, which a running turn's
    /// prompts do to it in turn. Run after each batch of daemon views,
    /// which bring the switch, so a question a prompt replaced comes back
    /// once that prompt closes.
    pub(super) fn show_launch_switch(&mut self) -> anyhow::Result<()> {
        let Some(launch) = &self.launch_switch else {
            return Ok(());
        };
        if !matches!(self.input_ui.composer(), ComposerMode::Input) {
            return Ok(());
        }
        let request = launch.request.clone();
        self.request_model_switch(request, SwitchTrigger::Launch)?;
        Ok(())
    }

    /// Moves an open pin-cycle question on when `key` is a cycle key.
    /// Returns whether it took the key.
    pub(super) fn retarget_model_switch(&mut self, key: KeyEvent) -> anyhow::Result<bool> {
        if self.cycle_switch_target().is_none() {
            return Ok(false);
        }
        self.handle_favorite_cycle_key(key)
    }

    /// The model the open pin-cycle question offers, if one is open.
    pub(super) fn cycle_switch_target(&self) -> Option<&ModelRef> {
        match self.input_ui.composer() {
            ComposerMode::InlineChoice(InlineChoiceModal {
                pending:
                    InlineChoicePending::SwitchModel(PendingSwitch {
                        request,
                        trigger: SwitchTrigger::Cycle,
                    }),
                ..
            }) => Some(&request.model),
            _ => None,
        }
    }

    /// Takes `key` for a question that can be answered while a turn runs: a
    /// model switch, which then waits for the turn's end, or a delete of
    /// saved sessions. Returns whether one was open.
    pub(super) async fn handle_running_choice_key(
        &mut self,
        key: KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if !matches!(
            self.input_ui.composer(),
            ComposerMode::InlineChoice(InlineChoiceModal {
                pending: InlineChoicePending::SwitchModel(_)
                    | InlineChoicePending::DeleteSession { .. }
                    | InlineChoicePending::DeleteDirectorySessions { .. }
                    | InlineChoicePending::CleanupMissingSessionDirectories { .. },
                ..
            })
        ) {
            return Ok(false);
        }
        self.handle_inline_choice_key(key, terminal).await?;
        Ok(true)
    }
}

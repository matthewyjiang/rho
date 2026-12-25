//! Persistent reasoning is an opt-in for this live session, never a preference.

use rho_protocol::SessionChange;

use super::{idle_input::HeldOrigin, App, ComposerMode, Entry};

impl App {
    fn pending_persistent_reasoning(&self) -> Option<bool> {
        self.daemon_option_requests.iter().rev().find_map(|change| {
            if let SessionChange::PersistentReasoning { enabled } = change {
                Some(*enabled)
            } else {
                None
            }
        })
    }

    /// Turns persistent reasoning on or off, or over with `None`.
    pub(super) fn set_persistent_reasoning(&mut self, on: Option<bool>) -> anyhow::Result<()> {
        let pending = self.pending_persistent_reasoning();
        let requested = pending.or(self.persistent_reasoning);
        let enabled = on.unwrap_or(requested != Some(true));
        if self.persistent_reasoning.is_none() {
            if enabled {
                self.insert_entry(&Entry::Error(
                    "persistent reasoning is not available for this model or daemon".into(),
                ));
            } else {
                self.set_status("persistent reasoning is off");
            }
            return Ok(());
        }
        if requested == Some(enabled) {
            if pending.is_none() {
                self.report_persistent_reasoning(enabled);
            }
            return Ok(());
        }
        self.configure_daemon(SessionChange::PersistentReasoning { enabled })?;
        // Not pending when it could not be sent.
        if self.pending_persistent_reasoning() == Some(enabled) {
            self.expect_own_change();
        }
        Ok(())
    }

    /// A draft or daemon event, never an optimistic prediction from a command.
    pub(super) fn show_persistent_reasoning(&mut self, enabled: Option<bool>) {
        if self.persistent_reasoning == enabled {
            return;
        }
        let was_enabled = self.persistent_reasoning == Some(true);
        self.persistent_reasoning = enabled;
        let own = matches!(self.input_ui.composer(), ComposerMode::Picker(page) if page.own_change);
        self.refresh_open_config_page();
        // The person flipped it again before the first flip showed.
        // Only the last request tells: one that showed may still be pending.
        let again = self.pending_persistent_reasoning();
        if own && again.is_some_and(|again| Some(again) != enabled) {
            self.expect_own_change();
        }
        match enabled {
            Some(true) => self.report_persistent_reasoning(/*enabled*/ true),
            Some(false) if was_enabled => {
                if self.pending_persistent_reasoning() != Some(false) {
                    self.stop_pending_prompts();
                }
                self.report_persistent_reasoning(/*enabled*/ false);
            }
            None if was_enabled => {
                self.stop_pending_prompts();
                self.set_status("persistent reasoning is off: unavailable");
            }
            Some(false) | None => {}
        }
    }

    /// The request queue protects a prompt once submitted, but follow-ups
    /// and prompts waiting on tool discovery have not reached it yet. Give
    /// those back instead of running them after a refusal or a reset, or once
    /// the daemon is gone. A workflow launch came from no composer, so a row
    /// says that it did not start.
    pub(super) fn stop_pending_prompts(&mut self) {
        self.start_follow_ups = false;
        // Queued after the held ones, which go above them.
        self.restore_pending_work_to_input();
        while let Some(held) = self.held_turns.pop_back() {
            match held.origin {
                HeldOrigin::Composer => {
                    self.give_back_turn(held.turn, held.media, held.paste_segments);
                }
                HeldOrigin::WorkflowHub => {
                    let why = self.info.session.daemon.why_ended();
                    let why = why.unwrap_or("the session's settings changed");
                    self.insert_entry(&Entry::Error(format!(
                        "could not start the workflow: {why}"
                    )));
                }
            }
        }
        self.clear_tool_sources_loading_activity();
    }

    fn report_persistent_reasoning(&mut self, enabled: bool) {
        self.set_status(if enabled {
            "persistent reasoning is on (beta): up to 24h per turn, may cost more; Codex unverified"
        } else {
            "persistent reasoning is off: using the selected reasoning effort"
        });
    }
}

/// What the user expects the next prompt to run with. A queued toggle
/// changes that expectation, but not the displayed state, until confirmed.
pub(super) struct PromptMode {
    shown: bool,
    requested: Option<bool>,
}

impl App {
    pub(super) fn prompt_mode(&self) -> PromptMode {
        PromptMode {
            shown: self.persistent_reasoning == Some(true),
            requested: self.pending_persistent_reasoning(),
        }
    }
}

impl PromptMode {
    pub(super) fn requires_confirmation(&self) -> bool {
        self.shown || self.requested.is_some()
    }

    /// Whether the next prompt is to run with persistent reasoning.
    pub(super) fn expects_persistent(&self) -> bool {
        self.requested.unwrap_or(self.shown)
    }

    /// The request queue has settled. Check the daemon's events before
    /// sending, including a reset that carries no event for this setting.
    pub(super) fn check(&self, views: &[super::daemon_events::DaemonView]) -> anyhow::Result<()> {
        use super::daemon_events::DaemonView;
        let effective = views.iter().rev().find_map(|view| match view {
            DaemonView::PersistentReasoning(enabled) => Some(*enabled == Some(true)),
            DaemonView::Clear => Some(false),
            _ => None,
        });
        anyhow::ensure!(
            effective.unwrap_or(self.shown) == self.expects_persistent(),
            "persistent reasoning changed or was not confirmed; check /persistent before resending"
        );
        Ok(())
    }
}

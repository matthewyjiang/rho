//! The panel above the message box: the steers the running turn has yet to
//! take, and the messages that wait in the session's queue. Its keys take one
//! back into the message box or remove it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rho_protocol::TurnId;

use super::{message_history, App, ComposerMode, Entry, QueuedPrompt};

#[derive(Debug)]
pub(super) struct AcceptedSteering {
    pub(super) id: rho_sdk::SteeringId,
    pub(super) prompt: QueuedPrompt,
    pub(super) delivered: bool,
    /// It may have applied among events the TUI missed.
    pub(super) in_doubt: bool,
}

#[derive(Debug, Default)]
pub(super) struct PendingInputPanel {
    focused: bool,
    selected: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingInputRef {
    AcceptedSteering(usize),
    LocalSteering(usize),
    /// A message of the queue.
    Queued(usize),
}

#[derive(Debug)]
pub(super) enum PendingSelectionAnchor {
    Accepted(rho_sdk::SteeringId),
    Local(usize),
    Queued(TurnId),
}

#[derive(Debug)]
pub(super) enum PendingInputAction {
    EditAccepted {
        id: rho_sdk::SteeringId,
        prompt: QueuedPrompt,
    },
    DiscardAccepted {
        id: rho_sdk::SteeringId,
    },
    EditQueued(TurnId),
    RemoveQueued(TurnId),
}

impl App {
    pub(super) fn pending_input_focused(&self) -> bool {
        self.pending.input_panel().focused
    }

    pub(super) fn handle_pending_input_key(&mut self, key: KeyEvent) -> bool {
        // An open panel covers the queue and has the keys.
        if matches!(self.input_ui.composer(), ComposerMode::Panel(_)) {
            return false;
        }
        if self
            .info
            .runtime
            .keybindings
            .manage_pending_input
            .matches(key)
        {
            if self.pending.is_empty() {
                self.notify_status("no pending input");
            } else {
                self.pending.input_panel_mut().focused = !self.pending.input_panel().focused;
                if self.pending.input_panel().focused {
                    self.select_pending_recall_target();
                }
            }
            self.ctrl_c_streak = 0;
            return true;
        }

        if !self.pending.input_panel().focused {
            if self
                .info
                .runtime
                .keybindings
                .edit_pending_input
                .matches(key)
            {
                self.recall_latest_pending_input();
                self.ctrl_c_streak = 0;
                return true;
            }
            return false;
        }

        if self
            .info
            .runtime
            .keybindings
            .edit_pending_input
            .matches(key)
        {
            self.recall_latest_pending_input();
            self.ctrl_c_streak = 0;
            return true;
        }

        let count = self.pending.len();
        match (key.modifiers, key.code) {
            (_, KeyCode::Esc) => {
                self.pending.input_panel_mut().focused = false;
            }
            (_, KeyCode::Up) => {
                self.pending.input_panel_mut().selected =
                    self.pending.input_panel().selected.saturating_sub(1);
            }
            (_, KeyCode::Down) => {
                self.pending.input_panel_mut().selected =
                    (self.pending.input_panel().selected + 1).min(count.saturating_sub(1));
            }
            (_, KeyCode::Home) => self.pending.input_panel_mut().selected = 0,
            (_, KeyCode::End) => self.pending.input_panel_mut().selected = count.saturating_sub(1),
            (_, KeyCode::Enter) => self.edit_selected_pending_input(),
            (_, KeyCode::Backspace | KeyCode::Delete) => {
                self.discard_selected_pending_input();
            }
            (modifiers, KeyCode::Char(_))
                if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.pending.input_panel_mut().focused = false;
                return false;
            }
            _ => {}
        }
        self.ctrl_c_streak = 0;
        true
    }

    /// Asks the daemon for what the panel's last key asked.
    pub(super) async fn carry_out_pending_input_action(&mut self) {
        match self.pending.take_input_action() {
            None => {}
            Some(PendingInputAction::EditAccepted { id, prompt }) => {
                self.withdraw_steer(id, Some(prompt)).await;
            }
            Some(PendingInputAction::DiscardAccepted { id }) => {
                self.withdraw_steer(id, /*edit_prompt*/ None).await;
            }
            Some(PendingInputAction::EditQueued(turn)) => self.edit_queued(&turn).await,
            Some(PendingInputAction::RemoveQueued(turn)) => self.remove_queued(&turn).await,
        }
    }

    /// Shows what withdrawing the steer `id` did, which `edit_prompt` goes
    /// back in the message box for.
    pub(super) fn finish_steering_retraction(
        &mut self,
        id: rho_sdk::SteeringId,
        edit_prompt: Option<QueuedPrompt>,
        result: Result<rho_sdk::SteeringRetraction, String>,
    ) {
        match result {
            Ok(rho_sdk::SteeringRetraction::Retracted) => {
                let _ = self.take_accepted_steering(std::slice::from_ref(&id));
                if let Some(prompt) = edit_prompt {
                    self.give_back_prompt(prompt);
                    self.notify_status("editing retracted steer");
                } else {
                    self.notify_status("steer discarded");
                }
            }
            Ok(rho_sdk::SteeringRetraction::Delivered) => {
                // The provider already received it mid-turn. It stays pending until
                // the SDK emits SteeringApplied, the authority for transcript insertion.
                self.notify_status("steer was already sent to the model");
            }
            Ok(rho_sdk::SteeringRetraction::AlreadyApplied) => {
                // SteeringApplied, not this receipt, inserts the steer into the transcript.
                // One in doubt applied among the missed events, so none follows.
                self.pending
                    .accepted_steering_mut()
                    .retain(|steer| steer.id != id || !steer.in_doubt);
                self.notify_status("steer can no longer be changed");
            }
            // Not the running turn's: the end of the one that had it, which is
            // still to show, puts it in the message box unless it was read.
            Ok(rho_sdk::SteeringRetraction::NotFound) if edit_prompt.is_some() => {
                self.notify_status("the turn this steer was for just ended");
            }
            Ok(rho_sdk::SteeringRetraction::NotFound) => {
                let _ = self.take_accepted_steering(std::slice::from_ref(&id));
                self.notify_status("steer is no longer pending");
            }
            Err(error) => {
                self.notify_status(format!(
                    "could not confirm steer retraction; it remains pending: {error}"
                ));
            }
        }
    }

    pub(super) fn record_delivered_steering(&mut self, id: &rho_sdk::SteeringId) {
        if let Some(entry) = self
            .pending
            .accepted_steering_mut()
            .iter_mut()
            .find(|entry| &entry.id == id)
        {
            entry.delivered = true;
        }
    }

    pub(super) fn record_applied_steering(&mut self, ids: &[rho_sdk::SteeringId]) {
        let prompts = self.take_accepted_steering(ids);
        if prompts.is_empty() {
            return;
        }
        self.finish_streams();
        for prompt in prompts {
            self.insert_entry(&Entry::User(message_history::render_user_entry(
                &prompt.display_prompt,
                &prompt.media,
            )));
        }
    }

    /// Drops the accepted steers `ids` from the pending panel and returns
    /// them.
    pub(super) fn take_accepted_steering(
        &mut self,
        ids: &[rho_sdk::SteeringId],
    ) -> Vec<QueuedPrompt> {
        let selection = self.pending_selection();
        let mut prompts = Vec::new();
        self.pending.accepted_steering_mut().retain(|entry| {
            if !ids.contains(&entry.id) {
                return true;
            }
            prompts.push(entry.prompt.clone());
            false
        });
        self.restore_pending_selection(selection);
        self.pending_input_changed();
        prompts
    }

    /// Selects what the edit key takes back: the last steer, else the message
    /// to go on with. That is the first that waits for the person, so that
    /// sending it again keeps the order, and otherwise the last they sent.
    pub(super) fn select_pending_recall_target(&mut self) {
        let steers = self.pending.steers();
        let queue = self.pending.queue();
        let target = if steers > 0 {
            steers - 1
        } else if queue.held {
            0
        } else {
            let mut messages = queue.messages.iter();
            messages
                .rposition(|message| message.from.is_none())
                .unwrap_or(queue.messages.len().saturating_sub(1))
        };
        self.pending.input_panel_mut().selected = target;
    }

    pub(super) fn pending_input_changed(&mut self) {
        let count = self.pending.len();
        self.clamp_pending_input_selection(count);
        if count == 0 {
            self.pending.input_panel_mut().focused = false;
        }
    }

    fn pending_input_refs(&self) -> Vec<PendingInputRef> {
        (0..self.pending.accepted_steering().len())
            .map(PendingInputRef::AcceptedSteering)
            .chain((0..self.pending.steering_prompts().len()).map(PendingInputRef::LocalSteering))
            .chain((0..self.pending.queue().messages.len()).map(PendingInputRef::Queued))
            .collect()
    }

    /// What the panel has selected, to select it again once its rows changed.
    pub(super) fn pending_selection(&self) -> Option<PendingSelectionAnchor> {
        match self
            .pending_input_refs()
            .get(self.pending.input_panel().selected)?
        {
            PendingInputRef::AcceptedSteering(index) => self
                .pending
                .accepted_steering()
                .get(*index)
                .map(|entry| PendingSelectionAnchor::Accepted(entry.id.clone())),
            PendingInputRef::LocalSteering(index) => Some(PendingSelectionAnchor::Local(*index)),
            PendingInputRef::Queued(index) => {
                let message = self.pending.queue().messages.get(*index)?;
                Some(PendingSelectionAnchor::Queued(message.turn.clone()))
            }
        }
    }

    /// Selects `selection` again while the panel has the keys. Without them
    /// the edit key takes what it would after any change.
    pub(super) fn restore_pending_selection(&mut self, selection: Option<PendingSelectionAnchor>) {
        if !self.pending.input_panel().focused {
            self.select_pending_recall_target();
            return;
        }
        let Some(selection) = selection else {
            return;
        };
        let selected = match selection {
            PendingSelectionAnchor::Accepted(id) => self
                .pending
                .accepted_steering()
                .iter()
                .position(|entry| entry.id == id),
            PendingSelectionAnchor::Local(index) => {
                Some(self.pending.accepted_steering().len() + index)
            }
            PendingSelectionAnchor::Queued(turn) => {
                let mut messages = self.pending.queue().messages.iter();
                let index = messages.position(|message| message.turn == turn);
                index.map(|index| self.pending.steers() + index)
            }
        };
        if let Some(selected) = selected {
            self.pending.input_panel_mut().selected = selected;
        }
    }

    fn clamp_pending_input_selection(&mut self, count: usize) {
        self.pending.input_panel_mut().selected = self
            .pending
            .input_panel()
            .selected
            .min(count.saturating_sub(1));
    }

    pub(super) fn recall_latest_pending_input(&mut self) {
        self.select_pending_recall_target();
        self.edit_selected_pending_input();
    }

    fn edit_selected_pending_input(&mut self) {
        // Its place is taken, by a picker or a question.
        if !matches!(self.input_ui.composer(), ComposerMode::Input) {
            self.notify_status("return to the message box before editing pending input");
            return;
        }
        let Some(item) = self
            .pending_input_refs()
            .get(self.pending.input_panel().selected)
            .copied()
        else {
            return;
        };
        match item {
            PendingInputRef::AcceptedSteering(index) => {
                let entry = &self.pending.accepted_steering()[index];
                self.pending
                    .set_input_action(Some(PendingInputAction::EditAccepted {
                        id: entry.id.clone(),
                        prompt: entry.prompt.clone(),
                    }));
            }
            PendingInputRef::LocalSteering(index) => {
                if let Some(prompt) = self.pending.steering_prompts_mut().remove(index) {
                    self.give_back_prompt(prompt);
                    self.notify_status("editing queued steer");
                }
            }
            PendingInputRef::Queued(index) => {
                let turn = self.pending.queue().messages[index].turn.clone();
                self.pending
                    .set_input_action(Some(PendingInputAction::EditQueued(turn)));
            }
        }
        self.pending.input_panel_mut().focused = false;
        self.pending_input_changed();
    }

    fn discard_selected_pending_input(&mut self) {
        let Some(item) = self
            .pending_input_refs()
            .get(self.pending.input_panel().selected)
            .copied()
        else {
            return;
        };
        match item {
            PendingInputRef::AcceptedSteering(index) => {
                let id = self.pending.accepted_steering()[index].id.clone();
                self.pending
                    .set_input_action(Some(PendingInputAction::DiscardAccepted { id }));
            }
            PendingInputRef::LocalSteering(index) => {
                self.pending.steering_prompts_mut().remove(index);
                self.notify_status("queued steer discarded");
            }
            PendingInputRef::Queued(index) => {
                let turn = self.pending.queue().messages[index].turn.clone();
                self.pending
                    .set_input_action(Some(PendingInputAction::RemoveQueued(turn)));
            }
        }
        self.pending_input_changed();
    }
}

mod render;

#[cfg(test)]
#[path = "pending_input_tests.rs"]
mod tests;

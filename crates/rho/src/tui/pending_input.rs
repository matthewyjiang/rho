//! The panel above the message box: the messages that wait in the session's
//! queue, those the running turn has yet to read first. Its keys take one
//! back into the message box or remove it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rho_protocol::{QueuedMessage, TurnId};

use super::{App, ComposerMode};

#[derive(Debug, Default)]
pub(super) struct PendingInputPanel {
    focused: bool,
    selected: usize,
}

#[derive(Debug)]
pub(super) enum PendingInputAction {
    Edit(TurnId),
    Remove(TurnId),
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
            Some(PendingInputAction::Edit(turn)) => self.edit_queued(&turn).await,
            Some(PendingInputAction::Remove(turn)) => self.remove_queued(&turn).await,
        }
    }

    /// Selects what the edit key takes back, of the messages the person sent:
    /// the first when they are held, so that sending it again keeps the
    /// order, else the last for the turn under way, else the last. With none
    /// of theirs, the last that waits, which can only be removed.
    pub(super) fn select_pending_recall_target(&mut self) {
        let steers = self.steers();
        let queue = self.pending.queue();
        let sent = |message: &QueuedMessage| message.from.is_none();
        let own = if queue.held {
            queue.messages.iter().position(sent)
        } else {
            let last = queue.messages[..steers].iter().rposition(sent);
            last.or_else(|| queue.messages.iter().rposition(sent))
        };
        let target = own.unwrap_or(queue.messages.len().saturating_sub(1));
        self.pending.input_panel_mut().selected = target;
    }

    pub(super) fn pending_input_changed(&mut self) {
        let count = self.pending.len();
        self.clamp_pending_input_selection(count);
        if count == 0 {
            self.pending.input_panel_mut().focused = false;
        }
    }

    /// What the panel has selected, to select it again once its rows changed.
    pub(super) fn pending_selection(&self) -> Option<TurnId> {
        let messages = &self.pending.queue().messages;
        let selected = messages.get(self.pending.input_panel().selected)?;
        Some(selected.turn.clone())
    }

    /// Selects `selection` again while the panel has the keys. Without them
    /// the edit key takes what it would after any change.
    pub(super) fn restore_pending_selection(&mut self, selection: Option<TurnId>) {
        if !self.pending.input_panel().focused {
            self.select_pending_recall_target();
            return;
        }
        let mut messages = self.pending.queue().messages.iter();
        let selected = messages.position(|message| Some(&message.turn) == selection.as_ref());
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
        // In the message box it would go out again as the person's.
        if self.selects_anothers() {
            self.notify_status("another sender's message can only be removed");
            return;
        }
        self.act_on_selected(PendingInputAction::Edit);
        self.pending.input_panel_mut().focused = false;
    }

    /// Whether the person did not send the message the panel has selected.
    fn selects_anothers(&self) -> bool {
        let messages = &self.pending.queue().messages;
        let selected = messages.get(self.pending.input_panel().selected);
        selected.is_some_and(|message| message.from.is_some())
    }

    fn discard_selected_pending_input(&mut self) {
        self.act_on_selected(PendingInputAction::Remove);
    }

    fn act_on_selected(&mut self, action: fn(TurnId) -> PendingInputAction) {
        let selected = self.pending_selection();
        self.pending.set_input_action(selected.map(action));
    }
}

mod render;

#[cfg(test)]
#[path = "pending_input_tests.rs"]
mod tests;

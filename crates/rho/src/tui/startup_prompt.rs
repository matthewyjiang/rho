//! Submit a CLI `--prompt` once the interactive composer is free.

use crate::tui::DefaultTerminal;

use super::{exclusive_screen::ExclusiveOccupant, App};

impl App {
    /// Start the take-once CLI prompt after first paint.
    ///
    /// Waits while setup, in-place attach, or another composer mode owns the
    /// keyboard, then submits through the same path as Enter. MCP connect still
    /// holds the turn until servers settle. It goes alone: the unsent text
    /// the message box shows is set aside until the prompt left the box.
    pub(super) async fn start_startup_prompt(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if !matches!(self.exclusive, ExclusiveOccupant::Session)
            || self.input_ui.composer().blocks_held_turn_start()
            || self.is_ui_busy()
            || self.launch_switch_waits()
            || self.input_ui.has_pending_attachments()
        {
            return Ok(false);
        }
        let Some(prompt) = self.info.session.startup_prompt.take() else {
            return Ok(false);
        };
        self.drafts.aside = Some(self.message_box());
        self.clear_message_box();
        self.input_ui.set_text(prompt);
        self.input_ui.set_cursor(self.input_ui.char_len());
        self.submit(terminal).await?;
        Ok(true)
    }
}

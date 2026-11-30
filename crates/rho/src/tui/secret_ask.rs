//! The masked prompt for a daemon's secret ask: the person types the secret
//! an MCP server reads, or declines.
//!
//! The value leaves only in the reply, which becomes the daemon's answer.
//! It never reaches the transcript, the prompt history, or a log: the field
//! takes no paste burst, `Debug` hides it, and the buffer is wiped once the
//! prompt closes, answered or not.

use std::fmt;

use crossterm::event::KeyEvent;
use rho_protocol::{SecretAsk, SecretValue};
use tokio::sync::oneshot;
use zeroize::Zeroize;

use super::{
    composer_chrome,
    line_editor::LineEditor,
    line_editor_view::EditorPresentation,
    masked_input::{apply_masked_key, MaskedKey},
    panel_text::indented_wrapped_lines,
    styled_line, truncate_one_line,
    view_composer::{editor_frame, ComposerFrame},
    App, ComposerMode, LineFill, Theme, UserWait,
};

/// What the person gave at a secret ask.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SecretReply {
    Save(SecretValue),
    Decline,
}

/// The open secret ask: what it asks, the masked field, and where the
/// reply goes.
pub(super) struct SecretAskComposer {
    ask: SecretAsk,
    pub(super) editor: LineEditor,
    /// The person pressed Enter on a blank field; the prompt says it needs
    /// a value until they type.
    blank_refused: bool,
    reply: Option<oneshot::Sender<SecretReply>>,
    /// `/side` was open when the prompt replaced it, so it comes back.
    restore_side: bool,
}

impl SecretAskComposer {
    fn new(ask: SecretAsk, reply: oneshot::Sender<SecretReply>, restore_side: bool) -> Self {
        Self {
            ask,
            editor: LineEditor::new(""),
            blank_refused: false,
            reply: Some(reply),
            restore_side,
        }
    }

    /// What `key` does: a reply once the person gave one, none while they
    /// type or Enter hits a blank field.
    fn apply_key(&mut self, key: KeyEvent) -> Option<SecretReply> {
        match apply_masked_key(&mut self.editor, key) {
            MaskedKey::Handled => {
                self.blank_refused &= self.editor.value.is_empty();
                None
            }
            MaskedKey::Submit => {
                let reply = typed_reply(&self.editor.value);
                self.blank_refused = reply.is_none();
                reply
            }
            MaskedKey::Cancel => Some(SecretReply::Decline),
        }
    }

    fn respond(&mut self, reply: SecretReply) {
        self.editor.value.zeroize();
        if let Some(sender) = self.reply.take() {
            let _ = sender.send(reply);
        }
    }
}

impl Drop for SecretAskComposer {
    fn drop(&mut self) {
        self.editor.value.zeroize();
    }
}

impl fmt::Debug for SecretAskComposer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecretAskComposer")
            .field("ask", &self.ask)
            .field("editor", &"[redacted]")
            .field("blank_refused", &self.blank_refused)
            .finish_non_exhaustive()
    }
}

/// The reply Enter gives for `typed`: the value, trimmed as a pasted key
/// often needs, or none when nothing is left.
fn typed_reply(typed: &str) -> Option<SecretReply> {
    let value = typed.trim();
    (!value.is_empty()).then(|| SecretReply::Save(SecretValue::new(value)))
}

/// The prompt: the server it is for, the agent's reason, then the masked
/// field under its key hints.
pub(super) fn secret_ask_frame(composer: &SecretAskComposer, width: usize) -> ComposerFrame {
    let ask = &composer.ask;
    let mut lines = vec![styled_line(
        truncate_one_line(&format!("Secret for {}", ask.server), width),
        width,
        Theme::input_prompt(),
        LineFill::Natural,
    )];
    if let Some(reason) = ask
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
    {
        lines.extend(indented_wrapped_lines(
            reason,
            /*indent*/ 0,
            width,
            Theme::text(),
        ));
    }
    let field = if composer.blank_refused {
        format!("{} must not be empty", ask.name)
    } else {
        format!("enter {}", ask.name)
    };
    let prompt = format!(
        "{field}  {}",
        composer_chrome::join_footer_parts(["Enter save", "Esc decline"])
    );
    let mut frame = editor_frame(
        &prompt,
        composer.editor.viewport(EditorPresentation::Masked, width),
        width,
    );
    frame.cursor.y = frame.cursor.y.saturating_add(lines.len() as u16);
    lines.append(&mut frame.lines);
    frame.lines = lines;
    frame
}

impl App {
    /// Opens the masked prompt for `ask`, whose reply goes to `reply`.
    pub(super) async fn open_secret_ask(
        &mut self,
        ask: SecretAsk,
        reply: oneshot::Sender<SecretReply>,
    ) {
        let restore_side = self.side_overlay_open();
        self.input_ui
            .set_composer(ComposerMode::SecretAsk(SecretAskComposer::new(
                ask,
                reply,
                restore_side,
            )));
        self.set_status(UserWait::Secret.message());
        self.wait_for_user(UserWait::Secret).await;
    }

    /// Closes the prompt unanswered, as when its request closed elsewhere.
    pub(super) fn withdraw_secret_ask(&mut self) {
        match self.input_ui.take_composer() {
            ComposerMode::SecretAsk(composer) => self.restore_after_secret_ask(&composer),
            composer => self.input_ui.set_composer(composer),
        }
    }

    /// Keys for the open secret ask, which owns the keyboard while open.
    /// Returns whether it was open.
    pub(super) fn handle_secret_ask_key(&mut self, key: KeyEvent) -> bool {
        let ComposerMode::SecretAsk(composer) = self.input_ui.composer_mut() else {
            return false;
        };
        let reply = composer.apply_key(key);
        self.ctrl_c_streak = 0;
        let Some(reply) = reply else {
            return true;
        };
        if let ComposerMode::SecretAsk(mut composer) = self.input_ui.take_composer() {
            composer.respond(reply);
            self.restore_after_secret_ask(&composer);
        }
        if self.daemon_turn_runs() {
            self.set_status("running");
        }
        true
    }

    fn restore_after_secret_ask(&mut self, composer: &SecretAskComposer) {
        if composer.restore_side && self.side_chat.is_some() {
            self.input_ui.set_composer(ComposerMode::Side);
        }
    }
}

#[cfg(test)]
#[path = "secret_ask_tests.rs"]
mod tests;

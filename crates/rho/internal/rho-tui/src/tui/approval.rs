use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{backend::Backend, Terminal};
use rho_sdk::ApprovalDecision;
use tokio::sync::oneshot;

use super::{
    composer_pointer::ChoiceClick, notifications::Notification, App, ComposerMode, UserWait,
};

mod daemon_ask;
mod render;
mod seen;

use render::{approval_detail_line_count, approval_detail_page_lines};
pub(in crate::tui) use render::{approval_frame, push_indented, ApprovalPrompt};
pub(in crate::tui) use seen::Page;
use seen::Seen;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ApprovalKeyOutcome {
    Ignored,
    Handled,
}

/// Fail-closed choice set for the supervised approval prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum ApprovalChoice {
    AllowOnce,
    AllowForSession,
    #[default]
    Deny,
}

/// What an approval prompt lets the person choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Offer {
    /// A tool may use a capability. The prompt takes the keyboard and
    /// starts on [`ApprovalChoice::Deny`], as a turn waits.
    Capability,
    /// The bot may do what it asks, which `allow` names. No turn waits, so
    /// the prompt waits beside the message box, with nothing chosen.
    Bot { allow: &'static str },
}

impl Offer {
    pub(in crate::tui) const fn choices(self) -> &'static [ApprovalChoice] {
        match self {
            Self::Capability => &ApprovalChoice::ALL,
            Self::Bot { .. } => &[ApprovalChoice::AllowOnce, ApprovalChoice::Deny],
        }
    }

    pub(super) const fn label(self, choice: ApprovalChoice) -> &'static str {
        match (self, choice) {
            (Self::Bot { allow }, ApprovalChoice::AllowOnce) => allow,
            (Self::Bot { .. }, ApprovalChoice::Deny) => "Refuse",
            (Self::Capability, ApprovalChoice::AllowOnce) => "Allow once",
            (_, ApprovalChoice::AllowForSession) => "Allow for session",
            (Self::Capability, ApprovalChoice::Deny) => "Deny",
        }
    }
}

impl ApprovalChoice {
    pub(super) const ALL: [Self; 3] = [Self::AllowOnce, Self::AllowForSession, Self::Deny];

    pub(super) fn decision(self) -> ApprovalDecision {
        match self {
            Self::AllowOnce => ApprovalDecision::AllowOnce,
            Self::AllowForSession => ApprovalDecision::AllowForSession,
            Self::Deny => ApprovalDecision::Deny {
                reason: rho_sessions::permission_policy::DENIED_BY_USER.into(),
            },
        }
    }
}

#[derive(Debug)]
pub(super) struct ApprovalComposer {
    prompt: ApprovalPrompt,
    /// Where the decision goes. Dropped unanswered, it says nothing was
    /// decided.
    reply: Option<oneshot::Sender<ApprovalDecision>>,
    active: Option<ApprovalChoice>,
    /// First visible detail line, measured from the start of the request.
    detail_offset: usize,
    /// What the screen has shown of the details.
    seen: Seen,
}

impl ApprovalComposer {
    fn new(prompt: ApprovalPrompt, reply: oneshot::Sender<ApprovalDecision>) -> Self {
        let active = match prompt.offer {
            Offer::Capability => Some(ApprovalChoice::Deny),
            Offer::Bot { .. } => None,
        };
        Self {
            prompt,
            reply: Some(reply),
            active,
            detail_offset: 0,
            seen: Seen::default(),
        }
    }

    pub(super) fn prompt(&self) -> &ApprovalPrompt {
        &self.prompt
    }

    pub(super) fn active(&self) -> Option<ApprovalChoice> {
        self.active
    }

    /// Whether it leaves the keyboard to the message box.
    pub(super) fn waits_beside(&self) -> bool {
        matches!(self.prompt.offer, Offer::Bot { .. })
    }

    pub(super) fn detail_offset(&self) -> usize {
        self.detail_offset
    }

    fn scroll_details_by(&mut self, delta_pages: isize, width: usize, viewport_height: usize) {
        let page_lines = approval_detail_page_lines(viewport_height).max(1);
        let detail_len = approval_detail_line_count(&self.prompt, width);
        let max_offset = detail_len.saturating_sub(page_lines);
        let current = self.detail_offset.min(max_offset);
        let delta_lines = delta_pages.saturating_mul(page_lines as isize);
        self.detail_offset = if delta_lines < 0 {
            current.saturating_sub(delta_lines.unsigned_abs())
        } else {
            current.saturating_add(delta_lines as usize).min(max_offset)
        };
        if self.is_locked(ApprovalChoice::AllowOnce) {
            // Two keys before a frame would pass over a page.
            self.detail_offset = self.detail_offset.min(self.seen.until(width));
        }
    }

    /// Highlights the choice `by` places on, as far as there is one, or the
    /// first when none is.
    fn move_by(&mut self, by: isize) {
        let choices = self.prompt.offer.choices();
        let at = choices
            .iter()
            .position(|&choice| Some(choice) == self.active);
        let next = at.map_or(0, |at| at.saturating_add_signed(by));
        self.active = Some(choices[next.min(choices.len() - 1)]);
    }

    /// The screen has rows `shown` of a frame with `page`.
    pub(super) fn painted(&mut self, page: Page, shown: Range<usize>) {
        self.seen.painted(page, shown);
    }

    /// Whether `choice` can't be made yet: a stranger wrote what the bot asks,
    /// so nobody allows a part of it that no screen has shown them.
    fn is_locked(&self, choice: ApprovalChoice) -> bool {
        match (self.prompt.offer, choice) {
            (Offer::Bot { .. }, ApprovalChoice::AllowOnce) => !self.seen.all(),
            (Offer::Bot { .. }, ApprovalChoice::AllowForSession | ApprovalChoice::Deny)
            | (Offer::Capability, _) => false,
        }
    }

    fn set_active(&mut self, choice: ApprovalChoice) {
        self.active = Some(choice);
    }

    fn respond(&mut self, decision: ApprovalDecision) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(decision);
        }
    }
}

impl App {
    /// Opens the approval prompt for `prompt`, whose decision goes to
    /// `reply`.
    pub(super) async fn open_replying_approval(
        &mut self,
        prompt: ApprovalPrompt,
        reply: oneshot::Sender<ApprovalDecision>,
    ) {
        let approval = ApprovalComposer::new(prompt, reply);
        let holds_up_turn = !approval.waits_beside();
        self.open_request(ComposerMode::Approval(approval));
        if holds_up_turn || !self.daemon_turn_runs() {
            self.set_status("approval requested");
            self.wait_for_user(UserWait::Approval).await;
        } else {
            self.send_notification(Notification::Wait(UserWait::Approval));
        }
    }

    /// Closes the approval prompt undecided, as when its request closed
    /// elsewhere.
    pub(super) fn withdraw_approval(&mut self) {
        if matches!(
            self.input_ui.request_or_composer(),
            ComposerMode::Approval(_)
        ) {
            self.close_request();
        }
    }

    /// Whether an approval has the keyboard and `key` picks, reads, answers or
    /// leaves it, so the key does nothing else. PgUp and PgDn read it with any
    /// modifier, unless that is a jump in the history.
    pub(super) fn is_approvals_own(&self, key: KeyEvent) -> bool {
        matches!(self.input_ui.composer(), ComposerMode::Approval(_))
            && match key.code {
                KeyCode::PageUp | KeyCode::PageDown => {
                    key.modifiers.is_empty() || !self.is_history_jump(key)
                }
                KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Enter
                | KeyCode::Esc
                | KeyCode::Tab => key.modifiers.is_empty(),
                _ => false,
            }
    }

    /// [`Self::handle_approval_key`] at the size of `terminal`; returns
    /// whether an approval had the keyboard. A key that is not the approval's
    /// may move the history, so what led to the request can be read again.
    pub(super) fn handle_approval_key_on<B: Backend>(
        &mut self,
        key: KeyEvent,
        terminal: &mut Terminal<B>,
    ) -> anyhow::Result<bool>
    where
        B::Error: Send + Sync + 'static,
    {
        if matches!(self.input_ui.composer(), ComposerMode::Approval(_))
            && self.handle_history_key(key, terminal)?
        {
            return Ok(true);
        }
        let size = terminal.size()?;
        let width = usize::from(size.width);
        let height = self.request_viewport_height(width, usize::from(size.height));
        let outcome = self.handle_approval_key(key, width, height)?;
        Ok(outcome == ApprovalKeyOutcome::Handled)
    }

    pub(super) fn handle_approval_key(
        &mut self,
        key: KeyEvent,
        width: usize,
        viewport_height: usize,
    ) -> anyhow::Result<ApprovalKeyOutcome> {
        if !matches!(self.input_ui.composer(), ComposerMode::Approval(_)) {
            return Ok(ApprovalKeyOutcome::Ignored);
        }

        let outcome = match key.code {
            _ if !self.is_approvals_own(key) => ApprovalKeyOutcome::Handled,
            KeyCode::Left | KeyCode::Up => {
                if let ComposerMode::Approval(approval) = self.input_ui.composer_mut() {
                    approval.move_by(-1);
                }
                ApprovalKeyOutcome::Handled
            }
            KeyCode::Right | KeyCode::Down => {
                if let ComposerMode::Approval(approval) = self.input_ui.composer_mut() {
                    approval.move_by(1);
                }
                ApprovalKeyOutcome::Handled
            }
            KeyCode::PageUp => {
                if let ComposerMode::Approval(approval) = self.input_ui.composer_mut() {
                    approval.scroll_details_by(-1, width, viewport_height);
                }
                ApprovalKeyOutcome::Handled
            }
            KeyCode::PageDown => {
                if let ComposerMode::Approval(approval) = self.input_ui.composer_mut() {
                    approval.scroll_details_by(1, width, viewport_height);
                }
                ApprovalKeyOutcome::Handled
            }
            KeyCode::Enter => {
                self.finish_approval();
                ApprovalKeyOutcome::Handled
            }
            _ => ApprovalKeyOutcome::Handled,
        };
        self.input_ui.clear_paste_burst();
        self.ctrl_c_streak = 0;
        Ok(outcome)
    }

    /// A click highlights a choice; a double click confirms it like Enter.
    pub(super) fn click_approval_choice(&mut self, choice: ApprovalChoice, click: ChoiceClick) {
        let ComposerMode::Approval(approval) = self.input_ui.composer_mut() else {
            return;
        };
        approval.set_active(choice);
        if click == ChoiceClick::Double {
            self.finish_approval();
        }
    }

    /// Answers with the highlighted choice, if one is.
    fn finish_approval(&mut self) {
        let ComposerMode::Approval(approval) = self.input_ui.composer() else {
            return;
        };
        let (Some(choice), offer) = (approval.active, approval.prompt.offer) else {
            return;
        };
        if approval.is_locked(choice) {
            return self.set_status("read it to the end first: PgDn");
        }
        if let Some(ComposerMode::Approval(mut approval)) = self.close_request() {
            approval.respond(choice.decision());
            match offer {
                Offer::Capability => {
                    self.turn.mark_approval_resolved();
                    self.set_status("running");
                }
                // Its turn, if one runs, never waited.
                Offer::Bot { .. } => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;

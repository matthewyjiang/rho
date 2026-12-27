//! Steers the running turn never read. Once it completed they go as messages,
//! as the person may have walked away; after any other end, or when the turn
//! may have read one unseen, they come back into the message box. They are
//! part of the draft of a session that is left.

use std::time::Duration;

use rho_protocol::UnsteerOutcome;
use tokio::time::{timeout_at, Instant};

use super::{App, DefaultTerminal, Entry};

/// How long leaving a session or quitting waits for the end of a turn that is
/// ending: far longer than one takes, and short enough to sit through.
const TURN_END_WAIT: Duration = Duration::from_secs(1);

const MAYBE_READ: &str =
    "rho missed part of this turn, which may have read your steer, so it is back in the message box";

impl App {
    /// The turn completed: what it never read is unsent, for
    /// [`Self::send_unread_steers`]. One it may have read unseen comes back
    /// instead: sent again, it could be carried out twice.
    pub(super) fn keep_unread_steers(&mut self) {
        let doubted = self.pending.take_doubted_steering();
        if !doubted.is_empty() {
            self.insert_entry(&Entry::Notice(MAYBE_READ.into()));
        }
        for steer in doubted.into_iter().rev() {
            self.give_back_prompt(steer.prompt);
        }
        self.pending.take_back_accepted_steering();
        self.pending.clear_input_action();
        self.pending_input_changed();
    }

    /// Sends the steers a completed turn never read, each as a message for a
    /// turn of its own. Returns whether there were any.
    pub(super) async fn send_unread_steers(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let steers: Vec<_> = self.pending.steering_prompts_mut().drain(..).collect();
        if steers.is_empty() {
            return Ok(false);
        }
        self.select_pending_recall_target();
        self.send_messages(steers, terminal).await?;
        Ok(true)
    }

    /// Puts the steers the turn that ended never read back in the message
    /// box, above what it holds.
    pub(super) fn give_back_unread_steers(&mut self) {
        self.pending.take_back_accepted_steering();
        self.pending.clear_input_action();
        while let Some(prompt) = self.pending.steering_prompts_mut().pop_back() {
            self.give_back_prompt(prompt);
        }
        self.pending_input_changed();
    }

    /// Takes back the messages the running turn has not read, so they are
    /// unsent again; one the model took is sent. A turn that is just ending
    /// answers for neither, but its end does. Returns whether each is settled:
    /// not when the daemon refused to say, and that end takes longer than
    /// [`TURN_END_WAIT`].
    pub(super) async fn take_back_unread(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let accepted = self.pending.accepted_steering().iter();
        let accepted: Vec<_> = accepted.map(|steer| steer.id.clone()).collect();
        let mut refused = false;
        // Each goes ahead of those taken back before it.
        for id in accepted.into_iter().rev() {
            match self.info.session.daemon.unsteer(&id).await {
                Ok(UnsteerOutcome::Withdrawn) => {
                    for prompt in self.take_accepted_steering(&[id]) {
                        self.pending.steering_prompts_mut().push_front(prompt);
                    }
                }
                Ok(UnsteerOutcome::Delivered | UnsteerOutcome::Applied) => {
                    self.take_accepted_steering(&[id]);
                }
                // Not the running turn's: one that ended just now, or that a
                // daemon restart cut off.
                Ok(_) => {}
                Err(_) => refused = true,
            }
        }
        let deadline = Instant::now() + TURN_END_WAIT;
        while !self.pending.accepted_steering().is_empty() {
            let views = self.info.session.daemon.next_views();
            let Ok(views) = timeout_at(deadline, views).await else {
                if !refused {
                    // No turn has them, and none said it applied them.
                    self.pending.take_back_accepted_steering();
                }
                return Ok(!refused);
            };
            self.show_daemon_views(views, terminal).await?;
        }
        Ok(true)
    }
}

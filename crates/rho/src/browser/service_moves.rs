//! A person's input to the session's tabs, with their mouse moves merged.
//!
//! While the pointer keeps moving, the browser takes a move about once a
//! frame: `Input.dispatchMouseEvent` for a move answers after the page's
//! next frame, 16.5 ms apart at 60 Hz (chrome-headless-shell 158). A mouse
//! reports moves faster than that (125 a second and up), and a
//! connection runs its input one request at a time, so unmerged moves
//! queued: a second of moving put a click 0.8 s behind. So a move is
//! answered as soon as it is taken, and the tabs get only the newest move
//! that came while they were still taking one: one waiting move for the
//! session's tabs, as one person drives them with one pointer. Any other
//! input sends the move still waiting first, so a press lands where the
//! pointer last went and nothing else changes order. A merged move that
//! fails, its tab closed meanwhile, goes unreported: it was answered.

use super::{lock, SessionBrowser};
use crate::browser::drive::{PersonTabs, Refused};
use rho_protocol::{BrowserInput, BrowserMouseAction};
use std::sync::Mutex;

/// The session's merged moves: the one waiting, and one input at a time
/// sent to the tabs.
#[derive(Default)]
pub(super) struct Moves {
    waiting: Mutex<Waiting>,
    /// Held while an input goes to the tabs. Waiters take it in the order
    /// they came, so input waiting behind a move goes next.
    sending: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Waiting {
    /// The newest move not yet sent.
    next: Option<WaitingMove>,
    /// Whether a task is sending the waiting moves.
    draining: bool,
}

/// A move taken but not yet sent.
struct WaitingMove {
    tab: String,
    input: BrowserInput,
    /// [`SessionBrowser::takeovers`] when it came: a move that waited past
    /// the person's driving, the agent's turn since or another takeover,
    /// is dropped.
    takeover: u64,
}

impl SessionBrowser {
    /// Sends a person's `input` to tab `tab`: a move once the tabs take
    /// moves again, merged with the moves after it, and anything else
    /// after the move still waiting.
    pub(crate) async fn person_input(
        &self,
        tab: String,
        input: BrowserInput,
    ) -> Result<(), Refused> {
        let tabs = self.driven_by_person()?;
        let sent = if is_move(&input) {
            if !self.shows_tab(&tab) {
                return Err(Refused::NoTab(tab));
            }
            self.merge_move(WaitingMove {
                tab,
                input,
                takeover: self.takeovers(),
            });
            Ok(())
        } else {
            let _sending = self.moves.sending.lock().await;
            let waiting = lock(&self.moves.waiting).next.take();
            if let Some(waiting) = waiting {
                self.send_move(tabs.as_ref(), waiting).await;
            }
            tabs.input(tab, input).await
        };
        self.follow_person();
        sent
    }

    /// Makes `next` the move to send next, and starts sending moves if no
    /// task is.
    fn merge_move(&self, next: WaitingMove) {
        let mut waiting = lock(&self.moves.waiting);
        waiting.next = Some(next);
        if std::mem::replace(&mut waiting.draining, true) {
            return;
        }
        let browser = self.clone();
        tokio::spawn(async move { browser.drain_moves().await });
    }

    /// Sends the waiting moves, one per turn at the tabs, until none waits.
    async fn drain_moves(&self) {
        loop {
            let _sending = self.moves.sending.lock().await;
            let next = {
                let mut waiting = lock(&self.moves.waiting);
                let next = waiting.next.take();
                waiting.draining = next.is_some();
                next
            };
            let Some(next) = next else { return };
            if let Ok(tabs) = self.driven_by_person() {
                self.send_move(tabs.as_ref(), next).await;
            }
        }
    }

    /// Sends a merged move, unless it waited past the takeover it came in.
    /// It was answered when taken, so a failure has no one to tell.
    async fn send_move(&self, tabs: &dyn PersonTabs, waiting: WaitingMove) {
        if waiting.takeover != self.takeovers() {
            return;
        }
        if let Err(refused) = tabs.input(waiting.tab, waiting.input).await {
            tracing::debug!(?refused, "a person's mouse move did not reach the tab");
        }
    }
}

/// Whether `input` only moves the pointer. Any other input, an action a
/// newer protocol adds included, keeps its place.
fn is_move(input: &BrowserInput) -> bool {
    matches!(
        input,
        BrowserInput::Mouse {
            action: BrowserMouseAction::Moved,
            ..
        }
    )
}

#[cfg(test)]
#[path = "service_moves_tests.rs"]
mod tests;

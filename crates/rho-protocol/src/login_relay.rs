//! The channel between one login the daemon runs and the connection that
//! started it (#1662).
//!
//! The daemon keeps the [`LoginRelay`] in the login's task and hands the
//! matching [`LoginStream`] to [`crate::serve_connection`] in its
//! [`crate::Service::login`] answer. The connection forwards the stream as
//! [`crate::methods::AUTH_LOGIN_PROMPT`] and
//! [`crate::methods::AUTH_LOGIN_FINISHED`] notifications, and drops it when
//! it closes, which the relay sees as [`LoginRelay::closed`]: the login has
//! nobody left to show its prompt to.

use tokio::sync::mpsc;

use crate::methods::{LoginOutcome, LoginPrompt, ModelListRefresh};

/// Opens the relay of one login.
///
/// Unbounded, yet bounded by construction: a login sends one prompt (each
/// provider flow in `rho-providers`' `login_dispatch` shows one), a
/// runtime's agent at most one more for each code its client hands over,
/// and then its outcome, which consumes the relay.
pub fn login_relay() -> (LoginRelay, LoginStream) {
    let (events, receiver) = mpsc::unbounded_channel();
    (LoginRelay { events }, LoginStream { events: receiver })
}

/// The daemon's end of one login's relay. A message sent once the
/// connection is gone is dropped: nobody is left to tell, which
/// [`Self::closed`] reports.
#[derive(Debug)]
pub struct LoginRelay {
    events: mpsc::UnboundedSender<LoginEvent>,
}

impl LoginRelay {
    /// Sends what the user must do to the login's client.
    pub fn prompt(&self, prompt: LoginPrompt) {
        let _ = self.events.send(LoginEvent::Prompt(prompt));
    }

    /// Sends how the login ended, its last message, with no model lists:
    /// a login that saved its credential sends [`Self::succeed`] instead,
    /// which reports the lists the daemon fetched with it.
    pub fn finish(self, outcome: LoginOutcome) {
        let _ = self.events.send(LoginEvent::Finished {
            outcome,
            refreshed: Vec::new(),
        });
    }

    /// Sends that the login saved its credential, with the model lists the
    /// daemon then fetched with it: [`LoginOutcome::Succeeded`] and
    /// [`crate::AuthLoginFinishedParams::refreshed`].
    pub fn succeed(self, refreshed: Vec<ModelListRefresh>) {
        let _ = self.events.send(LoginEvent::Finished {
            outcome: LoginOutcome::Succeeded,
            refreshed,
        });
    }

    /// Resolves once the connection that started the login is gone.
    pub async fn closed(&self) {
        self.events.closed().await;
    }
}

/// The connection's end of one login's relay.
#[derive(Debug)]
pub struct LoginStream {
    events: mpsc::UnboundedReceiver<LoginEvent>,
}

/// One message a login sends its client.
#[derive(Debug)]
pub(crate) enum LoginEvent {
    Prompt(LoginPrompt),
    Finished {
        outcome: LoginOutcome,
        refreshed: Vec<ModelListRefresh>,
    },
}

impl LoginStream {
    /// The next message, or `None` once the relay is gone and every message
    /// it sent was taken.
    pub(crate) async fn next(&mut self) -> Option<LoginEvent> {
        self.events.recv().await
    }

    /// The next message already sent, without waiting; `None` when there is
    /// none yet or the relay is gone.
    pub(crate) fn try_next(&mut self) -> Option<LoginEvent> {
        self.events.try_recv().ok()
    }
}

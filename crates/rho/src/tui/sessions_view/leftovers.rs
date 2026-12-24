//! What a closed list still had to say: text no session took, and what the
//! daemon refused since. Nothing typed is lost with the list: the text
//! becomes unsent text of the session it was for ([`App::keep_leftovers`]).

use std::{
    future::Future,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use rho_protocol::SessionId;
use tokio::{sync::mpsc, task::JoinSet, time::timeout};

use super::{keys::NewSession, reads::Update, App, SessionsView};
use crate::{drafts::DraftOwner, session::Session, tui::Entry};

/// How long quitting waits for what the lists asked of the daemon: far longer
/// than a message takes, and short enough to sit through.
const REQUESTS_END_WAIT: Duration = Duration::from_secs(1);

/// Whom text was for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Recipient {
    Session(SessionId),
    /// A session that did not start, in the folder as typed.
    NewIn(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Leftover {
    /// What the daemon refused, unless the open list said so.
    why: Option<String>,
    typed: Option<(Recipient, String)>,
}

impl Leftover {
    pub(super) fn message(session: SessionId, text: String) -> Self {
        Self {
            why: None,
            typed: Some((Recipient::Session(session), text)),
        }
    }

    pub(super) fn start(new: NewSession) -> Self {
        Self {
            why: None,
            typed: Some((Recipient::NewIn(new.folder.value), new.prompt.value)),
        }
    }

    /// What is left of `update` without a list to show it.
    fn of(update: Update) -> Self {
        let (leftover, why) = match update {
            Update::NotSent { session, text, why } => (Self::message(session, text), why),
            Update::NotStarted { new, why } => (Self::start(new), why),
            Update::Refused(why) | Update::NotAnswered { ask: _, why } => (Self::default(), why),
            Update::Saved { .. }
            | Update::SavedUnreadable(_)
            | Update::PullRequests(_)
            | Update::PullRequestsUnread(_)
            | Update::Preview { .. }
            | Update::Changed
            | Update::Deleted(_) => return Self::default(),
        };
        Self {
            why: Some(why),
            ..leftover
        }
    }
}

/// Where a list puts what outlives it.
#[derive(Clone)]
pub(super) struct Outlet {
    leftovers: mpsc::UnboundedSender<Leftover>,
    requests: Arc<Mutex<JoinSet<()>>>,
}

impl Outlet {
    fn new() -> (Self, mpsc::UnboundedReceiver<Leftover>) {
        let (leftovers, arriving) = mpsc::unbounded_channel();
        let requests = Arc::default();
        let outlet = Self {
            leftovers,
            requests,
        };
        (outlet, arriving)
    }

    pub(super) fn leave(&self, leftover: Leftover) {
        let _ = self.leftovers.send(leftover);
    }

    /// Runs a request that goes on after the list closed.
    pub(super) fn spawn(&self, request: impl Future<Output = ()> + Send + 'static) {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        while requests.try_join_next().is_some() {}
        requests.spawn(request);
    }

    /// Guards text on its way to the daemon.
    pub(super) fn under_way(&self, typed: Leftover) -> UnderWay {
        UnderWay {
            typed: Some(typed),
            outlet: self.clone(),
        }
    }

    /// Gives `update` to the list, or keeps what is left of it once the list
    /// closed.
    pub(super) fn deliver(&self, update: Update, list: &mpsc::UnboundedSender<Update>) {
        if let Err(mpsc::error::SendError(update)) = list.send(update) {
            self.leave(Leftover::of(update));
        }
    }
}

/// Text on its way to the daemon, left over when its request is cut off.
pub(super) struct UnderWay {
    typed: Option<Leftover>,
    outlet: Outlet,
}

impl UnderWay {
    /// What the text is from here on, as once its session started.
    pub(super) fn becomes(&mut self, typed: Leftover) {
        self.typed = Some(typed);
    }

    /// The daemon took the text, or refused it, which its [`Update`] says.
    pub(super) fn answered(mut self) {
        self.typed = None;
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        if let Some(typed) = self.typed.take() {
            self.outlet.leave(typed);
        }
    }
}

/// The leftovers of every list this TUI closed.
pub(in crate::tui) struct Leftovers {
    outlet: Outlet,
    arriving: mpsc::UnboundedReceiver<Leftover>,
    arrived: Vec<Leftover>,
}

impl Default for Leftovers {
    fn default() -> Self {
        let (outlet, arriving) = Outlet::new();
        Self {
            outlet,
            arriving,
            arrived: Vec::new(),
        }
    }
}

impl Leftovers {
    pub(super) fn outlet(&self) -> Outlet {
        self.outlet.clone()
    }

    /// Lets the requests under way end, and cuts off those that take longer,
    /// whose text is then left over: one the daemon did take may come back,
    /// but none is lost.
    pub(in crate::tui) async fn settle(&mut self) {
        let mut requests = {
            let requests = &self.outlet.requests;
            std::mem::take(&mut *requests.lock().unwrap_or_else(PoisonError::into_inner))
        };
        let ended = async { while requests.join_next().await.is_some() {} };
        if timeout(REQUESTS_END_WAIT, ended).await.is_err() {
            requests.shutdown().await;
        }
    }

    /// Waits for the next one, which the next frame keeps. Loses nothing when
    /// dropped before.
    pub(in crate::tui) async fn arrive(&mut self) {
        // `outlet` keeps the channel open.
        self.arrived.extend(self.arriving.recv().await);
    }

    fn take(&mut self) -> Vec<Leftover> {
        while let Ok(leftover) = self.arriving.try_recv() {
            self.arrived.push(leftover);
        }
        std::mem::take(&mut self.arrived)
    }
}

impl SessionsView {
    /// Keeps `text` for the next message to `session`. Other text already
    /// kept for it is left over.
    pub(super) fn put_aside(&mut self, session: SessionId, text: String) {
        if let Some(other) = self.drafts.insert(session.clone(), text) {
            self.outlet.leave(Leftover::message(session, other));
        }
    }

    /// Keeps `new` for the next session to start, as [`Self::put_aside`].
    pub(super) fn put_new_aside(&mut self, new: NewSession) {
        if let Some(other) = self.new_draft.replace(new) {
            self.outlet.leave(Leftover::start(other));
        }
    }
}

/// However the list closes, what it holds outlives it.
impl Drop for SessionsView {
    fn drop(&mut self) {
        self.leave_dialog();
        for (session, text) in self.drafts.drain() {
            self.outlet.leave(Leftover::message(session, text));
        }
        if let Some(new) = self.new_draft.take() {
            self.outlet.leave(Leftover::start(new));
        }
        // Closed first: a request that ends from here on sees that.
        self.arrived.close();
        while let Ok(update) = self.arrived.try_recv() {
            self.outlet.leave(Leftover::of(update));
        }
    }
}

impl App {
    /// Says what the daemon refused after a list closed, and keeps the text
    /// closed lists left: in the message box when its session is the one
    /// followed, else as that session's draft.
    pub(in crate::tui) fn keep_leftovers(&mut self) {
        for Leftover { why, typed } in self.sessions_leftovers.take() {
            let typed = typed.filter(|(_, text)| !text.trim().is_empty());
            let as_draft = typed.is_some_and(|(recipient, text)| {
                let owner = self.leftover_owner(&recipient);
                self.keep_unsent(owner, &text)
            });
            match (why, as_draft) {
                // Notices, which wait for a reply that streams.
                (Some(why), true) => {
                    self.insert_entry(&Entry::Notice(format!("{why}; kept as draft")));
                }
                (Some(why), false) => self.insert_entry(&Entry::Notice(why)),
                (None, true) => self.set_status("unsent message kept as draft"),
                (None, false) => {}
            }
        }
    }

    /// Whose draft text for `recipient` becomes; `None` for the message box,
    /// also when no other would ever show it.
    fn leftover_owner(&self, recipient: &Recipient) -> Option<DraftOwner> {
        let followed = &self.info.session.daemon;
        // Such a TUI opens no other session.
        if self.info.session.no_save {
            return None;
        }
        let owner = match recipient {
            Recipient::Session(session) if followed.id() == Some(session.as_str()) => return None,
            // Deleted, or never saved: it may never be opened again.
            Recipient::Session(session)
                if matches!(Session::workspace_of(session.as_str()), Ok(None)) =>
            {
                return None
            }
            Recipient::Session(session) => DraftOwner::session(session.as_str()),
            // A folder that is not there gets no session.
            Recipient::NewIn(folder) => {
                let folder = crate::paths::canonicalize(Path::new(folder.trim())).ok()?;
                if !folder.is_dir() {
                    return None;
                }
                DraftOwner::folder(&folder)
            }
        };
        (owner != self.draft_owner()).then_some(owner)
    }
}

#[cfg(test)]
#[path = "leftovers_tests.rs"]
mod tests;

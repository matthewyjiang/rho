//! The state the pipe's threads share with callers: calls waiting for a
//! response, the event routes of live sessions, and why the connection
//! closed.

use super::events::{self, EventStream, Subscriber};
use super::{Answered, Event, Scope};
use crate::cdp::target::{AttachedToTarget, DetachedFromTarget};
use crate::cdp::{EventKind, SessionId};
use crate::CloseReason;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{mpsc, oneshot};

/// What a waiting call receives.
pub(super) enum Reply {
    /// The result as text, which the caller decodes into its type.
    Result(Box<RawValue>),
    Error {
        code: i64,
        message: String,
    },
    Closed(CloseReason),
    /// The call's session detached before the browser answered.
    Detached,
}

/// Where the answer to a call goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    ToCaller,
    /// Also to the scope's subscribers, as an [`Answered`] event, in its
    /// place among the others.
    AmongEvents,
}

/// A call waiting for its response, and the scope it was sent to.
struct Pending {
    scope: Scope,
    answer: Answer,
    reply: oneshot::Sender<Reply>,
}

/// One message from the browser, parsed.
pub(super) enum Incoming {
    Response { id: u64, reply: Reply },
    Event(Event),
}

pub(super) struct Shared {
    state: Mutex<State>,
    /// Why the connection closed, once it has, for callers waiting on it.
    ended: tokio::sync::watch::Sender<Option<CloseReason>>,
}

#[derive(Default)]
struct State {
    closed: Option<CloseReason>,
    pending: HashMap<u64, Pending>,
    /// One route per live scope: the browser, and each attached session from
    /// `Target.attachedToTarget` until `Target.detachedFromTarget`. Both
    /// arrive on the reader thread in order, so a session's events never
    /// race its route.
    routes: HashMap<Scope, Vec<Subscriber>>,
    /// Told of each target the browser pauses as it opens, and each frame.
    attached: Option<mpsc::UnboundedSender<Event>>,
    /// The process watcher that owns the browser, if rho launched it.
    watcher: Watcher,
}

/// Whether a process watcher closes the connection once the pipe ends.
#[derive(Default)]
enum Watcher {
    /// rho did not launch the browser: the pipe's end closes the connection.
    #[default]
    None,
    /// Told when the pipe ends. The watcher then closes the connection with
    /// the browser's exit, so the reason does not depend on which is seen
    /// first.
    Waiting(oneshot::Sender<()>),
    /// Told already; the watcher closes the connection.
    Told,
}

impl Shared {
    pub(super) fn new(pipe_end: Option<oneshot::Sender<()>>) -> Self {
        let mut state = State {
            watcher: pipe_end.map_or(Watcher::None, Watcher::Waiting),
            ..State::default()
        };
        state.routes.insert(Scope::Browser, Vec::new());
        Self {
            state: Mutex::new(state),
            ended: tokio::sync::watch::Sender::new(None),
        }
    }

    /// A panic while the lock is held leaves no half-updated state worth
    /// guarding against: every critical section does only map updates,
    /// non-blocking sends and clones, none of which panic short of running
    /// out of memory.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a call to `scope` before its request is written, or answers
    /// at once when the connection is closed or the session has detached.
    pub(super) fn register(
        &self,
        id: u64,
        scope: &Scope,
        answer: Answer,
    ) -> Result<oneshot::Receiver<Reply>, Reply> {
        let mut state = self.lock();
        if let Some(reason) = &state.closed {
            return Err(Reply::Closed(reason.clone()));
        }
        if !state.routes.contains_key(scope) {
            return Err(Reply::Detached);
        }
        let (reply, receiver) = oneshot::channel();
        let scope = scope.clone();
        state.pending.insert(
            id,
            Pending {
                scope,
                answer,
                reply,
            },
        );
        Ok(receiver)
    }

    /// Forgets a call whose caller stopped waiting, such as after a timeout.
    pub(super) fn forget(&self, id: u64) {
        self.lock().pending.remove(&id);
    }

    /// Subscribes to a scope's events. A scope that is not live, because the
    /// session detached or the connection closed, yields a stream that ends at
    /// once.
    pub(super) fn subscribe(&self, scope: &Scope) -> EventStream {
        let (subscriber, stream) = events::channel();
        if let Some(route) = self.lock().routes.get_mut(scope) {
            // Delivery drops subscribers whose streams are gone, but a quiet
            // browser delivers nothing, so drop them here too.
            route.retain(|subscriber| !subscriber.is_gone());
            route.push(subscriber);
        }
        stream
    }

    pub(super) fn attached_targets(&self) -> mpsc::UnboundedReceiver<Event> {
        let (attached, targets) = mpsc::unbounded_channel();
        let mut state = self.lock();
        if state.closed.is_none() {
            state.attached = Some(attached);
        }
        targets
    }

    /// How many subscribers `scope`'s route holds.
    #[cfg(test)]
    pub(super) fn subscribers(&self, scope: &Scope) -> usize {
        self.lock().routes.get(scope).map_or(0, Vec::len)
    }

    pub(super) fn closed(&self) -> Option<CloseReason> {
        self.lock().closed.clone()
    }

    /// Resolves with why the connection closed, once it has.
    pub(super) async fn wait_closed(&self) -> CloseReason {
        let mut ended = self.ended.subscribe();
        let reason = ended
            .wait_for(Option::is_some)
            .await
            // Never fails: `self` holds the sender.
            .expect("the connection holds its sender");
        reason.clone().expect("waited for a reason")
    }

    /// Fails every waiting call and ends every event stream. Only the first
    /// reason counts.
    pub(super) fn close(&self, reason: CloseReason) {
        let mut state = self.lock();
        if state.closed.is_some() {
            return;
        }
        for (_, pending) in state.pending.drain() {
            let _ = pending.reply.send(Reply::Closed(reason.clone()));
        }
        state.routes.clear();
        state.attached = None;
        state.closed = Some(reason.clone());
        drop(state);
        self.ended.send_replace(Some(reason));
    }

    /// The reader or writer thread stopped for `reason`. When the pipe
    /// ended, as it does when the browser exits, and a watcher owns the
    /// browser, the watcher closes the connection with the browser's exit.
    /// Otherwise `reason` closes it now. Either way the watcher hears of it,
    /// since a browser without a pipe is of no use.
    pub(super) fn pipe_ended(&self, reason: CloseReason) {
        let watcher = std::mem::replace(&mut self.lock().watcher, Watcher::Told);
        let pipe_ended = match &reason {
            CloseReason::PipeClosed | CloseReason::Io(_) => true,
            CloseReason::Malformed(_) | CloseReason::Exited(_) => false,
        };
        match watcher {
            Watcher::Waiting(watcher) if pipe_ended => {
                if watcher.send(()).is_err() {
                    // The watcher already stopped, after closing with the exit.
                    self.close(reason);
                }
            }
            // The other thread told the watcher, which closes the connection.
            Watcher::Told if pipe_ended => {}
            // Dropping the watcher's sender, if any, tells it too.
            Watcher::None | Watcher::Waiting(_) | Watcher::Told => self.close(reason),
        }
    }

    pub(super) fn dispatch(&self, message: Incoming) {
        let mut state = self.lock();
        // The watcher may close the connection while the reader still holds
        // frames. Those answer no one, and a session they attach must not
        // reopen a route that `close` cleared, or its subscribers would wait
        // forever.
        if state.closed.is_some() {
            return;
        }
        match message {
            Incoming::Response { id, reply } => {
                // A caller that stopped waiting dropped its receiver.
                if let Some(pending) = state.pending.remove(&id) {
                    if pending.answer == Answer::AmongEvents {
                        let event = Arc::new(Answered::event(&pending.scope));
                        if let Some(route) = state.routes.get_mut(&pending.scope) {
                            route.retain(|subscriber| subscriber.deliver(&event));
                        }
                    }
                    let _ = pending.reply.send(reply);
                }
            }
            Incoming::Event(event) => {
                track_session(&mut state, &event);
                // The browser doesn't pause a sandboxed `srcdoc` frame that
                // moves to its own process. Of the other targets that aren't
                // paused, rho attached to the tabs, and a running worker isn't
                // the tab's own.
                //
                // Read from the raw event, so that one with a field this crate
                // does not expect still reaches who lets the target go.
                if event.method == AttachedToTarget::METHOD
                    && (event.params["waitingForDebugger"] == true
                        || event.params["targetInfo"]["type"] == "iframe")
                {
                    if let Some(attached) = &state.attached {
                        let _ = attached.send(event.clone());
                    }
                }
                let scope = event.session.clone().map_or(Scope::Browser, Scope::Session);
                if let Some(route) = state.routes.get_mut(&scope) {
                    let event = Arc::new(event);
                    route.retain(|subscriber| subscriber.deliver(&event));
                }
            }
        }
    }
}

/// Opens a session's route when the browser attaches it. When the browser
/// detaches it, closes the route, which ends its subscribers' streams, and
/// fails its waiting calls, which the browser will not answer. A session
/// attached within another session, such as an iframe's, is announced on its
/// parent's session and tracked the same way.
fn track_session(state: &mut State, event: &Event) {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionParams {
        session_id: SessionId,
    }
    let session = || {
        let params = SessionParams::deserialize(&event.params).ok()?;
        Some(Scope::Session(params.session_id))
    };
    match event.method.as_str() {
        AttachedToTarget::METHOD => {
            if let Some(scope) = session() {
                state.routes.entry(scope).or_default();
            }
        }
        DetachedFromTarget::METHOD => {
            if let Some(scope) = session() {
                state.routes.remove(&scope);
                let detached: Vec<u64> = state
                    .pending
                    .iter()
                    .filter_map(|(id, pending)| (pending.scope == scope).then_some(*id))
                    .collect();
                for id in detached {
                    if let Some(pending) = state.pending.remove(&id) {
                        let _ = pending.reply.send(Reply::Detached);
                    }
                }
            }
        }
        _ => {}
    }
}

//! The state the pipe's threads share with callers: calls waiting for a
//! response, the event routes of live sessions, and why the connection
//! closed.

use super::events::{self, EventStream, Subscriber};
use super::{Answered, Event, Scope};
use crate::cdp::emulation::SetDeviceMetricsOverride;
use crate::cdp::target::{
    AttachedToTarget, DetachedFromTarget, InspectorTargetCrashed,
    InspectorTargetReloadedAfterCrash, SetAutoAttach, TargetCrashed,
};
use crate::cdp::{network, page, Command, EventKind, SessionId, TargetId};
use crate::{CloseReason, Crash};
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
    /// The process of the call's target died before it answered.
    Crashed,
}

/// The commands Chrome answers for a target whose process died: they give it a
/// new one, or set what the new one takes over (chrome-headless-shell 158).
const WITHOUT_PROCESS: [&str; 10] = [
    page::Navigate::METHOD,
    page::Reload::METHOD,
    page::StopLoading::METHOD,
    page::GetNavigationHistory::METHOD,
    page::NavigateToHistoryEntry::METHOD,
    page::HandleJavaScriptDialog::METHOD,
    page::StartScreencast::METHOD,
    page::ScreencastFrameAck::METHOD,
    SetDeviceMetricsOverride::METHOD,
    SetAutoAttach::METHOD,
];

/// Whether a call is still sent to a target whose process died. Chrome answers
/// any other only once the target has a new process, and then with an error.
fn needs_no_process(method: &str) -> bool {
    // Capture turns `Network` on again once this fails, which has to be after
    // the target got its new process.
    method == network::Enable::METHOD || WITHOUT_PROCESS.contains(&method)
}

/// Whether a call is left waiting when the process of its target dies.
fn outlives_process(method: &str) -> bool {
    // Chrome answers this one for a dead page, but not once it waits for a
    // busy one.
    needs_no_process(method) && method != SetDeviceMetricsOverride::METHOD
}

/// A target whose process died, until it shows a page again.
#[derive(Default)]
struct Dead {
    crash: Crash,
    /// Whether it has a new process, which answers calls. That shows an empty
    /// page until one loads, and none does if the load was a download.
    has_process: bool,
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
    outlives_process: bool,
    reply: oneshot::Sender<Reply>,
}

/// A live scope.
#[derive(Default)]
struct Route {
    /// What a session is attached to.
    target: Option<TargetId>,
    subscribers: Vec<Subscriber>,
}

impl Route {
    fn deliver(&mut self, event: &Arc<Event>) {
        self.subscribers
            .retain(|subscriber| subscriber.deliver(event));
    }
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
    routes: HashMap<Scope, Route>,
    /// The attached targets whose process died. By target, as a session attached
    /// later is not told.
    dead: HashMap<TargetId, Dead>,
    /// Told of each target the browser pauses as it opens, and each frame.
    attached: Option<mpsc::UnboundedSender<Event>>,
    /// The process watcher that owns the browser, if rho launched it.
    watcher: Watcher,
}

impl State {
    /// What the session `scope` is attached to.
    fn target(&self, scope: &Scope) -> Option<TargetId> {
        self.routes.get(scope)?.target.clone()
    }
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
        state.routes.insert(Scope::Browser, Route::default());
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
    /// at once when the connection is closed, the session has detached or the
    /// process that would answer `method` died.
    pub(super) fn register(
        &self,
        id: u64,
        scope: &Scope,
        method: &str,
        answer: Answer,
    ) -> Result<oneshot::Receiver<Reply>, Reply> {
        let mut state = self.lock();
        if let Some(reason) = &state.closed {
            return Err(Reply::Closed(reason.clone()));
        }
        let Some(route) = state.routes.get(scope) else {
            return Err(Reply::Detached);
        };
        let dead = route.target.as_ref().and_then(|it| state.dead.get(it));
        if dead.is_some_and(|dead| !dead.has_process) && !needs_no_process(method) {
            return Err(Reply::Crashed);
        }
        let (reply, receiver) = oneshot::channel();
        let scope = scope.clone();
        state.pending.insert(
            id,
            Pending {
                scope,
                answer,
                outlives_process: outlives_process(method),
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
            route.subscribers.retain(|subscriber| !subscriber.is_gone());
            route.subscribers.push(subscriber);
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
        let state = self.lock();
        let route = state.routes.get(scope);
        route.map_or(0, |route| route.subscribers.len())
    }

    /// How the process of `target` died, until it shows a page again.
    pub(super) fn crash(&self, target: &TargetId) -> Option<Crash> {
        self.lock().dead.get(target).map(|dead| dead.crash.clone())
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
        state.dead.clear();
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
                            route.deliver(&event);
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
                let event = Arc::new(event);
                if let Some(route) = state.routes.get_mut(&scope) {
                    route.deliver(&event);
                }
                // Last, so whoever sees a call fail finds the event queued.
                track_crash(&mut state, &event);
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
                let target = event.params["targetInfo"]["targetId"].as_str();
                state.routes.entry(scope).or_default().target = target.map(TargetId::from);
            }
        }
        DetachedFromTarget::METHOD => {
            if let Some(scope) = session() {
                let target = state.routes.remove(&scope).and_then(|route| route.target);
                fail(state, |call| call.scope == scope, || Reply::Detached);
                // No session is left to hear of its new process.
                if let Some(target) = target {
                    let is_same = |route: &Route| route.target.as_ref() == Some(&target);
                    if !state.routes.values().any(is_same) {
                        state.dead.remove(&target);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Notes that the process of a session's target died, and fails the calls it
/// leaves unanswered, or that the target has a new one, or shows a page.
fn track_crash(state: &mut State, event: &Event) {
    let scope = || event.session.clone().map(Scope::Session);
    match event.method.as_str() {
        InspectorTargetCrashed::METHOD => {
            let Some(scope) = scope() else { return };
            if let Some(target) = state.target(&scope) {
                // Each of its sessions tells of the same death.
                let dead = state.dead.entry(target).or_default();
                if dead.has_process {
                    *dead = Dead::default();
                }
            }
            let is_left = |call: &Pending| call.scope == scope && !call.outlives_process;
            fail(state, is_left, || Reply::Crashed);
        }
        TargetCrashed::METHOD => {
            let Some(Ok(told)) = event.parse::<TargetCrashed>() else {
                return;
            };
            if let Some(dead) = state.dead.get_mut(&told.target_id) {
                dead.crash.status = Some(told.status);
                dead.crash.code = told.error_code;
            }
        }
        InspectorTargetReloadedAfterCrash::METHOD => {
            let target = scope().and_then(|scope| state.target(&scope));
            if let Some(dead) = target.and_then(|target| state.dead.get_mut(&target)) {
                dead.has_process = true;
            }
        }
        // A target's own frame has its id.
        page::FrameNavigated::METHOD if !state.dead.is_empty() => {
            if let Some(target) = scope().and_then(|scope| state.target(&scope)) {
                if event.params["frame"]["id"] == target.as_str() {
                    state.dead.remove(&target);
                }
            }
        }
        _ => {}
    }
}

/// Answers the waiting calls that `are` picks.
fn fail(state: &mut State, are: impl Fn(&Pending) -> bool, reply: impl Fn() -> Reply) {
    let picked = state.pending.extract_if(|_, call| are(call));
    for (_, call) in picked {
        let _ = call.reply.send(reply());
    }
}

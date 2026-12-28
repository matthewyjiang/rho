use crate::capture::Capture;
use crate::cdp::{self, Command, EventKind, SessionId, TargetId};
use crate::{CdpError, CloseReason, Crash};
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use serde_json::{json, Value};
use shared::{Answer, Reply, Shared};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use tokio::sync::mpsc as mpsc_async;
use tokio::sync::{oneshot, OnceCell};

pub use events::{EventStream, StreamEnd, EVENT_BUFFER};

mod events;
pub(crate) mod json;
mod shared;
mod wire;

/// One CDP connection to a browser, multiplexed over its pipe.
///
/// Cloning is cheap and every clone shares the pipe. Calls may overlap: each
/// pairs with its response by id, in whatever order the browser answers.
/// When the last clone is dropped the pipe closes, and the browser exits.
#[derive(Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").finish_non_exhaustive()
    }
}

struct Inner {
    next_id: AtomicU64,
    frames: mpsc::Sender<Vec<u8>>,
    shared: Arc<Shared>,
    /// The capture of the browser's tabs, once something asked for it.
    capture: OnceCell<Capture>,
}

/// Where a call goes and whose events a subscriber gets: the browser itself,
/// or one attached session.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Scope {
    Browser,
    Session(SessionId),
}

/// A CDP event, as the browser sent it.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub method: String,
    pub params: Value,
    session: Option<SessionId>,
}

/// The answer to a [`PageSession::call_among_events`], in its place among the
/// target's events. rho makes it, not the browser.
pub(crate) struct Answered;

impl Answered {
    const METHOD: &'static str = "rho.answered";

    fn event(scope: &Scope) -> Event {
        Event {
            method: Self::METHOD.to_owned(),
            params: Value::Null,
            session: match scope {
                Scope::Browser => None,
                Scope::Session(session) => Some(session.clone()),
            },
        }
    }

    pub(crate) fn is(event: &Event) -> bool {
        event.method == Self::METHOD
    }
}

impl Event {
    /// A browser-level event, for tests that feed events to a consumer.
    #[cfg(test)]
    pub(crate) fn new(method: &str, params: Value) -> Self {
        Self {
            method: method.to_owned(),
            params,
            session: None,
        }
    }

    /// The session the event came on; `None` for the browser's own.
    pub(crate) fn session(&self) -> Option<&SessionId> {
        self.session.as_ref()
    }

    /// Decodes the event as `E`, or returns `None` when it is another event.
    pub fn parse<E: EventKind>(&self) -> Option<Result<E, CdpError>> {
        (self.method == E::METHOD).then(|| {
            E::deserialize(&self.params).map_err(|error| CdpError::Decode {
                method: E::METHOD.to_owned(),
                detail: error.to_string(),
            })
        })
    }
}

impl Connection {
    /// Starts the pipe's reader and writer threads over rho's ends of the
    /// pipe: `reader` carries what the browser writes, `writer` what it
    /// reads. When the browser closes its end, the connection closes with
    /// [`CloseReason::PipeClosed`].
    #[cfg(test)]
    pub(crate) fn spawn(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::start(reader, writer, Shared::new(/*pipe_end*/ None))
    }

    /// Like [`Connection::spawn`], for a browser a process watcher owns: when
    /// the browser closes its end, [`PipeEnd`] tells the watcher, which closes
    /// the connection with the browser's exit.
    pub(crate) fn spawn_watched(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> std::io::Result<(Self, PipeEnd)> {
        let (pipe_end, ended) = oneshot::channel();
        let connection = Self::start(reader, writer, Shared::new(Some(pipe_end)))?;
        Ok((connection, PipeEnd(ended)))
    }

    fn start(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        shared: Shared,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(shared);
        let (frames, outgoing) = mpsc::channel();
        let read_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("rho-browser-read".to_owned())
            .spawn(move || wire::read_loop(reader, read_shared))?;
        let write_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("rho-browser-write".to_owned())
            .spawn(move || wire::write_loop(writer, outgoing, write_shared))?;
        Ok(Self {
            inner: Arc::new(Inner {
                next_id: AtomicU64::new(1),
                frames,
                shared,
                capture: OnceCell::new(),
            }),
        })
    }

    /// Sends a browser-level command and decodes its result.
    pub async fn call<C: Command>(&self, command: &C) -> Result<C::Response, CdpError> {
        self.call_in(&Scope::Browser, command, Answer::ToCaller)
            .await
    }

    /// Sends a browser-level command outside the typed subset in [`cdp`].
    pub async fn call_raw(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        let result = self
            .request(&Scope::Browser, method, params, Answer::ToCaller)
            .await?;
        decode(method, &result)
    }

    /// Why the connection closed, such as the browser exiting, or `None`
    /// while it is open.
    pub fn closed(&self) -> Option<CloseReason> {
        self.inner.shared.closed()
    }

    /// Resolves with why the connection closed, once it has, such as the
    /// browser exiting.
    pub async fn wait_closed(&self) -> CloseReason {
        self.inner.shared.wait_closed().await
    }

    /// Browser-level events, such as `Target.*`, from now on. The stream ends
    /// when the connection closes, or with [`StreamEnd::Lagged`] if it falls
    /// [`EVENT_BUFFER`] events behind.
    pub fn events(&self) -> EventStream {
        self.inner.shared.subscribe(&Scope::Browser)
    }

    /// Attaches to a target in flattened mode, so its commands and events
    /// share this connection.
    pub async fn attach(&self, target_id: &TargetId) -> Result<PageSession, CdpError> {
        let attached = self
            .call(&cdp::target::AttachToTarget {
                target_id: target_id.clone(),
            })
            .await?;
        Ok(self.session(target_id, &attached.session_id))
    }

    /// The session `session_id`, which the browser attached to `target_id`.
    pub(crate) fn session(&self, target_id: &TargetId, session_id: &SessionId) -> PageSession {
        PageSession {
            connection: self.clone(),
            target_id: target_id.clone(),
            session_id: session_id.clone(),
        }
    }

    pub(crate) fn capture_cell(&self) -> &OnceCell<Capture> {
        &self.inner.capture
    }

    /// The `Target.attachedToTarget` event of each target the browser pauses
    /// from now on, and of each frame, whichever session it comes on. It never
    /// lags, as an [`EventStream`] does: a paused target whose event was lost
    /// would stay so, and hold up the page that opened it.
    pub(crate) fn attached_targets(&self) -> mpsc_async::UnboundedReceiver<Event> {
        self.inner.shared.attached_targets()
    }

    /// Has the browser say from now on how the process of a page or frame died,
    /// for [`PageSession::crash`]. On a session of its own, since the events of
    /// the other targets that come with it are of no use here.
    pub(crate) async fn tell_crashes(&self) -> Result<(), CdpError> {
        let own = self.call(&cdp::target::AttachToBrowserTarget {}).await?;
        let discover = cdp::target::SetDiscoverTargets { discover: true };
        let scope = Scope::Session(own.session_id);
        self.call_in(&scope, &discover, Answer::ToCaller)
            .await
            .map(drop)
    }

    /// A handle that can close this connection without keeping its pipe
    /// open.
    pub(crate) fn closer(&self) -> Closer {
        Closer(Arc::clone(&self.inner.shared))
    }

    async fn call_in<C: Command>(
        &self,
        scope: &Scope,
        command: &C,
        answer: Answer,
    ) -> Result<C::Response, CdpError> {
        let params = serde_json::to_value(command).map_err(|error| CdpError::Encode {
            method: C::METHOD.to_owned(),
            detail: error.to_string(),
        })?;
        let result = self.request(scope, C::METHOD, params, answer).await?;
        decode(C::METHOD, &result)
    }

    async fn request(
        &self,
        scope: &Scope,
        method: &str,
        params: Value,
        answer: Answer,
    ) -> Result<Box<RawValue>, CdpError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Scope::Session(session) = scope {
            message["sessionId"] = json!(session);
        }
        let closed = |reason| CdpError::Closed {
            method: method.to_owned(),
            reason,
        };
        let mut frame = message.to_string().into_bytes();
        frame.push(0);
        let reply = match self.inner.shared.register(id, scope, method, answer) {
            Ok(receiver) => {
                // Forgets the call if this future is dropped before the reply.
                let _forget = Forget {
                    shared: &self.inner.shared,
                    id,
                };
                // The writer only stops after closing the connection, which
                // answers this call as closed, so a failed send needs no
                // handling of its own.
                let _ = self.inner.frames.send(frame);
                receiver.await
            }
            Err(reply) => Ok(reply),
        };
        match reply {
            Ok(Reply::Result(result)) => Ok(result),
            Ok(Reply::Error { code, message }) => Err(CdpError::Protocol {
                method: method.to_owned(),
                code,
                message,
            }),
            Ok(Reply::Closed(reason)) => Err(closed(reason)),
            Ok(Reply::Detached) => Err(CdpError::Detached {
                method: method.to_owned(),
            }),
            Ok(Reply::Crashed) => Err(CdpError::Crashed {
                method: method.to_owned(),
            }),
            // Unreachable: every path that removes a waiting call replies
            // first, and this call's connection keeps the state alive.
            Err(_) => Err(closed(CloseReason::PipeClosed)),
        }
    }
}

/// Decodes the result of `method`. An answer that does not fit its type fails
/// that call alone.
fn decode<T: DeserializeOwned>(method: &str, result: &RawValue) -> Result<T, CdpError> {
    json::decode(result.get().as_bytes()).map_err(|error| CdpError::Decode {
        method: method.to_owned(),
        detail: error.to_string(),
    })
}

/// Removes a call from the waiting calls when dropped. After the reply has
/// arrived, it is already gone and this does nothing.
struct Forget<'a> {
    shared: &'a Shared,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.shared.forget(self.id);
    }
}

/// Resolves when the browser closes its end of the pipe, or when the pipe
/// fails.
pub(crate) struct PipeEnd(pub(crate) oneshot::Receiver<()>);

/// Closes a connection. Unlike a [`Connection`], it does not keep the pipe
/// open, so the process watcher can hold one.
pub(crate) struct Closer(Arc<Shared>);

impl Closer {
    /// Fails every waiting and later call with `reason`.
    pub(crate) fn close(&self, reason: CloseReason) {
        self.0.close(reason);
    }
}

/// An attached target, such as a tab: calls go to it and events come from it.
#[derive(Clone, Debug)]
pub struct PageSession {
    connection: Connection,
    target_id: TargetId,
    session_id: SessionId,
}

impl PageSession {
    pub fn target_id(&self) -> &TargetId {
        &self.target_id
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// How the process of the page the target showed died, until the target
    /// shows another, or the same one loaded again. A session needs `Page` on
    /// to hear of that. Calls that need the process fail at once with
    /// [`CdpError::Crashed`] until a load gives the target a new one. The status
    /// and the code are known only while the browser is
    /// [captured](crate::capture::Capture).
    pub fn crash(&self) -> Option<Crash> {
        self.connection.inner.shared.crash(&self.target_id)
    }

    /// Sends a command to this target and decodes its result.
    pub async fn call<C: Command>(&self, command: &C) -> Result<C::Response, CdpError> {
        self.connection
            .call_in(
                &Scope::Session(self.session_id.clone()),
                command,
                Answer::ToCaller,
            )
            .await
    }

    /// As [`PageSession::call`]; this target's events also get an
    /// [`Answered`] when the answer comes, so that a subscriber knows which
    /// of them came before it.
    pub(crate) async fn call_among_events<C: Command>(
        &self,
        command: &C,
    ) -> Result<C::Response, CdpError> {
        self.connection
            .call_in(
                &Scope::Session(self.session_id.clone()),
                command,
                Answer::AmongEvents,
            )
            .await
    }

    /// Sends a command to this target outside the typed subset in [`cdp`].
    pub async fn call_raw(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        let result = self
            .connection
            .request(
                &Scope::Session(self.session_id.clone()),
                method,
                params,
                Answer::ToCaller,
            )
            .await?;
        decode(method, &result)
    }

    /// This target's events from now on, with the same lag rule as
    /// [`Connection::events`]. The stream ends when the browser detaches the
    /// session, for example because the tab closed, or when the connection
    /// closes. Subscribe before sending the command whose events you wait
    /// for.
    pub fn events(&self) -> EventStream {
        self.connection
            .inner
            .shared
            .subscribe(&Scope::Session(self.session_id.clone()))
    }
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;

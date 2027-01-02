//! Frontend side of a connection: handshake, overlapping typed requests, and
//! the daemon's notifications.

use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
};

use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot},
};

use crate::compression_switch::Switch;
use crate::methods::*;
use crate::{
    jsonrpc, BuildId, ErrorCode, FrameError, Message, MessageReader, MessageWriter, ParseError,
    Request, RequestId, Response, RpcError, VersionMismatch, VersionMismatch, PROTOCOL_VERSION,
};

pub use crate::client_refused::RefusedClient;

#[cfg(not(target_family = "wasm"))]
#[path = "client_upload.rs"]
pub(crate) mod upload;

/// A handshaken connection to the daemon.
///
/// Requests may overlap: [`Client::request`] takes `&self`, and each call
/// gets its own response, paired by id. Notifications arrive on the
/// [`Notifications`] that [`Client::handshake`] returns.
///
/// Dropping the client ends the connection: the daemon answers the requests
/// it has read, then closes, and [`Notifications::recv`] returns `None`.
pub struct Client {
    shared: Arc<Shared>,
    writes: mpsc::UnboundedSender<Write>,
    next_id: AtomicI64,
    /// What the daemon's hello answer named it does.
    features: BTreeSet<DaemonFeature>,
    /// The daemon's machine, as the hello's answer carried it.
    host_info: Option<HostInfo>,
    /// Which daemon answered the hello, as its answer named it.
    identity: Option<DaemonIdentity>,
}

/// The daemon's notifications on one connection, in the order it sent them.
///
/// Unbounded, so the reader never waits on the caller: undrained
/// notifications cost this client's own memory. Drain them, or drop this to
/// discard them.
pub struct Notifications {
    receiver: mpsc::UnboundedReceiver<DaemonNotification>,
}

/// One notification from the daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DaemonNotification {
    SessionEvent(SessionEventParams),
    SessionDetached(SessionDetachedParams),
    LoginPrompt(AuthLoginPromptParams),
    LoginFinished(AuthLoginFinishedParams),
    ConfigChanged(ConfigChangedParams),
    /// `rho/model/changed`: the whole list, for a connection that listed
    /// the models.
    ModelsChanged(ModelList),
    /// `rho/job/changed`: what changed in the jobs, for a connection that
    /// follows the job list ([`crate::JobListParams::following`]); apply it with
    /// [`crate::JobListResponse::apply`].
    JobChanged(JobChangedParams),
    /// The detailed session list changed: its linked sessions, or a mark or
    /// title in it, or a session of it is deleted.
    RemoteSessionsChanged(RemoteSessionsChangedParams),
    /// `rho/triggers/changed`: every trigger, for a connection that listed
    /// them.
    TriggersChanged(TriggerList),
    /// `rho/bot/changed`: the machine's bot, for a connection that read it.
    BotChanged(BotState),
    /// `rho/daemon/stopping`: the daemon closes the connection next, and
    /// what it does then. Only responses may follow it.
    DaemonStopping(DaemonStoppingParams),
    /// `rho/browser/frame`: a frame of a browser watch this connection
    /// started ([`crate::methods::BROWSER_WATCH`]); ack it once drawn.
    BrowserFrame(BrowserFrameParams),
    /// `rho/browser/cursor`: the cursor over a browser watch this
    /// connection started changed, while a person drives.
    BrowserCursor(BrowserCursorParams),
    /// `rho/shared/changed`: this machine's shared setup changed, for a
    /// connection that read it ([`crate::methods::SHARED_GET`]); read it
    /// again.
    SharedChanged(SharedChangedParams),
    /// A notification a newer daemon sends that this crate does not know.
    Unknown {
        method: String,
    },
}

/// Why a request or handshake failed.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Writing the request failed.
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("rho daemon closed the connection")]
    Closed,
    /// The daemon sent a line this client cannot read, so the client closed
    /// the connection.
    #[error("rho daemon sent an invalid message: {0}")]
    InvalidMessage(#[from] ParseError),
    /// The daemon and this client speak incompatible protocol versions. The
    /// message says which side to change and, when that is the daemon, what
    /// restarting it would cost.
    #[error("{0}")]
    VersionMismatch(VersionMismatch),
    /// The daemon answered `rho/hello` in a form this client cannot read,
    /// so it is another build, one whose handshake differs. It cannot take
    /// a request from this client, and is stopped as an incompatible one is.
    #[error(
        "rho daemon is another build, whose answer to rho/hello this client cannot read ({0}); \
         restart this client if it is the older one, or run `rho daemon restart` to replace \
         the daemon, which interrupts its work in progress"
    )]
    UnreadableHello(serde_json::Error),
    /// The daemon answered with an error. A `null`-id error (the daemon
    /// could not read a line) fails every pending request this way.
    #[error("rho daemon rejected {method}: {error}")]
    Rpc {
        method: &'static str,
        error: RpcError,
    },
    #[error("could not encode {method} params: {source}")]
    EncodeParams {
        method: &'static str,
        source: serde_json::Error,
    },
    #[error("rho daemon sent a malformed {method} result: {source}")]
    DecodeResult {
        method: &'static str,
        source: serde_json::Error,
    },
}

impl ClientError {
    /// The protocol error code the daemon answered with, if it rejected the
    /// request with one this crate knows.
    pub fn error_code(&self) -> Option<ErrorCode> {
        match self {
            Self::Rpc { error, .. } => error.error_code(),
            _ => None,
        }
    }

    /// How the turn ended, when the daemon refused a prompt with
    /// [`ErrorCode::TurnEnded`] because its turn ended before it began.
    pub fn turn_ended(&self) -> Option<crate::TurnOutcome> {
        match self {
            Self::Rpc { error, .. } if error.error_code() == Some(ErrorCode::TurnEnded) => {
                serde_json::from_value(error.data.clone()?).ok()
            }
            _ => None,
        }
    }
}

/// How a hello ended.
enum Hello {
    Accepted(Client, Notifications, HelloResponse),
    /// The daemon refused this client's version, on a connection that may
    /// still serve something ([`VersionMismatch::connection`]).
    Refused(Client, VersionMismatch),
    Failed(ClientError),
}

/// What [`Client::handshake_or_refused`] connected to.
#[non_exhaustive]
pub enum Handshaken {
    /// The daemon accepted the hello, as [`Client::handshake`] returns it.
    Accepted(Client, Notifications, HelloResponse),
    /// The daemon refused this client's version, but its connection still
    /// serves updating or restarting it, as the refusal's
    /// [`VersionMismatch::connection`] says.
    Refused(RefusedClient, VersionMismatch),
}

/// A message for the connection's writer, and where to report its write.
type Write = (Message, oneshot::Sender<Result<(), FrameError>>);

impl Client {
    /// Sends `rho/hello` as `hello` and returns the connection once the
    /// daemon accepts this client's protocol, with its notifications. The
    /// connection keeps the role and capabilities `hello` declares. The
    /// hello names this crate's [`BuildId`], so the answer's
    /// [`HelloResponse::skew`] says whether the daemon is another build.
    ///
    /// A daemon whose answer this client cannot read yields
    /// [`ClientError::UnreadableHello`].
    /// An incompatible daemon yields [`ClientError::VersionMismatch`], whether
    /// the daemon rejects the hello or reports an incompatible version.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, because the connection's reader and writer
    /// run in a spawned task.
    pub async fn handshake<S>(
        stream: S,
        hello: ClientHello,
    ) -> Result<(Self, Notifications, HelloResponse), ClientError>
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (handshake, io) = Self::handshake_with_io(stream, hello);
        tokio::spawn(io);
        handshake.await
    }

    /// [`Client::handshake`], keeping a connection the daemon refused for
    /// this client's version when it still serves updating or restarting
    /// the daemon ([`crate::RefusedConnection`]): a daemon of another
    /// version answers so a person's frontend declaring
    /// [`ClientCapability::Answer`]. Any other refusal is the error
    /// [`Client::handshake`] gives.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime, as [`Client::handshake`].
    pub async fn handshake_or_refused<S>(
        stream: S,
        hello: ClientHello,
    ) -> Result<Handshaken, ClientError>
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (this, receiver, io) = Self::open(stream, hello.compression.clone());
        tokio::spawn(io);
        match this.hello(hello, receiver).await {
            Hello::Accepted(client, notifications, response) => {
                Ok(Handshaken::Accepted(client, notifications, response))
            }
            Hello::Refused(client, refusal) if refusal.connection.is_some() => {
                Ok(Handshaken::Refused(RefusedClient::new(client), refusal))
            }
            Hello::Refused(_, refusal) => Err(ClientError::VersionMismatch(refusal)),
            Hello::Failed(error) => Err(error),
        }
    }

    /// [`Client::handshake`] for any executor, such as a browser's, which
    /// has no Tokio runtime to spawn on: returns the handshake and the
    /// connection's I/O, its reader and writer, as a future the caller must
    /// run beside it. The handshake, and every request after it, waits on
    /// that future; it ends once the connection has closed and the client is
    /// dropped. Dropping it closes the connection: every pending request,
    /// and every later one, fails with [`ClientError::Closed`].
    pub fn handshake_with_io<S>(
        stream: S,
        hello: ClientHello,
    ) -> (
        impl Future<Output = Result<(Self, Notifications, HelloResponse), ClientError>>,
        impl Future<Output = ()>,
    )
    where
        S: AsyncRead + AsyncWrite + 'static,
    {
        let (this, receiver, io) = Self::open(stream, hello.compression.clone());
        let handshake = async move {
            match this.hello(hello, receiver).await {
                Hello::Accepted(client, notifications, response) => {
                    Ok((client, notifications, response))
                }
                Hello::Refused(_, refusal) => Err(ClientError::VersionMismatch(refusal)),
                Hello::Failed(error) => Err(error),
            }
        };
        (handshake, io)
    }

    /// A client on `stream`, before its hello, the receiver of its
    /// notifications, and its I/O, which must run for it to send and read,
    /// reading the daemon's messages in whichever codec of `offer` its
    /// hello answer names.
    fn open<S>(
        stream: S,
        offer: Vec<Compression>,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<DaemonNotification>,
        impl Future<Output = ()>,
    )
    where
        S: AsyncRead + AsyncWrite + 'static,
    {
        let (reader, writer) = tokio::io::split(stream);
        let shared = Arc::new(Shared {
            pending: Mutex::new(Pending::Open(HashMap::new())),
        });
        let (writes, write_queue) = mpsc::unbounded_channel();
        let (notify, receiver) = mpsc::unbounded_channel();
        let reads = read_messages(
            MessageReader::new(reader),
            Arc::clone(&shared),
            notify,
            offer,
        );
        let io = async move {
            tokio::join!(
                reads,
                write_messages(MessageWriter::new(writer), write_queue)
            );
        };
        let this = Self {
            shared,
            writes,
            next_id: AtomicI64::new(1),
            features: BTreeSet::new(),
            identity: None,
        };
        (this, receiver, io)
    }

    /// Sends `rho/hello` on this connection, whose I/O already runs, and
    /// checks the daemon's answer.
    async fn hello(
        mut self,
        hello: ClientHello,
        receiver: mpsc::UnboundedReceiver<DaemonNotification>,
    ) -> Hello {
        let hello = match self.request::<methods::Hello>(&hello.into()).await {
            // The reader switched to the codec it names, if any.
            Ok(hello) => {
                self.features = hello.features.clone();
                self.identity = hello.identity.clone();
                hello
            }
            Err(ClientError::Rpc { method, error })
                if error.error_code() == Some(ErrorCode::VersionMismatch) =>
            {
                let refusal = error
                    .data
                    .clone()
                    .and_then(|data| serde_json::from_value::<VersionMismatch>(data).ok());
                return match refusal {
                    Some(refusal) => Hello::Refused(self, refusal),
                    None => Hello::Failed(ClientError::Rpc { method, error }),
                };
            }
            Err(ClientError::DecodeResult { method: _, source }) => {
                return Hello::Failed(ClientError::UnreadableHello(source))
            }
            Err(error) => return Hello::Failed(error),
        };
        if let Some(mismatch) = VersionMismatch::between(hello.protocol, PROTOCOL_VERSION) {
            return Hello::Failed(ClientError::VersionMismatch(mismatch));
        }
        let notifications = Notifications { receiver };
        Hello::Accepted(self, notifications, hello)
    }

    /// What the daemon said it does in its hello answer, which a daemon of
    /// an earlier release may not: none from a daemon that predates
    /// [`HelloResponse::features`].
    pub fn daemon_features(&self) -> &BTreeSet<DaemonFeature> {
        &self.features
    }

    /// Which daemon the client reached, as its hello answer named it
    /// ([`HelloResponse::identity`]): none from a daemon that predates it.
    pub fn daemon_identity(&self) -> Option<&DaemonIdentity> {
        self.identity.as_ref()
    }

    /// Sends one request and waits for its response. Requests may overlap;
    /// the daemon runs them concurrently, so send one that depends on
    /// another only after that one's response arrives.
    ///
    /// The first poll of the returned future queues the request for writing
    /// before it waits on anything, so requests go out in the order their
    /// futures were first polled. The answers may come back in any order.
    /// A future dropped before its first poll sends nothing; one dropped
    /// after it still sends its request, whole. A caller that needs its
    /// requests to go out in order polls each once as it makes it, then
    /// awaits the answers however it likes: [`crate::BROWSER_INPUT`] relies
    /// on this, since the daemon runs a connection's input in the order it
    /// arrived.
    pub async fn request<M: Method>(&self, params: &M::Params) -> Result<M::Result, ClientError> {
        let result = self.request_observed::<M>(params, None).await?;
        serde_json::from_value(result).map_err(|source| ClientError::DecodeResult {
            method: M::NAME,
            source,
        })
    }

    async fn request_observed<M: Method>(
        &self,
        params: &M::Params,
        observe: Option<ObserveResult>,
    ) -> Result<Value, ClientError> {
        let method = M::NAME;
        if let Some(feature) =
            M::required_feature(params).filter(|feature| !self.daemon_features().contains(feature))
        {
            return Err(ClientError::Rpc {
                method,
                error: RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("this daemon lacks {feature:?}; upgrade or restart it"),
                ),
            });
        }
        let params = serde_json::to_value(params)
            .map_err(|source| ClientError::EncodeParams { method, source })?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, response) = oneshot::channel();
        self.shared.register(
            id,
            Waiter {
                method,
                reply: Some(reply),
                observe,
            },
        )?;
        let request = Message::Request(Request {
            id: RequestId::Number(id),
            method: method.to_owned(),
            params: Some(params),
        });
        let (ack, written) = oneshot::channel();
        // The connection's writer finishes a write even if this call is dropped, so
        // a cancelled request never leaves half a line behind.
        let written = match self.writes.send((request, ack)) {
            Ok(()) => written.await.ok(),
            Err(_) => None,
        };
        match written {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                self.shared.forget(id);
                return Err(error.into());
            }
            // The writer stopped after an earlier write broke the stream.
            None => {
                self.shared.forget(id);
                return Err(ClientError::Closed);
            }
        }
        response.await.unwrap_or(Err(ClientError::Closed))
    }
}

impl Notifications {
    /// The next notification, or `None` once the connection has closed and
    /// every notification it delivered was taken.
    pub async fn recv(&mut self) -> Option<DaemonNotification> {
        self.receiver.recv().await
    }
}

/// The requests awaiting responses, shared by callers and the connection's
/// reader.
struct Shared {
    pending: Mutex<Pending>,
}

enum Pending {
    Open(HashMap<i64, Waiter>),
    /// The reader stopped. `None`: the daemon closed the connection. `Some`:
    /// it sent a line this client cannot read.
    Closed(Option<ParseError>),
}

// Observe a success even if the caller left before the response arrived.
type ObserveResult = Box<dyn FnOnce(&Value) + Send + Sync>;

/// One request awaiting its response.
struct Waiter {
    observe: Option<ObserveResult>,
    method: &'static str,
    reply: Option<oneshot::Sender<Result<Value, ClientError>>>,
}

impl Waiter {
    fn answer(self, outcome: Result<Value, RpcError>) {
        let method = self.method;
        if let (Some(observe), Ok(value)) = (self.observe, &outcome) {
            observe(value);
        }
        if let Some(reply) = self.reply {
            let _ = reply.send(outcome.map_err(|error| ClientError::Rpc { method, error }));
        }
    }

    fn fail(self, reason: &Option<ParseError>) {
        if let Some(reply) = self.reply {
            let _ = reply.send(Err(closed_error(reason)));
        }
    }
}

fn closed_error(reason: &Option<ParseError>) -> ClientError {
    match reason {
        None => ClientError::Closed,
        Some(error) => ClientError::InvalidMessage(error.clone()),
    }
}

impl Shared {
    fn register(&self, id: i64, waiter: Waiter) -> Result<(), ClientError> {
        match &mut *self.lock() {
            Pending::Open(waiters) => {
                waiters.insert(id, waiter);
                Ok(())
            }
            Pending::Closed(reason) => Err(closed_error(reason)),
        }
    }

    fn forget(&self, id: i64) {
        if let Pending::Open(waiters) = &mut *self.lock() {
            waiters.remove(&id);
        }
    }

    /// Answers request `id`; a response to no pending request is dropped.
    fn resolve(&self, id: i64, outcome: Result<Value, RpcError>) {
        let waiter = match &mut *self.lock() {
            Pending::Open(waiters) => waiters.remove(&id),
            Pending::Closed(_) => None,
        };
        if let Some(waiter) = waiter {
            waiter.answer(outcome);
        }
    }

    /// Fails every pending request with `error`: the daemon could not read
    /// a line, and cannot say whose.
    fn fail_all(&self, error: &RpcError) {
        let mut replies = Vec::new();
        if let Pending::Open(waiters) = &mut *self.lock() {
            waiters.retain(|_, waiter| {
                if let Some(reply) = waiter.reply.take() {
                    replies.push((waiter.method, reply));
                }
                // The stream stays open; a late correlated answer may need cleanup.
                waiter.observe.is_some()
            });
        }
        for (method, reply) in replies {
            let _ = reply.send(Err(ClientError::Rpc {
                method,
                error: error.clone(),
            }));
        }
    }

    /// Fails every pending request, and every later one, with `reason`.
    /// Closing again keeps the first reason.
    fn close(&self, reason: Option<ParseError>) {
        let waiters = {
            let mut pending = self.lock();
            match &mut *pending {
                Pending::Open(waiters) => {
                    let waiters = std::mem::take(waiters);
                    *pending = Pending::Closed(reason.clone());
                    waiters
                }
                Pending::Closed(_) => return,
            }
        };
        for waiter in waiters.into_values() {
            waiter.fail(&reason);
        }
    }

    /// Nothing panics while holding the lock, so a poisoned one is still
    /// consistent.
    fn lock(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Closes the connection's requests when the reader stops, also when its
/// caller drops the I/O ([`Client::handshake_with_io`]) before the daemon
/// closes: requests already sent then fail rather than wait forever.
struct CloseOnDrop(Arc<Shared>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close(None);
    }
}

/// Routes responses to their requests and notifications to `notify` until
/// the daemon closes the connection or sends a line this client cannot
/// read, then fails every pending request.
async fn read_messages<R: AsyncRead + Unpin>(
    mut reader: MessageReader<R>,
    shared: Arc<Shared>,
    notify: mpsc::UnboundedSender<DaemonNotification>,
    offer: Vec<Compression>,
) {
    let closing = CloseOnDrop(shared);
    let shared = &closing.0;
    // The first line answers the hello, which names how what follows is
    // compressed.
    let mut hello = Some(offer);
    let reason = loop {
        let line = match reader.read_line().await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => break None,
        };
        let message = Message::parse(&line);
        if let Some(offer) = hello.take() {
            if let Err(error) = follow_compression(&mut reader, &message, &offer) {
                break Some(error);
            }
        }
        match message {
            Ok(Message::Response(Response {
                id: Some(RequestId::Number(id)),
                outcome,
            })) => shared.resolve(id, outcome),
            Ok(Message::Response(Response {
                id: None,
                outcome: Err(error),
            })) => shared.fail_all(&error),
            // The daemon sends no requests, and this client numbers its own,
            // so neither a request nor any other response is for it.
            Ok(Message::Response(_) | Message::Request(_)) => {}
            Ok(Message::Notification(notification)) => match decode(notification) {
                // The caller may have dropped its notifications.
                Ok(notification) => {
                    let _ = notify.send(notification);
                }
                Err(error) => break Some(error),
            },
            Err(error) => break Some(error),
        }
    };
    shared.close(reason);
}

/// Reads what follows `answer`, the hello's, decompressed when it names a
/// codec: one of `offer`, or the connection cannot be read past it.
fn follow_compression<R: AsyncRead + Unpin>(
    reader: &mut MessageReader<R>,
    answer: &Result<Message, ParseError>,
    offer: &[Compression],
) -> Result<(), ParseError> {
    let Ok(Message::Response(Response {
        outcome: Ok(result),
        ..
    })) = answer
    else {
        return Ok(());
    };
    let Some(codec) = result.get("compression") else {
        return Ok(());
    };
    let unreadable = |reason| ParseError::Invalid { id: None, reason };
    match Compression::deserialize(codec) {
        Ok(Compression::Zstd) if offer.contains(&Compression::Zstd) => reader
            .decompress()
            .map_err(|_| unreadable("this client could not start its zstd decoder")),
        _ => Err(unreadable(
            "the daemon compresses with a codec this client did not offer",
        )),
    }
}

/// Decodes a notification this crate knows; a known one with params that
/// do not match is a daemon bug, which closes the connection.
fn decode(notification: jsonrpc::Notification) -> Result<DaemonNotification, ParseError> {
    let jsonrpc::Notification { method, params } = notification;
    if method == SESSION_EVENT {
        decode_params::<SessionEventNotification>(params).map(DaemonNotification::SessionEvent)
    } else if method == SESSION_DETACHED {
        decode_params::<SessionDetachedNotification>(params)
            .map(DaemonNotification::SessionDetached)
    } else if method == AUTH_LOGIN_PROMPT {
        decode_params::<AuthLoginPromptNotification>(params).map(DaemonNotification::LoginPrompt)
    } else if method == AUTH_LOGIN_FINISHED {
        decode_params::<AuthLoginFinishedNotification>(params)
            .map(DaemonNotification::LoginFinished)
    } else if method == CONFIG_CHANGED {
        decode_params::<ConfigChangedNotification>(params).map(DaemonNotification::ConfigChanged)
    } else if method == MODEL_CHANGED {
        decode_params::<ModelChangedNotification>(params).map(DaemonNotification::ModelsChanged)
    } else if method == JOB_CHANGED {
        decode_params::<JobChangedNotification>(params).map(DaemonNotification::JobChanged)
    } else if method == REMOTE_SESSIONS_CHANGED {
        decode_params::<RemoteSessionsChangedNotification>(params)
            .map(DaemonNotification::RemoteSessionsChanged)
    } else if method == TRIGGERS_CHANGED {
        decode_params::<TriggersChangedNotification>(params)
            .map(DaemonNotification::TriggersChanged)
    } else if method == BOT_CHANGED {
        decode_params::<BotChangedNotification>(params).map(DaemonNotification::BotChanged)
    } else if method == DAEMON_STOPPING {
        decode_params::<DaemonStoppingNotification>(params).map(DaemonNotification::DaemonStopping)
    } else if method == BROWSER_FRAME {
        decode_params::<BrowserFrameNotification>(params).map(DaemonNotification::BrowserFrame)
    } else if method == BROWSER_CURSOR {
        decode_params::<BrowserCursorNotification>(params).map(DaemonNotification::BrowserCursor)
    } else if method == SHARED_CHANGED {
        decode_params::<SharedChangedNotification>(params).map(DaemonNotification::SharedChanged)
    } else {
        Ok(DaemonNotification::Unknown { method })
    }
}

fn decode_params<N: Notification>(params: Option<Value>) -> Result<N::Params, ParseError> {
    decode_value(params)
}

fn decode_value<T: DeserializeOwned>(params: Option<Value>) -> Result<T, ParseError> {
    serde_json::from_value(params.unwrap_or(Value::Null)).map_err(|_| ParseError::Invalid {
        id: None,
        reason: "notification params do not match the method",
    })
}

/// Writes requests in order, reporting each write, until the client is gone
/// or a write breaks the stream. Then it ends the stream, so the daemon
/// answers what it has read and closes the connection.
async fn write_messages<W: AsyncWrite + Unpin>(
    mut writer: MessageWriter<W>,
    mut writes: mpsc::UnboundedReceiver<Write>,
) {
    while let Some((message, ack)) = writes.recv().await {
        let written = writer.write(&message).await;
        // An I/O error may leave half a line behind; an oversized message
        // was refused before any of it was written.
        let broken = matches!(written, Err(FrameError::Io(_)));
        // The caller may have stopped waiting; the write happened anyway.
        let _ = ack.send(written);
        if broken {
            return;
        }
    }
    let _ = writer.shutdown().await;
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;

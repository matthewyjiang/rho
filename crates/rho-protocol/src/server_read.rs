//! The connection's request reader: reads each line, answers the hello,
//! and routes every later request to its own task, until the peer stops
//! sending, the daemon shuts down, or the framing breaks. Calls that drive
//! a browser for a person run instead in one ordered lane per connection
//! ([`Schedule::Lane`]), one after another in the order they came,
//! calls that take a session in turn are lined up as they are read
//! ([`crate::SessionOrder`]), and a shell's input and resizes are answered
//! by the reader itself ([`Schedule::InPlace`]), in the order they came.

use std::{future::Future, pin::Pin, sync::Arc};

use tokio::{io::AsyncRead, sync::mpsc, task::JoinSet};

use crate::{
    forward::Forwarders,
    host_streams::HostStreams,
    jsonrpc::CompressionContext,
    methods::{
        ClientInfo, HelloQueried, HostInfoParams, SessionDetach, SessionDetachParams,
        SessionDetachResponse,
    },
    server::Service,
    server_backlog::Full,
    server_calls::ServiceCall,
    server_codec::encode_result,
    server_compression::{response_context, CompressionHooks},
    server_device::DeviceService as _,
    server_effect::Effect,
    server_host::{Caller, HostService},
    server_in_flight::Calls,
    server_outbox::{Outbox, Outgoing, Reply, Responder},
    server_route::{Connection, Route},
    server_session_order::SessionOrder,
    server_streams, ConnectionId, DaemonInfo, ErrorCode, FrameError, Message, MessageReader,
    ParseError, Request, Response, RpcError, SessionId,
};

/// How a connection runs a call it read ([`ServiceCall::schedule`]).
pub(crate) enum Schedule {
    /// In the connection's ordered lane, once the lane's earlier calls
    /// answered.
    Lane,
    /// In a task of its own, lined up on the session it takes in turn as
    /// it is read.
    InTurn(SessionId),
    /// At once, in a task of its own.
    OwnTask,
    /// By the connection's reader itself, before it reads the next request:
    /// a call that must keep its place among the calls read after it, and
    /// never waits ([`crate::ShellService`]).
    InPlace,
}

/// Why a connection stopped reading, when the framing did not break.
pub(crate) enum Stopped {
    /// The peer stopped sending, or the writer is gone.
    Left,
    /// `shutdown` resolved; `accepted` says whether the connection's hello
    /// was, so that the client is told how the daemon ends.
    Shutdown { accepted: bool },
}

/// Reads requests and routes each one until the peer stops sending,
/// `shutdown` resolves, the writer is gone, or the framing breaks.
pub(crate) async fn read_requests<R, Svc>(
    mut reader: MessageReader<R>,
    info: &DaemonInfo,
    service: Arc<Svc>,
    outbox: &Outbox,
    shutdown: impl Future<Output = ()>,
    Calls { tasks, in_flight }: &mut Calls,
    forwarders: &Arc<Forwarders>,
) -> Result<Stopped, FrameError>
where
    R: AsyncRead + Unpin,
    Svc: Service + 'static,
{
    let mut shutdown = std::pin::pin!(shutdown);
    let this = ConnectionId::next();
    // Tells the service its client left, however this stops reading, once
    // the ordered lane, which holds it too, has answered its calls.
    let mut accepted: Option<Arc<Accepted<Svc>>> = None;
    let mut lane = Lane::default();
    let uploads = crate::server_upload::Uploads::default();
    let mut exports = crate::server_export::Exports::default();
    // A pull and its concurrent close. Even refusals retain a credit until written.
    let credits = Arc::new(tokio::sync::Semaphore::new(2));
    // The connection's host streams close once it stops reading, however
    // that happens, so none outlives it.
    let streams = LeaveOnDrop(HostStreams::default());
    let mut connection = Connection::new(this, streams.0.clone());
    let mut pauses = Pauses::default();
    loop {
        // `read_line` is not cancel-safe, so only branches that end the
        // connection may race it.
        let line = tokio::select! {
            biased;
            () = &mut shutdown => {
                return Ok(Stopped::Shutdown {
                    accepted: accepted.is_some(),
                });
            }
            // The writer stops early only when a write failed.
            () = outbox.closed() => return Ok(Stopped::Left),
            line = reader.read_line() => line,
        };
        let line = match line {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(Stopped::Left),
            Err(error @ FrameError::LineTooLong { .. }) => {
                // Best effort: tell the peer why the connection is closing.
                let _ = outbox.respond(
                    Reply {
                        id: None,
                        outcome: Err(RpcError::new(ErrorCode::InvalidRequest, error.to_string())),
                    },
                    CompressionContext::Shared,
                );
                return Err(error);
            }
            Err(error @ (FrameError::Io(_) | FrameError::Stalled { .. })) => return Err(error),
        };
        // Once it has the line, so that a client which leaves with no more
        // than the limit hanging is still noticed. One that had sent another
        // request is noticed once there is room, or a write fails.
        if let Some(full) = outbox.backlog.full() {
            pauses.log(full, this);
            tokio::select! {
                biased;
                () = &mut shutdown => {
                    return Ok(Stopped::Shutdown {
                        accepted: accepted.is_some(),
                    });
                }
                () = outbox.closed() => return Ok(Stopped::Left),
                () = outbox.backlog.room() => {}
            }
        }
        let (response, context) = match Message::parse(&line) {
            Ok(Message::Request(Request { id, method, params })) => {
                let context = response_context(&method, params.as_ref());
                match connection.route(&method, params, info, &*service) {
                    Ok(Route::Hello {
                        mut answer,
                        host_reader,
                        client,
                        compression,
                        bridged,
                    }) => {
                        // Waits as long as `rho/host/info` would, which the
                        // client would otherwise ask next.
                        let mut stopping = false;
                        if let Some(caller) = host_reader {
                            let read = service
                                .host()
                                .host_info(caller.clone(), HostInfoParams::default());
                            tokio::select! {
                                biased;
                                // Answered without it, so the client hears
                                // how the daemon ends.
                                () = &mut shutdown => stopping = true,
                                () = outbox.closed() => return Ok(Stopped::Left),
                                // A failure leaves it out; `rho/host/info`
                                // says why.
                                read = read => answer.host_info = caller.settle(read).ok(),
                            }
                        }
                        service.hello(&client);
                        pauses.client = Some(client.clone());
                        if let Some(caller) = &bridged {
                            service.host().devices().bridged(caller);
                        }
                        let compressing = compression.unwrap_or_else(|declined| {
                            service.compression().declined(&client, &declined);
                            None
                        });
                        // A connection's hello is accepted once.
                        let _ = accepted.insert(Arc::new(Accepted(Arc::clone(&service), this)));
                        let outcome = encode_result::<HelloQueried>(&answer);
                        // An answer that could not be sent switches nothing.
                        let compressing = compressing.filter(|_| outcome.is_ok());
                        let answer = Reply {
                            id: Some(id),
                            outcome,
                        };
                        let _ = outbox.send(Outgoing::Hello {
                            answer,
                            compressing,
                        });
                        if stopping {
                            return Ok(Stopped::Shutdown { accepted: true });
                        }
                        continue;
                    }
                    Ok(Route::Call(call, caller)) => {
                        let schedule = call.schedule();
                        let effect = call.effect();
                        let unanswered = in_flight.track(method, effect);
                        let answers = call.answers();
                        let answered = answer(
                            *call,
                            caller,
                            Responder::new(id, outbox, context, unanswered).counted(answers),
                            Arc::clone(&service),
                            Arc::clone(forwarders),
                        );
                        let answered = in_flight.run(effect, answered);
                        match schedule {
                            Schedule::Lane => {
                                lane.push(Box::pin(answered), tasks, accepted.clone());
                            }
                            // Lined up here, in read order, rather than
                            // once its task runs.
                            Schedule::InTurn(session) => {
                                tasks.spawn(
                                    service
                                        .session_order()
                                        .line_up(&session, Box::pin(answered)),
                                );
                            }
                            Schedule::OwnTask => {
                                tasks.spawn(answered);
                            }
                            Schedule::InPlace => answered.await,
                        }
                        // A finished call stays in the set until joined.
                        while tasks.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Export(call, caller)) => {
                        let credit = tokio::select! {
                            () = &mut shutdown => return Ok(Stopped::Shutdown { accepted: true }),
                            () = outbox.closed() => return Ok(Stopped::Left),
                            credit = credits.clone().acquire_owned() => credit.expect("never closed"),
                        };
                        if !matches!(id, crate::RequestId::Number(_)) {
                            let _ = outbox.respond_while_connected(
                                Reply {
                                    id: bounded_id(id),
                                    outcome: Err(RpcError::new(
                                        ErrorCode::InvalidRequest,
                                        "transcript downloads require numeric request ids",
                                    )),
                                },
                                context,
                                vec![credit],
                            );
                            continue;
                        }
                        // Changes, so never abandoned: it ends by itself once
                        // the reader's `exports` drop.
                        let unanswered = in_flight.track(method, Effect::Changes);
                        let responder =
                            Responder::new(id, outbox, context, unanswered).while_connected(credit);
                        match call {
                            Ok(call) => exports.dispatch(
                                call,
                                caller,
                                responder,
                                Arc::clone(&service),
                                tasks,
                            ),
                            Err(error) => responder.send(Err(error)),
                        }
                        while tasks.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Upload(call, params, caller))
                        if !matches!(id, crate::RequestId::Number(_)) =>
                    {
                        call.abort_rejected(params, caller, service.host().uploads());
                        let error = RpcError::new(
                            ErrorCode::InvalidRequest,
                            "uploads require numeric request ids",
                        );
                        (
                            Reply {
                                // Preserve correlation unless echoing the ID would itself
                                // exceed the reply body budget.
                                id: bounded_id(id),
                                outcome: Err(error),
                            },
                            context,
                        )
                    }
                    Ok(Route::Upload(call, params, caller)) => {
                        let unanswered = in_flight.track(method, Effect::Changes);
                        let responder = Responder::new(id, outbox, context, unanswered);
                        uploads.dispatch(
                            call,
                            params,
                            caller,
                            responder,
                            Arc::clone(&service),
                            tasks,
                        );
                        while tasks.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Stream(request)) => {
                        let effect = request.effect();
                        let unanswered = in_flight.track(method, effect);
                        let responder = Responder::new(id, outbox, context, unanswered)
                            .counted(request.answers());
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        tasks.spawn(in_flight.run(effect, async move {
                            server_streams::serve(&service, request, responder, &forwarders).await;
                        }));
                        while tasks.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Detach(SessionDetachParams { session })) => {
                        forwarders.detach(&session);
                        let response = Reply {
                            id: Some(id),
                            outcome: encode_result::<SessionDetach>(&SessionDetachResponse {}),
                        };
                        (response, context)
                    }
                    // A refusal can quote the request's params.
                    Err(error) => {
                        let response = Reply {
                            id: Some(id),
                            outcome: Err(error),
                        };
                        (response, context)
                    }
                }
            }
            // Clients send no notifications and the daemon sends no
            // requests, so neither needs a reply.
            Ok(Message::Notification(_) | Message::Response(_)) => continue,
            Err(error) => (refusal(&error), CompressionContext::Shared),
        };
        // A send fails only once the writer is gone, which the next
        // iteration observes.
        let _ = outbox.respond(response, context);
    }
}

/// Logs that a connection reads no more requests for now, once for each
/// limit it reaches, so a slow client does not fill the log.
#[derive(Default)]
struct Pauses {
    /// Who is connected, once its hello was accepted.
    client: Option<ClientInfo>,
    unread: bool,
    unanswered: bool,
}

impl Pauses {
    fn log(&mut self, full: Full, connection: ConnectionId) {
        let logged = match full {
            Full::UnreadAnswers { .. } => &mut self.unread,
            Full::UnansweredRequests { .. } => &mut self.unanswered,
        };
        if std::mem::replace(logged, true) {
            return;
        }
        let client = self.client.as_ref();
        tracing::warn!(
            client = client.map(|client| client.name.as_str()),
            version = client.map(|client| client.version.as_str()),
            ?connection,
            "reading no more requests from a client for now: {full}"
        );
    }
}

/// Runs `call`, which `caller` made, and sends its answer through
/// `responder`.
async fn answer<Svc: Service>(
    call: ServiceCall,
    caller: Caller,
    responder: Responder,
    service: Arc<Svc>,
    forwarders: Arc<Forwarders>,
) {
    let session = call.session().cloned();
    let answer = call.run(&*service, &caller).await;
    // What the session published before answering, such as a refused
    // turn's end, comes first.
    if let Some(session) = session {
        forwarders.flush(&session).await;
    }
    responder.send(answer);
}

/// A call waiting in the ordered lane.
type Queued = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The connection's ordered lane: one task, started with its first call,
/// that runs each call it is handed once the one before it has answered.
/// It holds one call per request read, and ends once the reader stops, after
/// the calls it holds.
#[derive(Default)]
struct Lane {
    queue: Option<mpsc::UnboundedSender<Queued>>,
}

impl Lane {
    /// Queues `call`. The lane holds `accepted` until it ends, so the
    /// service hears the connection leave only after its last ordered
    /// call, such as a browser takeover the client sent just before it
    /// closed, has run.
    fn push<Svc: Service + 'static>(
        &mut self,
        call: Queued,
        calls: &mut JoinSet<()>,
        accepted: Option<Arc<Accepted<Svc>>>,
    ) {
        let queue = self.queue.get_or_insert_with(|| {
            let (queue, mut queued) = mpsc::unbounded_channel::<Queued>();
            calls.spawn(async move {
                let _accepted = accepted;
                while let Some(call) = queued.recv().await {
                    call.await;
                }
            });
            queue
        });
        // The lane's task ends only once this sender is gone.
        let _ = queue.send(call);
    }
}

/// A connection whose hello the service heard, which hears that it left
/// once this drops: once the reader stopped and the ordered lane ended.
struct Accepted<Svc: Service>(Arc<Svc>, ConnectionId);

impl<Svc: Service> Drop for Accepted<Svc> {
    fn drop(&mut self) {
        self.0.host().devices().left(self.1);
        self.0.left_connection(self.1);
    }
}

/// Closes a connection's host streams once dropped: once its reader
/// stopped.
struct LeaveOnDrop(HostStreams);

impl Drop for LeaveOnDrop {
    fn drop(&mut self) {
        self.0.leave();
    }
}

// Keep a refusal correlated unless echoing the request id would itself
// exceed the transfer response envelope.
fn bounded_id(id: crate::RequestId) -> Option<crate::RequestId> {
    crate::methods::check_upload_body(&id).ok().map(|()| id)
}

/// The reply to a line that `error` says is no message.
fn refusal(error: &ParseError) -> Reply {
    let Response { id, outcome } = error.to_response();
    Reply {
        id,
        outcome: Err(outcome.expect_err("a parse error is answered with an error")),
    }
}

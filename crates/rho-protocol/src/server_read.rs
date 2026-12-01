//! The connection's request reader: reads each line, answers the hello,
//! and routes every later request to its own task, until the peer stops
//! sending, the daemon shuts down, or the framing breaks.

use std::{future::Future, sync::Arc};

use tokio::{io::AsyncRead, task::JoinSet};

use crate::{
    forward::Forwarders,
    methods::{SessionDetach, SessionDetachParams, SessionDetachResponse},
    server::Service,
    server_codec::encode_result,
    server_outbox::{Outbox, Outgoing, Responder},
    server_route::{Connection, Route},
    server_settings,
    server_streams::{attach, login},
    DaemonInfo, ErrorCode, FrameError, Message, MessageReader, Request, Response, RpcError,
};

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
    calls: &mut JoinSet<()>,
    forwarders: &Arc<Forwarders>,
) -> Result<Stopped, FrameError>
where
    R: AsyncRead + Unpin,
    Svc: Service + 'static,
{
    let mut shutdown = std::pin::pin!(shutdown);
    let mut connection = Connection::AwaitingHello;
    // Tells the service its client left, however this stops reading.
    let mut accepted = None;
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
                let _ = outbox.send(Outgoing::Response(Response {
                    id: None,
                    outcome: Err(RpcError::new(ErrorCode::InvalidRequest, error.to_string())),
                }));
                return Err(error);
            }
            Err(error @ (FrameError::Io(_) | FrameError::Stalled { .. })) => return Err(error),
        };
        let response = match Message::parse(&line) {
            Ok(Message::Request(Request { id, method, params })) => {
                match connection.route(&method, params, info, &*service) {
                    Ok(Route::Hello { response, client }) => {
                        service.hello(&client);
                        // A connection's hello is accepted once.
                        let _ = accepted.insert(Accepted(Arc::clone(&service)));
                        Response {
                            id: Some(id),
                            outcome: Ok(response),
                        }
                    }
                    Ok(Route::Call(call)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            let session = call.session().cloned();
                            let answer = call.run(&*service).await;
                            // What the session published before answering,
                            // such as a refused turn's end, comes first.
                            if let Some(session) = session {
                                forwarders.flush(&session).await;
                            }
                            responder.send(answer);
                        });
                        // A finished call stays in the set until joined.
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Attach(request)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            attach(&*service, request, responder, &forwarders).await;
                        });
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Login(params)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            login(&*service, params, responder, &forwarders).await;
                        });
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Watch(request)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            server_settings::watch(&*service, request, responder, &forwarders)
                                .await;
                        });
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Detach(SessionDetachParams { session })) => {
                        forwarders.detach(&session);
                        Response {
                            id: Some(id),
                            outcome: encode_result::<SessionDetach>(&SessionDetachResponse {}),
                        }
                    }
                    Err(error) => Response {
                        id: Some(id),
                        outcome: Err(error),
                    },
                }
            }
            // Clients send no notifications and the daemon sends no
            // requests, so neither needs a reply.
            Ok(Message::Notification(_) | Message::Response(_)) => continue,
            Err(error) => error.to_response(),
        };
        // A send fails only once the writer is gone, which the next
        // iteration observes.
        let _ = outbox.send(Outgoing::Response(response));
    }
}

/// A connection whose hello the service heard, which hears that it left
/// once this drops.
struct Accepted<Svc: Service>(Arc<Svc>);

impl<Svc: Service> Drop for Accepted<Svc> {
    fn drop(&mut self) {
        self.0.left();
    }
}

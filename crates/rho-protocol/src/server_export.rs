//! One pull at a time, scoped to a single connection. Dropping the sender
//! (close or disconnect) also interrupts a read waiting for the renderer.

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use serde_json::Value;
use tokio::{
    sync::{mpsc, Semaphore},
    task::JoinSet,
};

use crate::{
    methods::*, server_codec::encode_result, server_outbox::Responder, Caller, ErrorCode,
    HostService, RpcError, Service,
};

/// A renderer sends bounded chunks and, only after flushing successfully,
/// one receipt. Stop rendering as soon as the receiver closes.
pub enum TranscriptPart {
    Data(TranscriptBytes),
    Complete(TranscriptReceipt),
}

/// The producer must bound the channel. Closing it without a receipt is an error.
pub type TranscriptStream = mpsc::Receiver<Result<TranscriptPart, RpcError>>;

// Match the bridge's five-minute silence cutoff, also for idle local clients.
const IDLE: Duration = Duration::from_secs(300);

pub(crate) enum ExportCall {
    Begin(SessionExportBeginParams),
    Read(SessionExportReadParams),
    Close(SessionExportCloseParams),
}

impl ExportCall {
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        let invalid = || RpcError::new(ErrorCode::InvalidParams, "invalid transcript request");
        let params = params.filter(Value::is_object).ok_or_else(invalid)?;
        match method {
            SESSION_EXPORT_BEGIN => serde_json::from_value(params).map(Self::Begin),
            SESSION_EXPORT_READ => serde_json::from_value(params).map(Self::Read),
            SESSION_EXPORT_CLOSE => serde_json::from_value(params).map(Self::Close),
            _ => unreachable!(),
        }
        .map_err(|_| invalid())
    }
}

struct Pull {
    offset: u64,
    responder: Responder,
}

struct Transfer {
    id: SessionExportId,
    pulls: mpsc::Sender<Pull>,
}

pub(crate) struct Exports {
    active: Option<Transfer>,
    read: Arc<Semaphore>,
}

impl Default for Exports {
    fn default() -> Self {
        Self {
            active: None,
            read: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Exports {
    pub(crate) fn dispatch<S: Service + 'static>(
        &mut self,
        call: ExportCall,
        caller: Caller,
        responder: Responder,
        service: Arc<S>,
        calls: &mut JoinSet<()>,
    ) {
        match call {
            ExportCall::Begin(params) => {
                // A saved session's id must fit one file-name component.
                let id = params.session.as_str();
                if id.is_empty() || id.len() > 255 || id.contains(['/', '\\', '\0']) {
                    responder.send(Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "invalid session id",
                    )));
                    return;
                }
                if self.active.as_ref().is_some_and(|t| !t.pulls.is_closed()) {
                    responder.send(Err(busy()));
                    return;
                }
                static NEXT: AtomicU64 = AtomicU64::new(1);
                let transfer = SessionExportId(NEXT.fetch_add(1, Ordering::Relaxed));
                let (pulls, receive) = mpsc::channel(1);
                self.active = Some(Transfer {
                    id: transfer,
                    pulls,
                });
                calls.spawn(serve(service, caller, params, transfer, receive));
                responder.send(encode_result::<SessionExportBegin>(
                    &SessionExportBeginResponse { transfer },
                ));
            }
            ExportCall::Close(params) => {
                let closed = encode_result::<SessionExportClose>(&SessionExportCloseResponse {});
                if self
                    .active
                    .as_ref()
                    .is_some_and(|t| t.id == params.transfer)
                {
                    self.active = None;
                    // Signal immediately, then acknowledge only once the cancelled
                    // read has drained. The reader must remain free to detect EOF.
                    let read = self.read.clone();
                    calls.spawn(async move {
                        drop(read.acquire().await.expect("never closed"));
                        responder.send(closed);
                    });
                } else {
                    responder.send(closed);
                }
            }
            ExportCall::Read(params) => {
                let Some(active) = self.active.as_ref().filter(|t| t.id == params.transfer) else {
                    responder.send(Err(TranscriptFailure::Interrupted.into()));
                    return;
                };
                let Ok(permit) = self.read.clone().try_acquire_owned() else {
                    responder.send(Err(busy()));
                    return;
                };
                let pull = Pull {
                    offset: params.offset,
                    responder: responder.while_connected(permit),
                };
                if let Err(error) = active.pulls.try_send(pull) {
                    error
                        .into_inner()
                        .responder
                        .send(Err(TranscriptFailure::Interrupted.into()));
                }
            }
        }
    }
}

fn busy() -> RpcError {
    TranscriptFailure::Limit {
        budget: TranscriptBudget::ConcurrentExports,
        asked: 2,
        limit: 1,
    }
    .into()
}

async fn serve<S: Service>(
    service: Arc<S>,
    caller: Caller,
    params: SessionExportBeginParams,
    transfer: SessionExportId,
    mut pulls: mpsc::Receiver<Pull>,
) {
    let mut offset = 0;
    let mut source = None;
    let open = async { service.host().export_session(caller, params).await };
    tokio::pin!(open);
    while let Ok(Some(pull)) = tokio::time::timeout(IDLE, pulls.recv()).await {
        if pull.offset != offset {
            pulls.close();
            pull.responder
                .send(Err(TranscriptFailure::InvalidOffset.into()));
            return;
        }
        let next = async {
            if source.is_none() {
                source = Some((&mut open).await?);
            }
            source
                .as_mut()
                .expect("opened")
                .recv()
                .await
                .unwrap_or_else(|| Err(TranscriptFailure::Interrupted.into()))
        };
        // The read permit stays with this reply through the socket write.
        // While it is held, the only change possible here is cancellation.
        let part = tokio::select! {
            biased;
            _ = pulls.recv() => Err(TranscriptFailure::Interrupted.into()),
            result = tokio::time::timeout(IDLE, next) => result.unwrap_or_else(|_| Err(TranscriptFailure::Interrupted.into())),
        };
        let response = part.and_then(|part| {
            let (data, complete) = match part {
                TranscriptPart::Data(data) if !data.as_bytes().is_empty() => (data, None),
                TranscriptPart::Complete(receipt) if receipt.bytes == offset => {
                    (TranscriptBytes::new(Vec::new())?, Some(receipt))
                }
                _ => return Err(TranscriptFailure::Interrupted.into()),
            };
            let response = SessionExportReadResponse {
                transfer,
                offset,
                data,
                complete,
            };
            offset += response.data.as_bytes().len() as u64;
            if offset > TRANSCRIPT_MAX_BYTES {
                return Err(TranscriptFailure::Limit {
                    budget: TranscriptBudget::OutputBytes,
                    asked: offset,
                    limit: TRANSCRIPT_MAX_BYTES,
                }
                .into());
            }
            Ok(response)
        });
        let done = !response.as_ref().is_ok_and(|r| r.complete.is_none());
        if done {
            pulls.close();
        }
        pull.responder
            .send(response.and_then(|r| encode_result::<SessionExportRead>(&r)));
        if done {
            return;
        }
    }
}

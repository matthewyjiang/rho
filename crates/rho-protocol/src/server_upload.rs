//! Per-connection and host-wide admission for upload requests.

use std::{future::Future, sync::Arc};

use serde_json::Value;
use tokio::{sync::Mutex, task::JoinSet};

use crate::methods::*;
use crate::{
    server_codec::{encode_result, unsupported},
    server_outbox::Responder,
    Caller, ErrorCode, HostService, RpcError, Service,
};

/// Session-owned uploads. Bind every handle to `caller.connection` and a
/// specific live session. Stop admission and clean up on [`Caller::left`],
/// including calls that race departure. Never put request data in errors.
pub trait UploadService: Send + Sync {
    /// Try to reserve capacity across connections for one begin, write or
    /// finish. Never block or queue. The reader has parsed the JSON frame
    /// and checked permissions and the connection slot, but has not spawned
    /// a task or decoded the chunk. Abort bypasses both gates.
    ///
    /// Return an owned guard (e.g. an owned semaphore permit). It drops on
    /// completion, error or task cancellation. The default adds no host limit.
    fn try_admit(&self) -> Result<impl Send + 'static, UploadLimit> {
        Ok(())
    }

    /// Reserve the entire validated manifest before accepting any bytes.
    fn begin(
        &self,
        caller: Caller,
        params: UploadBeginParams,
    ) -> impl Future<Output = Result<UploadBeginResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_UPLOAD_BEGIN)
    }

    /// Receivers supporting names override this instead of `begin`.
    fn begin_named(
        &self,
        caller: Caller,
        params: NamedUploadBeginParams,
    ) -> impl Future<Output = Result<UploadBeginResponse, RpcError>> + Send {
        self.begin(
            caller,
            UploadBeginParams {
                session: params.session,
                files: params
                    .files
                    .into_iter()
                    .map(|f| UploadFile {
                        bytes: f.bytes,
                        extension: f.extension,
                    })
                    .collect(),
            },
        )
    }

    /// Enforce the granted quantum, file order, offset and remaining bytes.
    fn write(
        &self,
        caller: Caller,
        params: UploadWriteParams,
    ) -> impl Future<Output = Result<UploadWriteResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_UPLOAD_WRITE)
    }

    /// Verify lengths, digests and result size before atomic publication.
    fn finish(
        &self,
        caller: Caller,
        params: UploadFinishParams,
    ) -> impl Future<Output = Result<UploadFinishResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_UPLOAD_FINISH)
    }

    /// Signal cancellation in the reader, even during a write. Do not block
    /// on disk or drain here. Idempotent; never unpublish a finished batch.
    fn abort(
        &self,
        caller: Caller,
        params: UploadAbortParams,
    ) -> Result<UploadAbortResponse, RpcError> {
        let _ = (caller, params);
        Err(RpcError::new(
            ErrorCode::MethodNotFound,
            "uploads unsupported",
        ))
    }
}

/// One outstanding data operation per connection. A sender waits for its
/// acknowledgement, so a second operation is a conflict, not queued work.
#[derive(Default)]
pub(crate) struct Uploads(Arc<Mutex<()>>);

pub(crate) enum UploadCall {
    Begin,
    Write,
    Finish,
    Abort,
}

impl Uploads {
    pub(crate) fn dispatch<S: Service + 'static>(
        &self,
        call: UploadCall,
        params: Value,
        caller: Caller,
        responder: Responder,
        service: Arc<S>,
        calls: &mut JoinSet<()>,
    ) {
        if matches!(call, UploadCall::Abort) {
            let outcome = decode::<UploadAbort>(params)
                .and_then(|p| service.host().uploads().abort(caller, p))
                .and_then(|answer| encode_result::<UploadAbort>(&answer));
            responder.send(outcome);
            return;
        }
        let host = service.host().uploads();
        let admission = self
            .0
            .clone()
            .try_lock_owned()
            .map_err(|_| UploadLimit::Exceeded {
                name: UploadBudget::OutstandingOperations,
                asked: 2,
                limit: 1,
            })
            .and_then(|slot| host.try_admit().map(|permit| (permit, slot)));
        let permit = match admission {
            Ok(permit) => permit,
            Err(error) => {
                call.abort_rejected(params, caller, host);
                responder.send(Err(error.into()));
                return;
            }
        };
        calls.spawn(async move {
            let host = service.host().uploads();
            let upload = call.pending_upload(&params);
            let outcome = call.run(params, host, caller.clone()).await;
            if let (Err(_), Some(upload)) = (&outcome, upload) {
                let _ = host.abort(caller, UploadAbortParams { upload });
            }
            drop(permit);
            responder.send(outcome);
        });
    }
}

impl From<UploadLimit> for RpcError {
    fn from(error: UploadLimit) -> Self {
        Self::new(ErrorCode::InvalidParams, error.to_string()).with_data(serde_json::json!(error))
    }
}

fn invalid() -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, "invalid upload parameters")
}

// Unlike ordinary parameter errors, never quote a value from a file transfer.
fn decode<M: Method>(params: Value) -> Result<M::Params, RpcError> {
    if !upload_object(&params) {
        return Err(invalid());
    }
    serde_json::from_value(params).map_err(|_| invalid())
}

impl UploadCall {
    pub(crate) fn for_method(method: &str) -> Option<Self> {
        match method {
            HOST_UPLOAD_BEGIN => Some(Self::Begin),
            HOST_UPLOAD_WRITE => Some(Self::Write),
            HOST_UPLOAD_FINISH => Some(Self::Finish),
            HOST_UPLOAD_ABORT => Some(Self::Abort),
            _ => None,
        }
    }

    fn pending_upload(&self, params: &Value) -> Option<UploadId> {
        match self {
            Self::Write | Self::Finish => UploadId::in_message(params),
            Self::Begin | Self::Abort => None,
        }
    }

    pub(crate) fn abort_rejected(self, params: Value, caller: Caller, host: &impl UploadService) {
        let upload = self.pending_upload(&params);
        drop(params);
        if let Some(upload) = upload {
            let _ = host.abort(caller, UploadAbortParams { upload });
        }
    }

    async fn run(
        self,
        params: Value,
        host: &impl UploadService,
        caller: Caller,
    ) -> Result<Value, RpcError> {
        match self {
            Self::Begin => {
                let params = decode::<NamedUploadBegin>(params)?;
                params.total_bytes()?;
                encode_result::<UploadBegin>(&host.begin_named(caller, params).await?)
            }
            Self::Write => {
                if let Some(data) = params.get("data").and_then(Value::as_str) {
                    check_limit(UploadBudget::BodyBytes, data.len(), UPLOAD_BODY_MAX_BYTES)?;
                }
                let params = decode::<UploadWrite>(params)?;
                params
                    .offset
                    .checked_add(params.data.as_bytes().len() as u64)
                    .ok_or_else(invalid)?;
                encode_result::<UploadWrite>(&host.write(caller, params).await?)
            }
            Self::Finish => {
                let params = decode::<UploadFinish>(params)?;
                params.validate()?;
                let response = host.finish(caller, params).await?;
                response.check_size().map_err(|e| {
                    RpcError::new(ErrorCode::InternalError, e.to_string())
                        .with_data(serde_json::json!(e))
                })?;
                encode_result::<UploadFinish>(&response)
            }
            Self::Abort => unreachable!("answered in place"),
        }
    }
}

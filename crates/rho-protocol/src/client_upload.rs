//! Native, executor-independent uploads over the client's existing connection.

use std::{
    collections::HashSet,
    future::Future,
    io,
    sync::{atomic::Ordering, Arc, OnceLock},
};

use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::{mpsc, oneshot},
};

use super::{Client, ClientError, Write};
use crate::{methods::*, ErrorCode, Message, Request, RequestId};

/// A user-selected file. `open` must perform background I/O and check the
/// selection's identity. Report a changed source as an I/O error by EOF.
pub trait UploadSource: Send {
    type Reader: AsyncRead + Unpin + Send;
    fn descriptor(&self) -> UploadFile;
    /// Suggested basename only, never a local path. Omitted on older connections.
    fn name(&self) -> Option<&str> {
        None
    }
    fn open(self) -> impl Future<Output = io::Result<Self::Reader>> + Send;
}

/// Raw bytes acknowledged in this file, in manifest order (zero-based).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadProgress {
    pub file: u32,
    pub acknowledged: u64,
}

/// An unsuccessful upload never authorizes dispatch. A lost finish receipt
/// does not imply that the daemon discarded the batch.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum UploadError {
    #[error("the daemon does not support session uploads")]
    Unsupported,
    #[error("upload cancelled")]
    Cancelled,
    #[error(transparent)]
    Limit(#[from] UploadLimit),
    #[error("could not read upload file {file} or its size changed")]
    Source { file: u32 },
    #[error("invalid upload response")]
    InvalidResponse,
    #[error("upload rejected ({0:?})")]
    Rejected(Option<ErrorCode>),
    #[error("upload connection failed")]
    Connection,
}

impl From<ClientError> for UploadError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Rpc { error, .. } => match error.error_code() {
                Some(ErrorCode::MethodNotFound) => Self::Unsupported,
                code => error
                    .data
                    .and_then(|data| serde_json::from_value(data).ok())
                    .map(Self::Limit)
                    .unwrap_or(Self::Rejected(code)),
            },
            ClientError::DecodeResult { .. } => Self::InvalidResponse,
            _ => Self::Connection,
        }
    }
}

// The pending begin holds a second reference until it sees the reply, even
// after cancellation. A weak sender never keeps a dropped connection open.
struct AbortOnDrop {
    writes: mpsc::WeakUnboundedSender<Write>,
    id: i64,
    upload: OnceLock<UploadId>,
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        let (Some(upload), Some(writes)) = (self.upload.take(), self.writes.upgrade()) else {
            return;
        };
        let request = Request {
            id: RequestId::Number(self.id),
            method: HOST_UPLOAD_ABORT.into(),
            params: Some(serde_json::json!(UploadAbortParams { upload })),
        };
        // No waiter: the normal reader discards this acknowledgement.
        let _ = writes.send((Message::Request(request), oneshot::channel().0));
    }
}

// Poll cancellation first at each I/O boundary, including when a progress
// callback cancels and the next source read is immediately ready.
async fn cancellable<T>(
    cancel: &mut (impl Future<Output = ()> + Unpin),
    operation: impl Future<Output = T>,
) -> Result<T, UploadError> {
    tokio::select! {
        biased;
        () = cancel => Err(UploadError::Cancelled),
        value = operation => Ok(value),
    }
}

impl Client {
    async fn upload_request<M: Method>(
        &self,
        params: &M::Params,
        observe: Option<super::ObserveResult>,
    ) -> Result<M::Result, UploadError> {
        let value = self.request_observed::<M>(params, observe).await?;
        if !upload_object(&value) {
            return Err(UploadError::InvalidResponse);
        }
        serde_json::from_value(value).map_err(|_| UploadError::InvalidResponse)
    }

    /// Publish one batch, without sending a prompt. Poll on a background
    /// executor. Dropping the future or resolving `cancel` requests abort;
    /// neither rolls back publication. There is no automatic retry.
    pub async fn upload_attachments<S: UploadSource>(
        &self,
        session: SessionId,
        sources: Vec<S>,
        cancel: impl Future<Output = ()>,
        mut progress: impl FnMut(UploadProgress),
    ) -> Result<Vec<UploadedAttachment>, UploadError> {
        if !self
            .daemon_features()
            .contains(&DaemonFeature::SessionUploads)
        {
            return Err(UploadError::Unsupported);
        }
        let names = self.daemon_features().contains(&DaemonFeature::UploadNames);
        let manifest = NamedUploadBeginParams {
            session,
            files: sources
                .iter()
                .map(|source| {
                    let UploadFile { bytes, extension } = source.descriptor();
                    let name = if names {
                        source.name().filter(|n| n.len() <= 255).map(str::to_owned)
                    } else {
                        None
                    };
                    NamedUploadFile {
                        bytes,
                        extension,
                        name,
                    }
                })
                .collect(),
        };
        manifest.total_bytes()?;
        let mut abort = Arc::new(AbortOnDrop {
            writes: self.writes.downgrade(),
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            upload: OnceLock::new(),
        });
        let pending = abort.clone();
        let observe = Box::new(move |answer: &serde_json::Value| {
            if let Some(id) = UploadId::in_message(answer) {
                let _ = pending.upload.set(id);
            }
        });
        tokio::pin!(cancel);
        let begin = cancellable(
            &mut cancel,
            self.upload_request::<NamedUploadBegin>(&manifest, Some(observe)),
        )
        .await??;
        if !(1..=UPLOAD_CHUNK_MAX_BYTES).contains(&begin.max_chunk_bytes) {
            return Err(UploadError::InvalidResponse);
        }
        let mut sha256 = Vec::with_capacity(sources.len());
        for (file, (source, descriptor)) in sources.into_iter().zip(&manifest.files).enumerate() {
            let digest = self
                .upload_file(
                    &begin,
                    file as u32,
                    descriptor.bytes,
                    source,
                    &mut progress,
                    &mut cancel,
                )
                .await?;
            sha256.push(digest);
        }
        let finish = UploadFinishParams {
            upload: begin.upload,
            sha256,
        };
        let answer = cancellable(
            &mut cancel,
            self.upload_request::<UploadFinish>(&finish, None),
        )
        .await??;
        answer.check_size()?;
        let mut uris = HashSet::new();
        if answer.files.len() != manifest.files.len()
            || answer
                .files
                .iter()
                .zip(&manifest.files)
                .any(|(result, descriptor)| {
                    result.bytes != descriptor.bytes
                        || !result.valid_link()
                        || !uris.insert(result.uri.as_str())
                })
        {
            return Err(UploadError::InvalidResponse);
        }
        Arc::get_mut(&mut abort)
            .expect("begin was answered")
            .upload
            .take();
        Ok(answer.files)
    }

    async fn upload_file(
        &self,
        begin: &UploadBeginResponse,
        file: u32,
        bytes: u64,
        source: impl UploadSource,
        progress: &mut impl FnMut(UploadProgress),
        cancel: &mut (impl Future<Output = ()> + Unpin),
    ) -> Result<UploadDigest, UploadError> {
        let failed = |_| UploadError::Source { file };
        let mut reader = cancellable(cancel, async { source.open().await })
            .await?
            .map_err(failed)?;
        let mut hash = Sha256::new();
        let mut offset = 0;
        progress(UploadProgress {
            file,
            acknowledged: offset,
        });
        while offset < bytes {
            let len = (bytes - offset).min(u64::from(begin.max_chunk_bytes));
            let mut chunk = vec![0; len as usize];
            cancellable(cancel, reader.read_exact(&mut chunk))
                .await?
                .map_err(failed)?;
            hash.update(&chunk);
            let write = UploadWriteParams {
                upload: begin.upload.clone(),
                file,
                offset,
                data: UploadChunk::new(chunk)?,
            };
            let reply =
                cancellable(cancel, self.upload_request::<UploadWrite>(&write, None)).await??;
            offset += len;
            if reply.next_offset != offset {
                return Err(UploadError::InvalidResponse);
            }
            progress(UploadProgress {
                file,
                acknowledged: offset,
            });
        }
        if cancellable(cancel, reader.read(&mut [0]))
            .await?
            .map_err(failed)?
            != 0
        {
            return Err(UploadError::Source { file });
        }
        Ok(UploadDigest::from(<[u8; 32]>::from(hash.finalize())))
    }
}

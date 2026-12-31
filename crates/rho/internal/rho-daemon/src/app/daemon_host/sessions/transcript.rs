//! Read the persisted branch, never the live feed. The blocking worker owns
//! admission until it actually exits, even when its client disconnects.
use std::io::{self, Write};

use rho_protocol::{
    ErrorCode, RpcError, SessionExportBeginParams, SessionWorkspaceDigest, TranscriptBudget,
    TranscriptBytes, TranscriptFailure, TranscriptFormat, TranscriptPart, TranscriptReceipt,
    TranscriptStream, TRANSCRIPT_CHUNK_BYTES, TRANSCRIPT_MAX_BYTES,
};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, Semaphore};

use super::{reopen::parse_session, SessionJob, Sessions};
use rho_sessions::export::{render_transcript, RenderFormat, TranscriptOptions};
use rho_sessions::session::{Session, SessionPersistence};

// Two readers fit the snapshot memory budget (session::transcript). A
// client that stalls on a full channel must not tie up the only reader.
const RENDERS: usize = 2;
static SLOTS: Semaphore = Semaphore::const_new(RENDERS);

impl Sessions {
    pub(in crate::app::daemon_host) async fn export_session(
        &self,
        params: SessionExportBeginParams,
    ) -> Result<TranscriptStream, RpcError> {
        self.refuse_when_stopping()?;
        let id = parse_session(&params.session)?;
        let options = TranscriptOptions {
            format: match params.format {
                TranscriptFormat::Html => RenderFormat::Html,
                TranscriptFormat::Markdown => RenderFormat::Markdown,
                TranscriptFormat::Json => RenderFormat::Json,
                _ => {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "unknown transcript format",
                    ))
                }
            },
            images: params.include_images,
            tools: params.include_tools,
            timestamps: params.include_timestamps,
        };
        let permit = SLOTS.try_acquire().map_err(|_| TranscriptFailure::Limit {
            budget: TranscriptBudget::ConcurrentExports,
            asked: RENDERS as u64 + 1,
            limit: RENDERS as u64,
        })?;
        let _reopening = self.reopening.try_lock(&id).ok_or_else(busy)?;
        let loaded = self.loaded().get(&id).cloned();
        match &loaded {
            Some(session) => {
                if session.persistence != SessionPersistence::Saved
                    || session.workspace.to_str().map(SessionWorkspaceDigest::of)
                        != Some(params.workspace_sha256)
                {
                    return Err(missing());
                }
                if session.turn().hold.is_some() {
                    return Err(busy());
                }
                if let Ok(engine) = session.engine.try_lock() {
                    if !engine.as_ref().is_some_and(super::Engine::is_saved) {
                        return Err(TranscriptFailure::Unavailable.into());
                    }
                }
            }
            None => {
                if self.subagents.feeds().run(&id).is_some() {
                    return Err(busy());
                }
                match self.jobs.session_job(&id) {
                    SessionJob::Busy(_) => return Err(busy()),
                    SessionJob::Last(job)
                        if job.workspace.to_str().map(SessionWorkspaceDigest::of)
                            != Some(params.workspace_sha256) =>
                    {
                        return Err(missing())
                    }
                    SessionJob::Last(_) | SessionJob::New => {}
                }
            }
        }
        let home = self.rho_home.clone();
        let (send, receive) = mpsc::channel(1);
        let (snapshot, permit) = tokio::task::spawn_blocking(move || {
            let snapshot =
                Session::saved_transcript(&home, id.as_str(), params.workspace_sha256, || {
                    send.is_closed()
                });
            (snapshot.map(|s| (s, send)), permit)
        })
        .await
        .map_err(|_| TranscriptFailure::Unavailable)?;
        let (snapshot, send) = snapshot.map_err(|error| match error {
            rho_sessions::session::SnapshotError::Missing => missing(),
            rho_sessions::session::SnapshotError::Failed(failure) => failure.into(),
        })?;
        if let Some(session) = &loaded {
            if session.turn().hold.is_some()
                || !self
                    .loaded()
                    .get(&session.id)
                    .is_some_and(|live| std::sync::Arc::ptr_eq(live, session))
            {
                return Err(busy());
            }
        }
        self.refuse_when_stopping()?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut writer = Writer {
                send,
                buffer: Vec::new(),
                bytes: 0,
                digest: Sha256::new(),
                failure: None,
            };
            let result = render_transcript(&snapshot, options, &mut writer)
                .and_then(|()| Ok(writer.flush()?));
            let end = match result {
                Ok(()) => Ok(TranscriptPart::Complete(TranscriptReceipt {
                    bytes: writer.bytes,
                    sha256: writer.digest.finalize().into(),
                })),
                Err(_) => Err(writer.failure.unwrap_or(TranscriptFailure::Render).into()),
            };
            let _ = writer.send.blocking_send(end);
        });
        Ok(receive)
    }
}

fn missing() -> RpcError {
    RpcError::new(ErrorCode::SessionNotFound, "no matching saved session")
}

fn busy() -> RpcError {
    RpcError::new(ErrorCode::SessionBusy, "session is changing")
}

struct Writer {
    send: mpsc::Sender<Result<TranscriptPart, RpcError>>,
    buffer: Vec<u8>,
    bytes: u64,
    digest: Sha256,
    failure: Option<TranscriptFailure>,
}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.send.is_closed() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let asked = self.bytes.saturating_add(bytes.len() as u64);
        if asked > TRANSCRIPT_MAX_BYTES {
            self.failure = Some(TranscriptFailure::Limit {
                budget: TranscriptBudget::OutputBytes,
                asked,
                limit: TRANSCRIPT_MAX_BYTES,
            });
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let n = bytes.len().min(TRANSCRIPT_CHUNK_BYTES - self.buffer.len());
        self.buffer.extend_from_slice(&bytes[..n]);
        self.digest.update(&bytes[..n]);
        self.bytes += n as u64;
        if self.buffer.len() == TRANSCRIPT_CHUNK_BYTES {
            self.flush()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buffer.is_empty() {
            let data = TranscriptBytes::new(std::mem::take(&mut self.buffer))
                .map_err(|_| io::ErrorKind::FileTooLarge)?;
            self.send
                .blocking_send(Ok(TranscriptPart::Data(data)))
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
        Ok(())
    }
}

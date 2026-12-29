//! A connection owns at most one sequential writer. The reader can cancel
//! it without taking its disk lock. Only the drainer removes its registration.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use futures_util::FutureExt;
use rho_protocol::{
    methods::NamedUploadBeginParams, Caller, ConnectionId, ErrorCode, RpcError, SessionCapability,
    UploadAbortParams, UploadAbortResponse, UploadBeginResponse, UploadBudget, UploadFinishParams,
    UploadFinishResponse, UploadId, UploadLimit, UploadService, UploadWriteParams,
    UploadWriteResponse,
};
use rho_sdk::{CancellationToken, SessionId};
use uuid::Uuid;

use super::{reopen::parse_session, LoadedSession, Sessions};
use crate::session::{
    uploads::{Owner, Retirement},
    SessionPersistence,
};

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
mod writer;
use writer::{Reservations, Writer, CHUNK};

/// Only a daemon that recovered staging at exclusive startup accepts uploads.
#[derive(Default)]
pub(in crate::app::daemon_host) struct Service(Weak<Sessions>);

struct Discards {
    pending: Arc<Mutex<Vec<Retirement>>>,
    // A retried cascade can no longer discover the evicted children in
    // `loaded`. Their histories go only when the store delete succeeds.
    children: Vec<SessionId>,
}

pub(super) struct Batches {
    operations: Arc<tokio::sync::Semaphore>,
    active: Mutex<Vec<Arc<Batch>>>,
    storage: Reservations,
    // The guard moves into the blocking begin: even cancelling its request
    // cannot let a discard miss the owner it is creating.
    opened: Mutex<HashMap<SessionId, Arc<tokio::sync::Mutex<bool>>>>,
    // Evicted unsaved owners until their marker is durable, keyed by the
    // delete target (which may own several unsaved forks).
    discarded: Mutex<HashMap<SessionId, Discards>>,
}

impl Default for Batches {
    fn default() -> Self {
        Self {
            operations: Arc::new(tokio::sync::Semaphore::new(writer::WRITERS as usize)),
            storage: Reservations::default(),
            opened: Mutex::default(),
            discarded: Mutex::default(),
            active: Mutex::default(),
        }
    }
}

enum Decision {
    Cancel,
    Publish,
}

struct Batch {
    decision: OnceLock<Decision>,
    connection: ConnectionId,
    id: UploadId,
    session: Arc<LoadedSession>,
    cancelled: CancellationToken,
    drained: CancellationToken,
    writer: Mutex<Option<Writer>>,
}

fn invalid() -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, "invalid or expired upload")
}

fn storage_error(_: std::io::Error) -> RpcError {
    RpcError::new(ErrorCode::InternalError, "could not store upload")
}

fn check(name: UploadBudget, asked: u64, limit_value: u64) -> Result<(), RpcError> {
    if asked > limit_value {
        return Err(UploadLimit::Exceeded {
            name,
            asked,
            limit: limit_value,
        }
        .into());
    }
    Ok(())
}

impl Service {
    pub(in crate::app::daemon_host) fn start(sessions: &Arc<Sessions>) -> Self {
        if let Err(error) = crate::session::uploads::reconcile(&sessions.rho_home) {
            tracing::warn!(kind = ?error.kind(), "uploads disabled: could not reconcile staging");
            return Self::default();
        }
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            Self(Arc::downgrade(sessions))
        } else {
            Self::default()
        }
    }

    pub(in crate::app::daemon_host) fn available(&self) -> bool {
        self.0.upgrade().is_some()
    }

    fn sessions(&self, caller: &Caller) -> Result<Arc<Sessions>, RpcError> {
        let sessions = self
            .0
            .upgrade()
            .ok_or_else(|| RpcError::new(ErrorCode::MethodNotFound, "uploads unsupported"))?;
        if caller.bridge_peer().is_some() {
            return Err(invalid());
        }
        Ok(sessions)
    }
}

impl LoadedSession {
    fn upload_owner(&self) -> Owner {
        Owner::new(&self.workspace, self.id.as_str())
    }

    fn permit_upload(&self) -> Result<(), RpcError> {
        if self.persistence != SessionPersistence::Saved || self.turn().hold.is_some() {
            return Err(invalid());
        }
        self.require(SessionCapability::Attachments)
    }
}

impl Sessions {
    pub(super) fn has_active_upload(&self, session: &LoadedSession) -> bool {
        self.uploads
            .active
            .lock()
            .unwrap()
            .iter()
            .any(|batch| std::ptr::eq(batch.session.as_ref(), session))
    }

    fn uploading(&self, caller: &Caller, id: &UploadId) -> Result<Arc<Batch>, RpcError> {
        self.uploads
            .active
            .lock()
            .unwrap()
            .iter()
            .find(|batch| batch.connection == caller.connection && batch.id == *id)
            .cloned()
            .ok_or_else(invalid)
    }

    pub(super) async fn drain_uploads(&self, session: &LoadedSession) {
        let draining: Vec<_> = self
            .uploads
            .active
            .lock()
            .unwrap()
            .iter()
            .filter(|batch| std::ptr::eq(batch.session.as_ref(), session))
            .map(|batch| {
                batch.cancel();
                batch.drained.clone()
            })
            .collect();
        self.uploads.opened.lock().unwrap().remove(&session.id);
        for done in draining {
            done.cancelled().await;
        }
    }

    pub(super) async fn stage_discard(
        &self,
        session: &LoadedSession,
    ) -> Result<Option<Retirement>, RpcError> {
        let Some(opened) = self
            .uploads
            .opened
            .lock()
            .unwrap()
            .get(&session.id)
            .cloned()
        else {
            return Ok(None);
        };
        if !*opened.lock().await {
            return Ok(None);
        }
        let home = self.rho_home.clone();
        let owner = session.upload_owner();
        tokio::task::spawn_blocking(move || owner.stage_discard(&home))
            .await
            .map_err(|_| retirement_error())?
            .map_err(|_| retirement_error())
    }

    /// Only call after eviction, before releasing the reopen lock. A late
    /// rename failure still has an owner for another delete or daemon stop.
    pub(super) fn record_discards(
        &self,
        target: &SessionId,
        staged: Vec<Retirement>,
        children: impl Iterator<Item = SessionId>,
    ) {
        if staged.is_empty() {
            return;
        }
        let mut discarded = self.uploads.discarded.lock().unwrap();
        let mut children: Vec<_> = children.collect();
        if let Some(previous) = discarded.remove(target) {
            children.extend(previous.children);
        }
        discarded.insert(
            target.clone(),
            Discards {
                pending: Arc::new(Mutex::new(staged)),
                children,
            },
        );
    }

    pub(super) fn complete_discards(&self, target: &SessionId) -> Vec<SessionId> {
        self.uploads
            .discarded
            .lock()
            .unwrap()
            .remove(target)
            .map(|discard| discard.children)
            .unwrap_or_default()
    }

    pub(super) async fn retire_discarded(&self, target: &SessionId) -> Result<bool, RpcError> {
        let Some(pending) = self
            .uploads
            .discarded
            .lock()
            .unwrap()
            .get(target)
            .map(|discard| Arc::clone(&discard.pending))
        else {
            return Ok(false);
        };
        tokio::task::spawn_blocking(move || {
            let mut pending = pending.lock().unwrap();
            pending.retain_mut(|retirement| retirement.discard().is_err());
            pending
                .is_empty()
                .then_some(())
                .ok_or_else(retirement_error)
        })
        .await
        .map_err(|_| retirement_error())??;
        Ok(true)
    }

    pub(super) async fn finish_discards(&self) -> bool {
        let ids: Vec<_> = self
            .uploads
            .discarded
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        // An eviction records its owner before draining writers. Wait for
        // that target's teardown, never another session's runtime or worktree.
        let retries = ids.iter().map(|id| async move {
            let _reopening = self.reopening.lock(id).await;
            self.retire_discarded(id).await.is_ok()
        });
        futures_util::future::join_all(retries)
            .await
            .into_iter()
            .all(|retired| retired)
    }
}

fn retirement_error() -> RpcError {
    RpcError::new(ErrorCode::InternalError, "could not retire session uploads")
}

impl Batch {
    fn cancel(&self) {
        let _ = self.decision.set(Decision::Cancel);
        self.cancelled.cancel();
    }

    fn commit(&self, caller: &Caller) -> Result<(), RpcError> {
        self.live(caller)?;
        self.decision.set(Decision::Publish).map_err(|_| invalid())
    }

    fn current(&self, sessions: &Sessions) -> Result<(), RpcError> {
        if sessions.stopping.is_cancelled()
            || !sessions
                .loaded()
                .get(&self.session.id)
                .is_some_and(|s| Arc::ptr_eq(s, &self.session))
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn live(&self, caller: &Caller) -> Result<(), RpcError> {
        if self.cancelled.is_cancelled() || caller.left().now_or_never().is_some() {
            return Err(invalid());
        }
        Ok(())
    }

    async fn drain(self: Arc<Self>, sessions: Arc<Sessions>, caller: Caller) {
        tokio::select! {
            () = self.cancelled.cancelled() => (),
            () = caller.left() => (),
            () = sessions.stopping.cancelled() => (),
        }
        self.cancel();
        tokio::task::spawn_blocking(move || {
            self.writer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            sessions
                .uploads
                .active
                .lock()
                .unwrap()
                .retain(|entry| !Arc::ptr_eq(entry, &self));
            self.drained.cancel();
        })
        .await
        .expect("upload cleanup panicked");
    }

    async fn run<T: Send + 'static>(
        self: Arc<Self>,
        caller: Caller,
        work: impl FnOnce(&Self, &Caller, &mut Option<Writer>) -> Result<T, RpcError> + Send + 'static,
    ) -> Result<T, RpcError> {
        struct CancelOnDrop(Option<Arc<Batch>>);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                if let Some(signal) = self.0.take() {
                    signal.cancel();
                }
            }
        }
        let mut cancel = CancelOnDrop(Some(Arc::clone(&self)));
        let drained = self.drained.clone();
        let (answer, active) = tokio::task::spawn_blocking(move || {
            let mut writer = self.writer.lock().unwrap();
            let answer = self
                .live(&caller)
                .and_then(|()| work(&self, &caller, &mut writer));
            (answer, writer.is_some())
        })
        .await
        .map_err(|_| invalid())?;
        if answer.is_ok() && active {
            cancel.0.take();
        } else {
            drop(cancel);
            drained.cancelled().await;
        }
        answer
    }
}

impl UploadService for Service {
    fn try_admit(&self) -> Result<impl Send + 'static, UploadLimit> {
        self.0
            .upgrade()
            .map(|sessions| {
                Arc::clone(&sessions.uploads.operations)
                    .try_acquire_owned()
                    .map_err(|_| UploadLimit::Exceeded {
                        name: UploadBudget::ActiveOperations,
                        asked: writer::WRITERS + 1,
                        limit: writer::WRITERS,
                    })
            })
            .transpose()
    }

    async fn begin(
        &self,
        caller: Caller,
        params: rho_protocol::UploadBeginParams,
    ) -> Result<UploadBeginResponse, RpcError> {
        self.begin_named(
            caller,
            NamedUploadBeginParams {
                session: params.session,
                files: params
                    .files
                    .into_iter()
                    .map(|file| rho_protocol::methods::NamedUploadFile {
                        bytes: file.bytes,
                        extension: file.extension,
                        name: None,
                    })
                    .collect(),
            },
        )
        .await
    }

    async fn begin_named(
        &self,
        caller: Caller,
        params: NamedUploadBeginParams,
    ) -> Result<UploadBeginResponse, RpcError> {
        let sessions = self.sessions(&caller)?;
        let id = parse_session(&params.session)?;
        let session = sessions.loaded().get(&id).cloned().ok_or_else(invalid)?;
        let _reopening = sessions.reopening.lock(&id).await;
        session.permit_upload()?;
        let batch = Arc::new(Batch {
            decision: OnceLock::new(),
            connection: caller.connection,
            id: UploadId::try_from(Uuid::new_v4().to_string()).expect("canonical UUID"),
            session,
            cancelled: CancellationToken::new(),
            drained: CancellationToken::new(),
            writer: Mutex::default(),
        });
        let mut opened = {
            let mut active = sessions.uploads.active.lock().unwrap();
            batch.current(&sessions)?;
            let owned = active
                .iter()
                .filter(|entry| entry.connection == caller.connection)
                .count();
            check(UploadBudget::ActiveBatches, owned as u64 + 1, 1)?;
            check(
                UploadBudget::ActiveBatches,
                active.len() as u64 + 1,
                writer::WRITERS,
            )?;
            let opened = Arc::clone(
                sessions
                    .uploads
                    .opened
                    .lock()
                    .unwrap()
                    .entry(id)
                    .or_default(),
            )
            .try_lock_owned()
            .map_err(|_| invalid())?;
            active.push(Arc::clone(&batch));
            opened
        };
        tokio::spawn(Arc::clone(&batch).drain(Arc::clone(&sessions), caller.clone()));
        let host = Arc::clone(&sessions);
        batch
            .run(caller, move |batch, caller, writer| {
                batch.current(&host)?;
                let owner = batch.session.upload_owner();
                let absent = !*opened && !owner.exists(&host.rho_home);
                let begin = Writer::begin(&host, batch, params);
                // Rollback removes staging, not a newly created owner. A
                // refused begin must not claim an older retirement instead.
                *opened |= begin.is_ok() || (absent && owner.exists(&host.rho_home));
                *writer = Some(begin?);
                batch.live(caller)?;
                Ok(UploadBeginResponse {
                    upload: batch.id.clone(),
                    max_chunk_bytes: CHUNK,
                })
            })
            .await
    }

    async fn write(
        &self,
        caller: Caller,
        params: UploadWriteParams,
    ) -> Result<UploadWriteResponse, RpcError> {
        self.sessions(&caller)?
            .uploading(&caller, &params.upload)?
            .run(caller, move |batch, caller, writer| {
                let next_offset = writer.as_mut().ok_or_else(invalid)?.write(params)?;
                batch.live(caller)?;
                Ok(UploadWriteResponse { next_offset })
            })
            .await
    }

    async fn finish(
        &self,
        caller: Caller,
        params: UploadFinishParams,
    ) -> Result<UploadFinishResponse, RpcError> {
        let sessions = self.sessions(&caller)?;
        let batch = sessions.uploading(&caller, &params.upload)?;
        // The same lock serializes eviction, deletion and reopening. Acquire
        // before the writer lock: eviction drains writers while holding it.
        let _reopening = sessions.reopening.lock(&batch.session.id).await;
        let host = Arc::clone(&sessions);
        Arc::clone(&batch)
            .run(caller, move |batch, caller, writer| {
                let writer = writer.take().ok_or_else(invalid)?;
                writer.verify(params)?;
                batch.session.permit_upload()?;
                batch.current(&host)?;
                batch.commit(caller)?;
                writer.publish()
            })
            .await
    }

    fn abort(
        &self,
        caller: Caller,
        params: UploadAbortParams,
    ) -> Result<UploadAbortResponse, RpcError> {
        if let Ok(batch) = self.sessions(&caller)?.uploading(&caller, &params.upload) {
            batch.cancel();
        }
        Ok(UploadAbortResponse::default())
    }
}

use std::{collections::BTreeSet, fs, future::pending, path::Path, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire,
    methods::{UploadAbort, UploadBegin, UploadFinish, UploadWrite},
    BuildId, Client, ClientHello, ClientInfo, DaemonFeature, DaemonInfo, HostService, RestartCost,
    UploadChunk, UploadDigest, UploadError, UploadFile, UploadSource,
};
use tempfile::TempDir;

use super::super::test_sessions::{load, Load};
use super::*;
use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        wire::session_to_wire,
    },
    pull_requests::ScriptedForge,
};

struct Receiver(Service);
impl wire::SettingsService for Receiver {}
impl HostService for Receiver {
    fn uploads(&self) -> &impl UploadService {
        &self.0
    }
}
impl wire::Service for Receiver {
    fn refused_newer(&self, _: wire::ProtocolVersion) -> RestartCost {
        unreachable!()
    }
    fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
        unreachable!()
    }
    async fn status(&self) -> wire::DaemonStatus {
        unreachable!()
    }
    async fn stop(&self) {}
    async fn restart(&self) {}
    async fn list_jobs(&self) -> wire::JobListResponse {
        unreachable!()
    }
    fn host(&self) -> &impl HostService {
        self
    }
    fn features(&self) -> BTreeSet<DaemonFeature> {
        BTreeSet::from([DaemonFeature::SessionUploads])
    }
}

async fn connect(sessions: &Arc<Sessions>) -> Client {
    let host = Arc::new(Receiver(Service(Arc::downgrade(sessions))));
    let (stream, server) = tokio::io::duplex(64 * 1024);
    let info = DaemonInfo {
        version: "test".into(),
        pid: 0,
        build: BuildId::of_this_crate(),
    };
    tokio::spawn(async move {
        wire::serve_connection(server, &info, host, pending())
            .await
            .unwrap()
    });
    Client::handshake(stream, ClientHello::frontend(client_info()))
        .await
        .unwrap()
        .0
}

fn client_info() -> ClientInfo {
    ClientInfo {
        name: "test".into(),
        version: "0".into(),
    }
}

struct File(Vec<u8>);
impl UploadSource for File {
    type Reader = std::io::Cursor<Vec<u8>>;
    fn descriptor(&self) -> UploadFile {
        UploadFile {
            bytes: self.0.len() as u64,
            extension: Some("bin".into()),
        }
    }
    async fn open(self) -> std::io::Result<Self::Reader> {
        Ok(std::io::Cursor::new(self.0))
    }
}

fn host(home: &Path) -> Arc<Sessions> {
    let home = home.join("a home é");
    fs::create_dir(&home).unwrap();
    host_in(&home)
}

fn host_in(home: &Path) -> Arc<Sessions> {
    let home = home.canonicalize().unwrap();
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(&home).unwrap())),
        &home,
        ScriptedForge::new(),
    )
}

fn manifest(session: &LoadedSession, bytes: u64) -> UploadBeginParams {
    UploadBeginParams {
        session: session_to_wire(session.id.clone()),
        files: vec![UploadFile {
            bytes,
            extension: None,
        }],
    }
}

// Covers: a receipt without a prompt survives saved unload, never unsaved discard.
// Owner: daemon upload lifetime and native paths.
#[tokio::test]
async fn publication_belongs_to_the_session_not_the_connection() {
    for load_as in [Load::Unsaved, Load::Saved] {
        let saved = matches!(load_as, Load::Saved);
        let home = TempDir::new().unwrap();
        let workspace = TempDir::new().unwrap();
        let sessions = host(home.path());
        let session = load(&sessions, &workspace, load_as).await;
        let client = connect(&sessions).await;
        let id = session_to_wire(session.id.clone());
        let binary: Vec<_> = (0..=255u8).cycle().take(CHUNK as usize + 1).collect();
        let files = client
            .upload_attachments(
                id.clone(),
                vec![File(vec![]), File(binary.clone()), File(vec![])],
                pending(),
                |_| {},
            )
            .await
            .unwrap();
        drop(client);
        assert_eq!(files.len(), 3);
        for (slot, expected) in files.iter().zip([&[][..], &binary, &[]]) {
            let path = Path::new(slot.path.as_str());
            assert!(path.starts_with(
                crate::paths::without_verbatim_prefix(sessions.rho_home.clone()).join("uploads")
            ));
            assert_eq!(
                url::Url::parse(&slot.uri).unwrap().to_file_path().unwrap(),
                path
            );
            assert_eq!(fs::read(path).unwrap(), expected);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                assert_eq!(
                    fs::metadata(path.parent().unwrap())
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o700
                );
            }
        }
        let client = connect(&sessions).await;
        assert_eq!(sessions.upgrade_blockers(), 0);
        let unfinished = client
            .request::<UploadBegin>(&manifest(&session, 1))
            .await
            .unwrap();
        assert_eq!(sessions.upgrade_blockers(), 1);
        sessions.sweep(Duration::ZERO).await;
        sessions.sweep(Duration::ZERO).await;
        assert!(!sessions.loaded().contains_key(&session.id));
        assert!(client
            .request::<UploadBegin>(&manifest(&session, 1))
            .await
            .is_err());
        assert!(client
            .request::<UploadWrite>(&write(&unfinished.upload, 0, 0))
            .await
            .is_err());
        assert_eq!(Path::new(files[1].path.as_str()).exists(), saved);
        assert!(sessions.uploads.active.lock().unwrap().is_empty());
    }
}

fn write(id: &UploadId, file: u32, offset: u64) -> UploadWriteParams {
    UploadWriteParams {
        upload: id.clone(),
        file,
        offset,
        data: UploadChunk::new(vec![42]).unwrap(),
    }
}

// Covers: foreign and stale handles cannot commit or invalidate another writer;
// a bad offset, order, or digest rolls the whole staging directory back.
// Owner: connection-scoped daemon writer.
#[tokio::test]
async fn invalid_batches_leave_no_files_and_foreign_calls_cannot_abort() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    let foreign = connect(&sessions).await;
    let params = manifest(&session, 1);
    for (file, offset) in [(1, 0), (0, 1), (0, 0)] {
        let id = client.request::<UploadBegin>(&params).await.unwrap().upload;
        let good = write(&id, 0, 0);
        assert!(foreign.request::<UploadWrite>(&good).await.is_err());
        foreign
            .request::<UploadAbort>(&UploadAbortParams { upload: id.clone() })
            .await
            .unwrap();
        let reply = client
            .request::<UploadWrite>(&write(&id, file, offset))
            .await;
        if (file, offset) == (0, 0) {
            assert_eq!(reply.unwrap().next_offset, 1);
            assert!(client
                .request::<UploadFinish>(&UploadFinishParams {
                    upload: id,
                    sha256: vec![UploadDigest::from([0; 32])]
                })
                .await
                .is_err());
        } else {
            assert!(reply.is_err());
        }
        assert!(client.request::<UploadWrite>(&good).await.is_err());
        assert!(session
            .upload_owner()
            .directory(&sessions.rho_home)
            .unwrap()
            .names()
            .unwrap()
            .is_empty());
    }
}

// Covers: caller loss and explicit abort drain partials without waiting on the reader.
// Owner: daemon connection lifetime.
#[tokio::test]
async fn departure_and_abort_release_disk_and_reservations() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    for disconnect in [true, false] {
        let client = connect(&sessions).await;
        let upload = client
            .request::<UploadBegin>(&manifest(&session, 2))
            .await
            .unwrap()
            .upload;
        client
            .request::<UploadWrite>(&write(&upload, 0, 0))
            .await
            .unwrap();
        let batch = sessions.uploads.active.lock().unwrap()[0].clone();
        let (locked, disk) = block_writer(&batch).await;
        if disconnect {
            drop(client);
        } else {
            client
                .request::<UploadAbort>(&UploadAbortParams { upload })
                .await
                .unwrap();
        }
        batch.cancelled.cancelled().await;
        locked.send(()).unwrap();
        disk.await.unwrap();
        batch.drained.cancelled().await;
        assert!(session
            .upload_owner()
            .directory(&sessions.rho_home)
            .unwrap()
            .names()
            .unwrap()
            .is_empty());
    }
}

// Covers: a declared length and existing reservations are checked before source I/O.
// Owner: daemon storage admission.
#[tokio::test]
async fn reservations_cover_the_declared_length_and_empty_files() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    let competing = connect(&sessions).await;
    let block = fs2::statvfs(&sessions.rho_home)
        .unwrap()
        .allocation_granularity()
        .max(4096);
    let mut too_long = manifest(&session, 0);
    too_long.files[0].extension = Some("x".repeat(247));
    let error = client.request::<UploadBegin>(&too_long).await.unwrap_err();
    assert!(matches!(
        UploadError::from(error),
        UploadError::Limit(UploadLimit::Exceeded {
            name: UploadBudget::ExtensionBytes,
            asked: 247,
            limit: 246,
        })
    ));
    let manifest = manifest(&session, 512 * 1024 * 1024 - 3 * block);
    client.request::<UploadBegin>(&manifest).await.unwrap();
    let second = client.request::<UploadBegin>(&manifest).await.unwrap_err();
    assert!(matches!(
        UploadError::from(second),
        UploadError::Limit(UploadLimit::Exceeded {
            name: UploadBudget::ActiveBatches,
            asked: 2,
            limit: 1,
        })
    ));
    let result = competing
        .upload_attachments(manifest.session, vec![File(vec![])], pending(), |_| {})
        .await;
    assert!(
        matches!(result, Err(UploadError::Limit(UploadLimit::Exceeded {name: UploadBudget::SessionBytes, asked, limit})) if asked > limit)
    );
    let drained = sessions.uploads.active.lock().unwrap()[0].drained.clone();
    drop(client);
    drained.cancelled().await;
}

// Covers: teardown cannot deadlock against a finish queued behind deletion,
// and a finish that lost ownership cannot recreate a discarded directory.
// Owner: daemon publication vs. eviction.
#[tokio::test]
async fn eviction_wins_before_publication() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let caller = Caller::new(ConnectionId::new(1), client_info());
    let service = Service(Arc::downgrade(&sessions));
    let upload = service
        .begin(caller.clone(), manifest(&session, 0))
        .await
        .unwrap()
        .upload;
    let deleting = sessions.reopening.lock(&session.id).await;
    let mut finish = Box::pin(service.finish(
        caller,
        UploadFinishParams {
            upload,
            sha256: vec![UploadDigest::try_from(
                    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".to_owned(),
                )
                .unwrap()],
        },
    ));
    assert!(futures_util::poll!(&mut finish).is_pending());
    let staged = sessions.stage_discard(&session).await.unwrap().unwrap();
    assert!(sessions.evict(&mut [(&session.id, &session, &mut *session.turn())]));
    sessions.record_discards(&session.id, vec![staged], std::iter::empty());
    sessions.drain_uploads(&session).await;
    sessions.retire_discarded(&session.id).await.unwrap();
    sessions.complete_discards(&session.id);
    drop(deleting);
    assert!(finish.await.is_err());
    assert!(!session.upload_owner().path(&sessions.rho_home).exists());
}

// Covers: separate connections share both operation and idle-batch budgets;
// abort must still work while every operation permit is held.
// Owner: daemon upload admission.
#[tokio::test]
async fn pressure_does_not_block_abort() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let service = Service(Arc::downgrade(&sessions));
    let params = manifest(&session, 1);
    let mut active = vec![];
    for _ in 0..writer::WRITERS {
        let client = connect(&sessions).await;
        let upload = client.request::<UploadBegin>(&params).await.unwrap().upload;
        active.push((client, upload));
    }
    let client = connect(&sessions).await;
    let pressure = || {
        client.upload_attachments(
            params.session.clone(),
            vec![File(vec![])],
            pending(),
            |_| {},
        )
    };
    assert!(matches!(
        pressure().await,
        Err(UploadError::Limit(UploadLimit::Exceeded {
            name: UploadBudget::ActiveBatches,
            ..
        }))
    ));
    let permits: Vec<_> = (0..writer::WRITERS)
        .map(|_| service.try_admit().unwrap())
        .collect();
    assert!(matches!(
        pressure().await,
        Err(UploadError::Limit(UploadLimit::Exceeded {
            name: UploadBudget::ActiveOperations,
            ..
        }))
    ));
    let drains: Vec<_> = sessions
        .uploads
        .active
        .lock()
        .unwrap()
        .iter()
        .map(|b| b.drained.clone())
        .collect();
    for (client, upload) in active {
        client
            .request::<UploadAbort>(&UploadAbortParams { upload })
            .await
            .unwrap();
    }
    for drained in drains {
        drained.cancelled().await;
    }
    drop(permits);
    pressure().await.unwrap();
}

// Covers: cancellation and publication compete for the same decision, not
// the disk lock. Losing the reply after commit does not remove the directory.
// Owner: upload commit point.
#[tokio::test]
async fn cancellation_and_commit_have_exactly_one_winner() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let caller = Caller::new(ConnectionId::new(1), client_info());
    let service = Service(Arc::downgrade(&sessions));
    for cancel_first in [true, false] {
        let upload = service
            .begin(caller.clone(), manifest(&session, 0))
            .await
            .unwrap()
            .upload;
        let batch = sessions.uploading(&caller, &upload).unwrap();
        let abort = || {
            service
                .abort(
                    caller.clone(),
                    UploadAbortParams {
                        upload: upload.clone(),
                    },
                )
                .unwrap()
        };
        let writer = batch.writer.lock().unwrap().take().unwrap();
        if cancel_first {
            abort();
        }
        let permit = batch.commit(&caller);
        abort();
        if cancel_first {
            assert!(permit.is_err());
            drop(writer);
        } else {
            permit.unwrap();
            drop(writer.publish().unwrap());
        }
        batch.drained.cancelled().await;
        assert_eq!(
            session
                .upload_owner()
                .path(&sessions.rho_home)
                .join(upload.as_str())
                .is_dir(),
            !cancel_first
        );
    }
}

// Covers: retained bytes from previous daemon runs count even without jobs;
// a failed admission must not allocate a directory for another session.
// Owner: daemon storage ledger.
#[tokio::test]
async fn a_fresh_inventory_accounts_for_other_owners_and_forgets_deletion() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let previous = Owner::new(workspace.path(), "previous");
    let id = Uuid::new_v4().to_string();
    // Sparse length: exercise accounting, not a large transfer.
    previous
        .directory(&sessions.rho_home)
        .unwrap()
        .create(&id)
        .unwrap()
        .file("slot")
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    let client = connect(&sessions).await;
    let upload = || {
        client.upload_attachments(
            session_to_wire(session.id.clone()),
            vec![File(vec![])],
            pending(),
            |_| {},
        )
    };
    assert!(matches!(
        upload().await,
        Err(UploadError::Limit(UploadLimit::Exceeded {
            name: UploadBudget::StorageBytes,
            limit: 0,
            ..
        }))
    ));
    assert!(!session.upload_owner().path(&sessions.rho_home).exists());
    previous.discard(&sessions.rho_home).unwrap();
    upload().await.unwrap();
}

// Covers: a custom Rho home under the active workspace is not a private destination.
// Owner: daemon placement policy.
#[tokio::test]
async fn nested_store_is_refused_before_placement() {
    let workspace = TempDir::new().unwrap();
    let sessions = host(workspace.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    assert!(client
        .request::<UploadBegin>(&manifest(&session, 1))
        .await
        .is_err());
    assert!(!sessions.rho_home.join("uploads").exists());
}

// Covers: failed unlink cannot release a whole declaration while its bytes
// remain on disk. Cold accounting must not overlook the abandoned partial.
// Owner: storage ledger and startup recovery.
#[tokio::test]
async fn incomplete_cleanup_does_not_refund_the_charge() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    let params = manifest(&session, 300 * 1024 * 1024);
    let upload = client.request::<UploadBegin>(&params).await.unwrap().upload;
    let done = sessions.uploads.active.lock().unwrap()[0].drained.clone();
    let dir = session
        .upload_owner()
        .directory(&sessions.rho_home)
        .unwrap();
    let staging = dir.open(&format!(".part-{}", upload.as_str())).unwrap();
    staging.create("obstacle").unwrap();
    client
        .request::<UploadAbort>(&UploadAbortParams { upload })
        .await
        .unwrap();
    done.cancelled().await;
    assert!(client.request::<UploadBegin>(&params).await.is_err());
    let mut inventory = crate::session::uploads::Inventory::default();
    assert!(inventory.refresh(&sessions.rho_home, |n| n + 1).is_err());
    staging.rmdir("obstacle").unwrap();
    drop(staging);
    crate::session::uploads::reconcile(&sessions.rho_home).unwrap();
    assert!(dir.names().unwrap().is_empty());
}

async fn block_writer(
    batch: &Arc<Batch>,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let (locked, release) = tokio::sync::oneshot::channel();
    let (start, held) = tokio::sync::oneshot::channel();
    let blocked = Arc::clone(batch);
    let disk = tokio::task::spawn_blocking(move || {
        let _writer = blocked.writer.lock().unwrap();
        start.send(()).unwrap();
        release.blocking_recv().unwrap();
    });
    held.await.unwrap();
    (locked, disk)
}

// The catalog resolves the process-wide RHO_HOME. Give each delete test its
// own store without changing the environment of other library tests.
fn delete_host() -> Option<Arc<Sessions>> {
    const CHILD: &str = "RHO_UPLOAD_DELETE_TEST";
    let thread = std::thread::current();
    let name = thread.name().expect("named test thread");
    if std::env::var(CHILD).as_deref() == Ok(name) {
        return Some(host_in(&crate::paths::rho_dir().unwrap()));
    }
    let home = TempDir::new().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .env("RHO_HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        home.path().join("sessions").exists(),
        "delete test did not run"
    );
    None
}

fn marker(sessions: &Sessions, session: &LoadedSession) -> std::path::PathBuf {
    let owner = session.upload_owner().path(&sessions.rho_home);
    owner.with_file_name(format!(
        ".retired-{}",
        owner.file_name().unwrap().to_str().unwrap()
    ))
}

// Covers: failed upload retirement must leave the unsaved session deletable.
// Owner: daemon session deletion.
#[tokio::test]
async fn failed_retirement_keeps_the_unsaved_session_for_retry() {
    let Some(sessions) = delete_host() else {
        return;
    };
    let workspace = TempDir::new().unwrap();
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    let id = session_to_wire(session.id.clone());
    let files = client
        .upload_attachments(
            id.clone(),
            vec![File(vec![42; CHUNK as usize])],
            pending(),
            |_| {},
        )
        .await
        .unwrap();
    let path = Path::new(files[0].path.as_str());
    let marker = marker(&sessions, &session);
    fs::create_dir(&marker).unwrap();
    let delete = || {
        sessions.delete(wire::SessionDeleteParams {
            session: id.clone(),
            unless_attached: true,
            work: wire::DeleteWork::Refuse,
        })
    };
    let first = delete().await.map(|_| ()).map_err(|e| e.error_code());
    assert_eq!(first, Err(Some(ErrorCode::InternalError)));
    sessions.sweep(Duration::ZERO).await;
    sessions.sweep(Duration::ZERO).await;
    assert!(Arc::ptr_eq(&sessions.loaded()[&session.id], &session));
    assert!(session.engine.try_lock().unwrap().is_some());
    assert!(fs::read(path).unwrap() == vec![42; CHUNK as usize]);
    fs::remove_dir(marker).unwrap();
    delete().await.unwrap();
    assert!(!path.exists());
}

// Covers: an attachment-refused discard must not become startup
// evidence. A failure after eviction still belongs to that delete.
// Owner: daemon upload retirement.
#[tokio::test]
async fn discard_only_takes_effect_at_eviction() {
    let Some(sessions) = delete_host() else {
        return;
    };
    let workspace = TempDir::new().unwrap();
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    let id = session_to_wire(session.id.clone());
    let files = client
        .upload_attachments(id.clone(), vec![File(vec![42])], pending(), |_| {})
        .await
        .unwrap();
    let path = Path::new(files[0].path.as_str());
    let params = wire::SessionDeleteParams {
        session: id,
        unless_attached: true,
        work: wire::DeleteWork::Refuse,
    };
    let engine = session.engine.lock().await;
    let mut deleting = Box::pin(sessions.delete(params.clone()));
    assert!(futures_util::poll!(&mut deleting).is_pending());
    let attached = session
        .feed
        .attach(super::super::feed::ResumeFrom::default());
    drop(engine);
    assert_eq!(
        deleting.await.unwrap_err().error_code(),
        Some(ErrorCode::SessionInUse)
    );
    drop(attached);
    assert!(!marker(&sessions, &session).exists());
    assert_eq!(fs::read(path).unwrap(), [42]);

    client
        .request::<UploadBegin>(&manifest(&session, 1))
        .await
        .unwrap();
    let batch = sessions.uploads.active.lock().unwrap()[0].clone();
    let (locked, disk) = block_writer(&batch).await;
    let child = super::super::test_sessions::load_owned(
        &sessions,
        &workspace,
        super::super::Owner::Forked(session.id.clone()),
    )
    .await;
    let history = &sessions.background_history;
    history
        .load(&child.id)
        .observe(&[super::super::background_history::Sighting::new(
            wire::BackgroundWork {
                item: wire::BackgroundItem::Process {
                    id: "finished".into(),
                },
                title: "finished".into(),
                status: wire::BackgroundStatus::Completed,
                exit_code: Some(0),
            },
            std::time::Instant::now(),
        )]);
    let marker = marker(&sessions, &session);
    let mut deleting = Box::pin(sessions.delete(params.clone()));
    tokio::select! {
        result = &mut deleting => panic!("deletion did not drain the active writer: {result:?}"),
        () = batch.cancelled.cancelled() => (),
    }
    fs::create_dir(&marker).unwrap();
    locked.send(()).unwrap();
    disk.await.unwrap();
    assert_eq!(
        deleting.await.unwrap_err().error_code(),
        Some(ErrorCode::InternalError)
    );
    assert_eq!(fs::read(path).unwrap(), [42]);
    assert_eq!(history.ended(&child.id).work.len(), 1);
    fs::remove_dir(marker).unwrap();
    sessions.delete(params).await.unwrap();
    assert!(history.ended(&child.id).work.is_empty());
    assert!(!path.exists());
}

// Covers: upload I/O failure does not veto an otherwise drained restart.
// The saved owner's receipt stays valid either way.
// Owner: daemon session teardown.
#[tokio::test]
async fn retirement_failure_does_not_veto_restart_or_remove_saved_files() {
    for (denied, defer) in [(false, false), (true, false), (false, true)] {
        let home = TempDir::new().unwrap();
        let workspace = TempDir::new().unwrap();
        let sessions = host(home.path());
        let client = connect(&sessions).await;
        let unsaved = load(&sessions, &workspace, Load::Unsaved).await;
        let saved = load(&sessions, &workspace, Load::Saved).await;
        let mut paths = Vec::new();
        for session in [&saved, &unsaved] {
            let files = client
                .upload_attachments(
                    session_to_wire(session.id.clone()),
                    vec![File(vec![42])],
                    pending(),
                    |_| {},
                )
                .await
                .unwrap();
            paths.push(Path::new(files[0].path.as_str()).to_owned());
        }
        let obstacle = paths[1].parent().unwrap().join("obstacle");
        if defer {
            fs::create_dir(&obstacle).unwrap();
        }
        if denied {
            fs::create_dir(marker(&sessions, &unsaved)).unwrap();
        }
        assert!(sessions.stop(tokio::time::Instant::now()).await);
        if defer {
            assert!(marker(&sessions, &unsaved).is_file());
            fs::remove_dir(obstacle).unwrap();
            crate::session::uploads::reconcile(&sessions.rho_home).unwrap();
        }
        assert_eq!(fs::read(&paths[0]).unwrap(), [42]);
        assert_eq!(paths[1].exists(), denied);
    }
}

// Covers: a stalled runtime must not starve a retry after another owner's eviction.
// Owner: daemon shutdown.
#[tokio::test(start_paused = true)]
async fn shutdown_retries_pending_discards_while_other_engines_drain() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    let files = client
        .upload_attachments(
            session_to_wire(session.id.clone()),
            vec![File(vec![42])],
            pending(),
            |_| {},
        )
        .await
        .unwrap();
    let path = Path::new(files[0].path.as_str());
    let staged = sessions.stage_discard(&session).await.unwrap().unwrap();
    assert!(sessions.evict(&mut [(&session.id, &session, &mut *session.turn())]));
    sessions.record_discards(&session.id, vec![staged], std::iter::empty());
    sessions.drain_uploads(&session).await;
    let obstacle = marker(&sessions, &session);
    fs::create_dir(&obstacle).unwrap();
    assert!(sessions.retire_discarded(&session.id).await.is_err());
    assert!(path.exists());
    fs::remove_dir(obstacle).unwrap();

    let stalled = load(&sessions, &workspace, Load::Unsaved).await;
    let _engine = stalled.engine.lock().await;
    let _other_unload = sessions.unloading.read().await;
    assert!(!sessions.stop(tokio::time::Instant::now()).await);
    assert!(!path.exists());
}

// Covers: Stop must not cancel a queued first prompt when retirement is refused.
// Owner: daemon delete preflight.
#[tokio::test]
async fn retirement_precedes_stop_and_only_applies_to_upload_owners() {
    use crate::app::daemon_host::jobs::TurnRecord;
    let Some(sessions) = delete_host() else {
        return;
    };
    let workspace = TempDir::new().unwrap();
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    let client = connect(&sessions).await;
    let id = session_to_wire(session.id.clone());
    client
        .upload_attachments(id.clone(), vec![File(vec![42])], pending(), |_| {})
        .await
        .unwrap();
    fs::create_dir(marker(&sessions, &session)).unwrap();
    sessions
        .jobs
        .start_turn(
            &session.job,
            TurnRecord::starting(/*key*/ None),
            crate::caller_context::CallerContext::ROOT,
        )
        .unwrap();
    let cancel = session.turn().cancel.clone();
    tokio::select! {
        result = sessions.delete(wire::SessionDeleteParams {session: id, unless_attached: false, work: wire::DeleteWork::Stop}) => assert_eq!(result.unwrap_err().error_code(), Some(ErrorCode::InternalError)),
        () = cancel.cancelled() => panic!("refused delete cancelled the pending turn"),
    }
    assert!(!cancel.is_cancelled());
}

// Covers: users without an upload store can discard unsaved sessions.
// Owner: daemon upload ownership.
#[tokio::test]
async fn unrelated_uploads_file_does_not_block_discard() {
    let Some(sessions) = delete_host() else {
        return;
    };
    let workspace = TempDir::new().unwrap();
    let path = sessions.rho_home.join("uploads");
    fs::write(&path, [42]).unwrap();
    let session = load(&sessions, &workspace, Load::Unsaved).await;
    sessions
        .delete(wire::SessionDeleteParams {
            session: session_to_wire(session.id.clone()),
            unless_attached: true,
            work: wire::DeleteWork::Refuse,
        })
        .await
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), [42]);
}

// Covers: a refused begin cannot make an existing retirement subject to
// unsaved discard, even if a turn holds the saved engine at delete preflight.
// Owner: daemon upload ownership, not saved-store deletion.
#[tokio::test]
async fn refused_begin_does_not_claim_a_saved_owner() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let sessions = host(home.path());
    let session = load(&sessions, &workspace, Load::Saved).await;
    let client = connect(&sessions).await;
    session
        .upload_owner()
        .directory(&sessions.rho_home)
        .unwrap();
    let marker = marker(&sessions, &session);
    fs::create_dir(&marker).unwrap();
    assert!(client
        .request::<UploadBegin>(&manifest(&session, 1))
        .await
        .is_err());
    let _engine = session.engine.lock().await;
    assert!(sessions.stage_discard(&session).await.unwrap().is_none());
    assert!(marker.is_dir());
}

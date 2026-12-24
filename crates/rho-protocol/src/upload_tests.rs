use std::future::pending;

use pretty_assertions::assert_eq;
use sha2::{Digest, Sha256};

use super::*;
use crate::{UploadError, UploadService, UploadSource};

fn batch() -> UploadId {
    UploadId::try_from("01234567-89ab-cdef-0123-456789abcdef".to_owned()).unwrap()
}

struct Source {
    bytes: u64,
    contents: &'static [u8],
}

impl UploadSource for Source {
    type Reader = &'static [u8];
    fn descriptor(&self) -> UploadFile {
        UploadFile {
            bytes: self.bytes,
            extension: Some("pdf".into()),
        }
    }
    async fn open(self) -> std::io::Result<Self::Reader> {
        Ok(self.contents)
    }
}

#[derive(Default)]
struct Receiver {
    begin_error: Option<serde_json::Value>,
    capacity: Option<Arc<tokio::sync::Semaphore>>,
    pending_owner: Mutex<Option<crate::ConnectionId>>,
    abort_callers: Mutex<Vec<crate::ConnectionId>>,
    hold_begin: bool,
    begun: Notify,
    release: Notify,
    aborted: Notify,
    bad_offset: bool,
    oversized_result: bool,
    duplicate_uri: bool,
    deliveries: Mutex<Vec<UploadWriteParams>>,
    finished: Mutex<Vec<UploadDigest>>,
}

impl Receiver {
    fn end_batch(&self, caller: &Caller) {
        let mut owner = self.pending_owner.lock().unwrap();
        if *owner == Some(caller.connection) {
            *owner = None;
        }
    }
}

impl crate::SettingsService for Receiver {}

impl Service for Receiver {
    hosts_no_sessions!();
    nobody_uses_it!();
    async fn status(&self) -> DaemonStatus {
        test_status()
    }
    async fn stop(&self) {}
    fn features(&self) -> BTreeSet<DaemonFeature> {
        BTreeSet::from([DaemonFeature::SessionUploads])
    }
    fn host(&self) -> &impl HostService {
        self
    }
}

impl HostService for Receiver {
    fn uploads(&self) -> &impl UploadService {
        self
    }
}

impl UploadService for Receiver {
    fn try_admit(&self) -> Result<impl Send + 'static, UploadLimit> {
        self.capacity
            .clone()
            .map(|slots| slots.try_acquire_owned())
            .transpose()
            .map_err(|_| UploadLimit::Exceeded {
                name: UploadBudget::ActiveOperations,
                asked: 2,
                limit: 1,
            })
    }

    async fn begin(
        &self,
        caller: Caller,
        _: UploadBeginParams,
    ) -> Result<UploadBeginResponse, RpcError> {
        if let Some(data) = &self.begin_error {
            return Err(
                RpcError::new(ErrorCode::InvalidParams, "private-value").with_data(data.clone())
            );
        }
        self.begun.notify_one();
        if self.hold_begin {
            self.release.notified().await;
        }
        let mut owner = self.pending_owner.lock().unwrap();
        if owner.is_some() {
            return Err(UploadLimit::Exceeded {
                name: UploadBudget::ActiveBatches,
                asked: 2,
                limit: 1,
            }
            .into());
        }
        *owner = Some(caller.connection);
        Ok(UploadBeginResponse {
            upload: batch(),
            max_chunk_bytes: 2,
        })
    }

    async fn write(
        &self,
        _: Caller,
        p: UploadWriteParams,
    ) -> Result<UploadWriteResponse, RpcError> {
        let next_offset = p.offset + p.data.as_bytes().len() as u64 + u64::from(self.bad_offset);
        self.deliveries.lock().unwrap().push(p);
        Ok(UploadWriteResponse { next_offset })
    }

    async fn finish(
        &self,
        caller: Caller,
        p: UploadFinishParams,
    ) -> Result<UploadFinishResponse, RpcError> {
        self.end_batch(&caller);
        *self.finished.lock().unwrap() = p.sha256;
        if self.oversized_result {
            return Ok(UploadFinishResponse {
                files: vec![UploadedAttachment {
                    path: HostPath::new("/a"),
                    uri: "x".repeat(UPLOAD_BODY_MAX_BYTES),
                    bytes: 0,
                }],
            });
        }
        if self.duplicate_uri {
            return Ok(UploadFinishResponse {
                files: [r"C:\a\b", r"C:\a/b"]
                    .map(|path| UploadedAttachment::new(HostPath::new(path), 0).unwrap())
                    .into(),
            });
        }
        Ok(UploadFinishResponse {
            files: vec![
                UploadedAttachment::new(HostPath::new("/a b/é.pdf"), 3).unwrap(),
                UploadedAttachment::new(HostPath::new("/a b/2.pdf"), 0).unwrap(),
                UploadedAttachment::new(HostPath::new(r"C:\a b\3.pdf"), 1).unwrap(),
            ],
        })
    }

    fn abort(&self, caller: Caller, p: UploadAbortParams) -> Result<UploadAbortResponse, RpcError> {
        assert_eq!(p.upload, batch());
        self.end_batch(&caller);
        self.abort_callers.lock().unwrap().push(caller.connection);
        self.aborted.notify_one();
        Ok(UploadAbortResponse {})
    }
}

async fn connect(service: Arc<impl Service + 'static>) -> Client {
    let (client, server) = duplex(64 * 1024);
    tokio::spawn(async move {
        serve_connection(server, &test_info(), service, pending())
            .await
            .unwrap()
    });
    let hello = crate::ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    });
    Client::handshake(client, hello).await.unwrap().0
}

// Covers: no drift across chunks or empty slots; the daemon's path flavor wins.
// Owner: typed protocol client and service.
#[tokio::test]
async fn upload_orders_files_chunks_digests_and_acknowledgements() {
    let host = Arc::new(Receiver::default());
    let client = connect(host.clone()).await;
    let inputs: [&[u8]; 3] = [&[0, 255, 1], &[], &[2]];
    let sources = inputs
        .map(|contents| Source {
            bytes: contents.len() as u64,
            contents,
        })
        .into();
    let mut progress = vec![];
    let files = client
        .upload_attachments(SessionId::new("s"), sources, pending(), |p| {
            progress.push((p.file, p.acknowledged))
        })
        .await
        .unwrap();
    assert_eq!(progress, [(0, 0), (0, 2), (0, 3), (1, 0), (2, 0), (2, 1)]);
    let deliveries = host.deliveries.lock().unwrap();
    assert_eq!(
        deliveries
            .iter()
            .map(|p| (p.file, p.offset, p.data.as_bytes().len()))
            .collect::<Vec<_>>(),
        [(0, 0, 2), (0, 2, 1), (2, 0, 1)]
    );
    assert!(deliveries
        .iter()
        .flat_map(|p| p.data.as_bytes())
        .eq(inputs.iter().copied().flatten()));
    assert_eq!(
        *host.finished.lock().unwrap(),
        inputs.map(|input| UploadDigest::from(<[u8; 32]>::from(Sha256::digest(input))))
    );
    assert_eq!(
        files.iter().map(|f| f.uri.as_str()).collect::<Vec<_>>(),
        [
            "file:///a%20b/%C3%A9.pdf",
            "file:///a%20b/2.pdf",
            "file:///C:/a%20b/3.pdf"
        ]
    );
}

// Covers: drop and cancellation before a late begin don't leak reservations;
// an overlapping request is refused without queuing or blocking the reader.
// Owner: protocol connection.
#[tokio::test]
async fn cancelled_upload_drains_begin_and_aborts_on_the_same_connection() {
    for drop_future in [true, false] {
        let host = Arc::new(Receiver {
            hold_begin: true,
            ..Receiver::default()
        });
        let client = connect(host.clone()).await;
        let cancel = Notify::new();
        let file = Source {
            bytes: 0,
            contents: &[],
        };
        let mut upload = Box::pin(client.upload_attachments(
            SessionId::new("s"),
            vec![file],
            cancel.notified(),
            |_| {},
        ));
        tokio::select! {
            result = &mut upload => panic!("early result {result:?}"),
            () = host.begun.notified() => {}
        }
        let overlap = tokio::time::timeout(
            RESPONSE_DEADLINE,
            client.request::<UploadFinish>(&UploadFinishParams {
                upload: batch(),
                sha256: vec![UploadDigest::from([0; 32])],
            }),
        )
        .await
        .expect("overlapping upload is refused, not queued");
        assert!(matches!(
            UploadError::from(overlap.unwrap_err()),
            UploadError::Limit(UploadLimit::Exceeded {
                name: UploadBudget::OutstandingOperations,
                asked: 2,
                limit: 1
            })
        ));
        // Consume the refused finish's abort before testing the late begin.
        tokio::time::timeout(RESPONSE_DEADLINE, host.aborted.notified())
            .await
            .unwrap();
        if drop_future {
            drop(upload);
        } else {
            cancel.notify_one();
            assert!(matches!(upload.await, Err(UploadError::Cancelled)));
        }
        host.release.notify_one();
        tokio::time::timeout(RESPONSE_DEADLINE, host.aborted.notified())
            .await
            .unwrap();
        assert!(host.finished.lock().unwrap().is_empty());
    }
}

// Covers: changed inputs and wrong receipts must not authorize dispatch.
// Owner: protocol client.
#[tokio::test]
async fn failed_upload_never_returns_a_partial_batch() {
    for (bytes, bad_offset) in [(2, false), (0, false), (1, true), (1, false)] {
        let host = Arc::new(Receiver {
            bad_offset,
            ..Receiver::default()
        });
        let client = connect(host.clone()).await;
        let failure = client
            .upload_attachments(
                SessionId::new("s"),
                vec![Source {
                    bytes,
                    contents: &[1],
                }],
                pending(),
                |_| {},
            )
            .await
            .unwrap_err();
        if bytes == 1 {
            assert!(matches!(failure, UploadError::InvalidResponse));
        } else {
            assert!(matches!(failure, UploadError::Source { file: 0 }));
        }
        tokio::time::timeout(RESPONSE_DEADLINE, host.aborted.notified())
            .await
            .unwrap();
        assert_eq!(
            host.finished.lock().unwrap().is_empty(),
            bad_offset || bytes != 1
        );
    }
}

// Covers: older services stay closed even to a client bypassing discovery.
// Owner: protocol capability negotiation.
#[tokio::test]
async fn upload_requires_explicit_support() {
    let client = connect(Arc::new(FakeService::costing(UNUSED))).await;
    let file = Source {
        bytes: 0,
        contents: &[],
    };
    let manifest = UploadBeginParams {
        session: SessionId::new("s"),
        files: vec![file.descriptor()],
    };
    assert!(matches!(
        client
            .upload_attachments(manifest.session.clone(), vec![file], pending(), |_| {})
            .await,
        Err(UploadError::Unsupported)
    ));
    assert_eq!(
        client
            .request::<UploadBegin>(&manifest)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::MethodNotFound)
    );
}

// Covers: actual largest compact write fits one frame; diagnostics don't echo it.
// Owner: protocol framing.
#[tokio::test]
async fn upload_frame_and_redaction() {
    let chunk = UploadWriteParams {
        upload: batch(),
        file: u32::MAX,
        offset: u64::MAX,
        data: UploadChunk::new(vec![255; UPLOAD_CHUNK_MAX_BYTES as usize]).unwrap(),
    };
    let message = Message::Request(crate::Request {
        id: RequestId::Number(i64::MIN),
        method: HOST_UPLOAD_WRITE.into(),
        params: Some(serde_json::to_value(&chunk).unwrap()),
    });
    assert!(!format!("{chunk:?} {message:?}").contains("////"));
    let notification = crate::Notification {
        method: HOST_UPLOAD_FINISH.into(),
        params: Some(serde_json::json!({"sha256":[UploadDigest::from([0;32])]})),
    };
    assert!(!format!("{notification:?}").contains("00000000"));
    let mut wire = Vec::new();
    crate::MessageWriter::new(&mut wire)
        .write(&message)
        .await
        .unwrap();
    assert_eq!(wire.len() - 1, UPLOAD_BODY_MAX_BYTES + 193);
    assert!(wire.len() - 1 <= crate::MAX_LINE_BYTES);
}

// Covers: rejecting a string request ID must free only the sender's pending batch.
// Owner: protocol connection.
#[tokio::test]
async fn invalid_upload_request_id_releases_the_callers_batch() {
    use serde_json::json;

    async fn reject(peer: &mut Peer, method: &str, params: serde_json::Value) {
        peer.send(json!({"jsonrpc":"2.0","id":"text","method":method,"params":params}).to_string())
            .await;
        assert_eq!(
            peer.read().await,
            Some(Seen::Response((
                Some(RequestId::String("text".into())),
                Err(Some(ErrorCode::InvalidRequest))
            )))
        );
    }

    let capacity = Arc::new(tokio::sync::Semaphore::new(1));
    let host = Arc::new(Receiver {
        capacity: Some(capacity.clone()),
        ..Receiver::default()
    });
    let mut owner = Peer::connect(host.clone());
    let mut other = Peer::connect(host.clone());
    for peer in [&mut owner, &mut other] {
        peer.send(device_hello(1, "phone")).await;
        assert_eq!(peer.read().await, Some(answered(1)));
    }
    let begin = |id| {
        request_with_params(
            id,
            HOST_UPLOAD_BEGIN,
            json!({"session":"s","files":[{"bytes":1}]}),
        )
    };
    owner.send(begin(2)).await;
    assert_eq!(owner.read().await, Some(answered(2)));

    let write = json!({"upload":batch(),"file":0,"offset":0,"data":"AA=="});
    let finish = json!({"upload":batch(),"sha256":[UploadDigest::from([0;32])]});
    reject(&mut other, HOST_UPLOAD_WRITE, write.clone()).await;
    for (method, params) in [
        (HOST_UPLOAD_BEGIN, json!({ "upload": batch() })),
        (HOST_UPLOAD_ABORT, json!({ "upload": batch() })),
        (
            HOST_UPLOAD_WRITE,
            json!({ "upload": format!("{}x", batch().as_str()) }),
        ),
    ] {
        reject(&mut owner, method, params).await;
    }
    owner.send(begin(3)).await;
    assert_eq!(
        owner.read().await,
        Some(Seen::Response((
            Some(RequestId::Number(3)),
            Err(Some(ErrorCode::InvalidParams))
        )))
    );
    for (id, method, params) in [
        (4, HOST_UPLOAD_WRITE, write),
        (5, HOST_UPLOAD_FINISH, finish),
    ] {
        let held = capacity.try_acquire().unwrap();
        reject(&mut owner, method, params).await;
        drop(held);
        owner.send(begin(id)).await;
        assert_eq!(owner.read().await, Some(answered(id)));
    }
    assert!(host.deliveries.lock().unwrap().is_empty());
    assert!(host.finished.lock().unwrap().is_empty());
}

// Covers: malformed writes invalidate only the caller's batch and never echo
// payloads in diagnostics. Owner: protocol host dispatch.
#[tokio::test]
async fn malformed_uploads_never_reach_the_writer() {
    use serde_json::json;
    let host = Arc::new(Receiver::default());
    let mut peer = Peer::connect(host.clone());
    peer.send(device_hello(1, "phone")).await;
    assert_eq!(peer.read().await, Some(answered(1)));
    peer.send(request_with_params(
        2,
        HOST_UPLOAD_BEGIN,
        json!({"session":"s","files":[[1,"pdf"]]}),
    ))
    .await;
    assert_eq!(
        peer.read().await,
        Some(Seen::Response((
            Some(RequestId::Number(2)),
            Err(Some(ErrorCode::InvalidParams))
        )))
    );
    assert!(!upload_object(&json!({"files":[["/a","file:///a",1]]})));
    for params in [
        json!({"upload":batch(),"file":0,"offset":0,"data":""}),
        json!({"upload":batch(),"file":0,"offset":0,"data":"AB=="}),
        json!({"upload":batch(),"file":0,"offset":0,"data":"AA"}),
        json!({"upload":batch(),"file":0,"offset":u64::MAX,"data":"AA=="}),
        json!({"upload":batch(),"file":"private-value","offset":0,"data":"AA=="}),
    ] {
        peer.send(request_with_params(2, HOST_UPLOAD_WRITE, params))
            .await;
        let line = peer.reader.read_line().await.unwrap().unwrap();
        assert!(!String::from_utf8_lossy(&line).contains("private-value"));
        let Message::Response(response) = Message::parse(&line).unwrap() else {
            panic!("not a response")
        };
        assert_eq!(
            response.outcome.unwrap_err().error_code(),
            Some(ErrorCode::InvalidParams)
        );
        tokio::time::timeout(RESPONSE_DEADLINE, host.aborted.notified())
            .await
            .unwrap();
    }
    assert!(host.deliveries.lock().unwrap().is_empty());
}

// Covers: the last admissible digest list fits the same wire budget as
// the manifest; an independent finish must not bypass that limit.
// Owner: upload wire validation.
#[test]
fn upload_finish_budget_tracks_serialized_size() {
    let mut finish = UploadFinishParams {
        upload: batch(),
        sha256: vec![UploadDigest::from([0; 32]); UPLOAD_MAX_FILES],
    };
    assert!(serde_json::to_vec(&finish).unwrap().len() <= UPLOAD_BODY_MAX_BYTES);
    finish.sha256.push(UploadDigest::from([0; 32]));
    assert!(serde_json::to_vec(&finish).unwrap().len() > UPLOAD_BODY_MAX_BYTES);
    assert!(matches!(
        finish.validate(),
        Err(UploadLimit::Exceeded {
            name: UploadBudget::Files,
            ..
        })
    ));
}

// Covers: an over-budget body can still fit a line; its refusal must carry
// the numeric limit without echoing the input. Owner: upload RPC boundaries.
#[tokio::test]
async fn upload_budget_failures_survive_rpc_redaction() {
    let host = Arc::new(Receiver {
        oversized_result: true,
        ..Receiver::default()
    });
    let client = connect(host).await;
    let failure = client
        .upload_attachments(
            SessionId::new("s"),
            vec![Source {
                bytes: 0,
                contents: &[],
            }],
            pending(),
            |_| {},
        )
        .await
        .unwrap_err();
    assert!(
        matches!(failure,UploadError::Limit(UploadLimit::Exceeded { name: UploadBudget::BodyBytes, asked, limit }) if asked > limit && limit == UPLOAD_BODY_MAX_BYTES as u64)
    );

    let mut peer = Peer::connect(Arc::new(Receiver::default()));
    peer.send(device_hello(1, "phone")).await;
    assert_eq!(peer.read().await, Some(answered(1)));
    let asked = UPLOAD_BODY_MAX_BYTES + 4;
    let params =
        serde_json::json!({"upload":batch(), "file":0, "offset":0, "data":"A".repeat(asked)});
    peer.send(request_with_params(2, HOST_UPLOAD_WRITE, params))
        .await;
    let line = peer.reader.read_line().await.unwrap().unwrap();
    let Message::Response(response) = Message::parse(&line).unwrap() else {
        panic!("not a response")
    };
    let error = response.outcome.unwrap_err();
    assert_eq!(
        error.data,
        Some(serde_json::json!(UploadLimit::Exceeded {
            name: UploadBudget::BodyBytes,
            asked: asked as u64,
            limit: UPLOAD_BODY_MAX_BYTES as u64
        }))
    );
}

// Covers: two differently spelled paths must not name the same resource.
// Owner: upload client receipt validation.
#[tokio::test]
async fn upload_rejects_duplicate_windows_uris() {
    let client = connect(Arc::new(Receiver {
        duplicate_uri: true,
        ..Receiver::default()
    }))
    .await;
    let files = [0, 1].map(|_| Source {
        bytes: 0,
        contents: &[],
    });
    let result = client
        .upload_attachments(SessionId::new("s"), files.into(), pending(), |_| {})
        .await;
    assert!(matches!(result, Err(UploadError::InvalidResponse)));
}

// Covers: cancellation signalled by the last EOF check must precede even
// an eager background open of the next source. Owner: upload client.
#[tokio::test]
async fn upload_cancel_at_eof_does_not_open_the_next_file() {
    struct Eager(Option<Arc<Notify>>);
    impl UploadSource for Eager {
        type Reader = Self;
        fn descriptor(&self) -> UploadFile {
            UploadFile {
                bytes: 0,
                extension: None,
            }
        }
        fn open(self) -> impl Future<Output = std::io::Result<Self>> + Send {
            assert!(self.0.is_some(), "opened next file after cancel");
            std::future::ready(Ok(self))
        }
    }
    impl AsyncRead for Eager {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            self.0.as_ref().unwrap().notify_one();
            std::task::Poll::Ready(Ok(()))
        }
    }
    let client = connect(Arc::new(Receiver::default())).await;
    let cancel = Arc::new(Notify::new());
    let sources = vec![Eager(Some(cancel.clone())), Eager(None)];
    let result = client
        .upload_attachments(SessionId::new("s"), sources, cancel.notified(), |_| {})
        .await;
    assert!(matches!(result, Err(UploadError::Cancelled)));
}

#[path = "upload_admission_tests.rs"]
mod admission;

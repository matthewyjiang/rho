use pretty_assertions::assert_eq;

use super::*;
use crate::{server_effect::Effect, server_in_flight::InFlight};

// Covers: only known names and full-width counts survive a remote rejection.
// Owner: typed protocol client.
#[tokio::test]
async fn upload_storage_diagnostic() {
    let asked = u64::MAX;
    let limit = u64::from(u32::MAX) + 1;
    for (wire, expected) in [
        ("storage_bytes", Some(UploadBudget::StorageBytes)),
        ("session_bytes", Some(UploadBudget::SessionBytes)),
        ("active_batches", Some(UploadBudget::ActiveBatches)),
        ("private-value", None),
    ] {
        let data = serde_json::json!({"exceeded":{"name":wire,"asked":asked,"limit":limit}});
        let slots = Arc::new(tokio::sync::Semaphore::new(1));
        let host = Arc::new(Receiver {
            begin_error: Some(data),
            capacity: Some(slots.clone()),
            ..Receiver::default()
        });
        let client = connect(host).await;
        let err = client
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
        assert!(!format!("{err:?} {err}").contains("private-value"));
        assert_eq!(slots.available_permits(), 1);
        let actual = match err {
            UploadError::Limit(limit) => Some(limit),
            UploadError::Rejected(Some(ErrorCode::InvalidParams)) => None,
            other => panic!("unexpected error: {other:?}"),
        };
        assert_eq!(
            actual,
            expected.map(|name| UploadLimit::Exceeded { name, asked, limit })
        );
    }
}

// Covers: a second connection cannot bypass a held operation or block abort.
// Owner: protocol service admission.
#[tokio::test]
async fn upload_admission_across_connections() {
    let host = Arc::new(Receiver {
        hold_begin: true,
        capacity: Some(Arc::new(tokio::sync::Semaphore::new(1))),
        ..Receiver::default()
    });
    let first = connect(host.clone()).await;
    let second = connect(host.clone()).await;
    let manifest = UploadBeginParams {
        session: SessionId::new("s"),
        files: vec![UploadFile {
            bytes: 1,
            extension: None,
        }],
    };
    let mut begin = Box::pin(first.request::<UploadBegin>(&manifest));
    tokio::select! {
        _ = &mut begin => panic!("unexpected reply"),
        () = host.begun.notified() => {}
    }
    let write = UploadWriteParams {
        upload: batch(),
        file: 0,
        offset: 0,
        data: UploadChunk::new(vec![1]).unwrap(),
    };
    let finish = UploadFinishParams {
        upload: batch(),
        sha256: vec![UploadDigest::from([0; 32])],
    };
    tokio::time::timeout(RESPONSE_DEADLINE, async {
        for error in [
            second.request::<UploadWrite>(&write).await.unwrap_err(),
            second.request::<UploadFinish>(&finish).await.unwrap_err(),
        ] {
            assert!(matches!(
                UploadError::from(error),
                UploadError::Limit(UploadLimit::Exceeded {
                    name: UploadBudget::ActiveOperations,
                    asked: 2,
                    limit: 1
                })
            ));
        }
        let abort = UploadAbortParams { upload: batch() };
        second.request::<UploadAbort>(&abort).await.unwrap();
        first.request::<UploadAbort>(&abort).await.unwrap();
    })
    .await
    .expect("refuse immediately and process abort even under load");
    let callers = host.abort_callers.lock().unwrap().clone();
    let [write_caller, finish_caller, other, owner] = callers.as_slice() else {
        panic!("missing abort")
    };
    assert_ne!(other, owner);
    assert_eq!((write_caller, finish_caller), (other, other));
    assert!(host.deliveries.lock().unwrap().is_empty());
    assert!(host.finished.lock().unwrap().is_empty());
    host.release.notify_one();
    begin.await.unwrap();
    assert_eq!(
        second
            .request::<UploadWrite>(&write)
            .await
            .unwrap()
            .next_offset,
        1
    );
}

// Covers: rejected frames never occupy a task or enter the base64 decoder.
// Owner: upload dispatch at the reader boundary.
#[tokio::test]
async fn upload_refuses_before_spawn_and_decode() {
    use crate::{
        server_outbox::{Outbox, Outgoing, Responder},
        server_upload::{UploadCall, Uploads},
    };
    let slots = Arc::new(tokio::sync::Semaphore::new(1));
    let held = slots.clone().try_acquire_owned().unwrap();
    let host = Arc::new(Receiver {
        capacity: Some(slots.clone()),
        ..Receiver::default()
    });
    let caller = Caller::new(
        crate::ConnectionId::new(1),
        ClientInfo {
            name: "test".into(),
            version: "0".into(),
        },
    );
    let (tx, mut rx) = Outbox::new();
    let mut calls = tokio::task::JoinSet::new();
    let uploads = Uploads::default();
    let dispatch = |calls: &mut _| {
        uploads.dispatch(
            UploadCall::Write,
            serde_json::json!({"upload":batch(),"file":0,"offset":0,"data":"private-value"}),
            caller.clone(),
            Responder::new(
                RequestId::Number(1),
                &tx,
                jsonrpc::CompressionContext::Shared,
                Arc::<InFlight>::default().track("upload".into(), Effect::Changes),
            ),
            host.clone(),
            calls,
        )
    };
    dispatch(&mut calls);
    assert!(calls.is_empty());
    let mut refusal = || {
        let Outgoing::Response(answer) = rx.try_recv().unwrap() else {
            panic!("missing refusal")
        };
        let Ok(Message::Response(reply)) = Message::parse(&answer.line) else {
            panic!("not a response")
        };
        let error = reply.outcome.unwrap_err();
        assert_eq!(error.error_code(), Some(ErrorCode::InvalidParams));
        assert!(!error.message.contains("private-value"));
        error.data
    };
    assert_eq!(
        refusal(),
        Some(serde_json::json!({"exceeded":{"name":"active_operations","asked":2,"limit":1}}))
    );
    drop(held);
    dispatch(&mut calls);
    calls.join_next().await.unwrap().unwrap();
    assert_eq!(refusal(), None);
    assert_eq!(slots.available_permits(), 1);
}

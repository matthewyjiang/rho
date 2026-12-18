use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionExportBegin, SessionExportClose, SessionExportRead},
    ClientError, ErrorCode, SessionExportBeginParams, SessionExportCloseParams,
    SessionExportReadParams, SessionWorkspaceDigest, TranscriptFormat, TranscriptReceipt,
};
use sha2::{Digest, Sha256};

use super::sessions::{settled_job, Sandbox};

// Covers: the desktop download is the selected session's saved conversation,
// and neither another connection nor a stale workspace can claim it.
// Owner: daemon transcript download.
#[tokio::test]
async fn download_is_bound_to_the_connection_and_exact_workspace() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    sandbox
        .prompt_text(&client, &session, "bound transcript")
        .await
        .unwrap();
    let job = settled_job(&sandbox, &client, &session).await;
    let mut params = SessionExportBeginParams {
        session,
        workspace_sha256: SessionWorkspaceDigest::of("not the workspace"),
        format: TranscriptFormat::Markdown,
        include_images: true,
        include_tools: false,
        include_timestamps: false,
    };
    let stale = client.request::<SessionExportBegin>(&params).await.unwrap();
    let result = client
        .request::<SessionExportRead>(&SessionExportReadParams {
            transfer: stale.transfer,
            offset: 0,
        })
        .await;
    assert!(
        matches!(result, Err(ClientError::Rpc { error, .. }) if error.error_code() == Some(ErrorCode::SessionNotFound))
    );
    params.workspace_sha256 = SessionWorkspaceDigest::of(job.workspace.to_str().unwrap());
    let transfer = client
        .request::<SessionExportBegin>(&params)
        .await
        .unwrap()
        .transfer;
    let other = sandbox.connect().await;
    let mut read = SessionExportReadParams {
        transfer,
        offset: 0,
    };
    assert!(
        matches!(other.request::<SessionExportRead>(&read).await, Err(ClientError::Rpc { error, .. }) if error.error_code() == Some(ErrorCode::SessionExportFailed))
    );
    other
        .request::<SessionExportClose>(&SessionExportCloseParams { transfer })
        .await
        .unwrap();
    let mut bytes = Vec::new();
    let receipt = loop {
        let chunk = client.request::<SessionExportRead>(&read).await.unwrap();
        assert_eq!((chunk.transfer, chunk.offset), (transfer, read.offset));
        bytes.extend_from_slice(chunk.data.as_bytes());
        read.offset = bytes.len() as u64;
        if let Some(receipt) = chunk.complete {
            break receipt;
        }
        assert!(!chunk.data.as_bytes().is_empty());
    };
    assert_eq!(
        receipt,
        TranscriptReceipt {
            bytes: bytes.len() as u64,
            sha256: Sha256::digest(&bytes).into()
        }
    );
    assert!(std::str::from_utf8(&bytes)
        .unwrap()
        .contains("bound transcript"));
}

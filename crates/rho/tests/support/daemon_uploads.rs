//! Session attachments through a paired bridge and the production host.
use super::sessions::{answer, blue, first_request, is_state, settled_job, Follower, Sandbox};
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionDelete, SessionPrompt, SessionSteerQueried, UploadBegin},
    Client, ContentBlock, DaemonFeature, DeleteWork, ErrorCode, JobState, PromptAuthor,
    SessionDeleteParams, SessionEvent, SessionPromptParams, SessionSteerParams, SessionSteerQuery,
    TurnId, UploadBeginParams, UploadFile, UploadSource,
};
use sha2::{Digest, Sha256};
use std::{fs, future::pending, io::Cursor, path::Path};

struct Source(Vec<u8>);
impl UploadSource for Source {
    type Reader = Cursor<Vec<u8>>;
    fn descriptor(&self) -> UploadFile {
        UploadFile {
            bytes: self.0.len() as u64,
            extension: Some("bin".to_owned()),
        }
    }
    fn name(&self) -> Option<&str> {
        Some("Küste.bin")
    }
    async fn open(self) -> std::io::Result<Self::Reader> {
        Ok(Cursor::new(self.0))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn token(sandbox: &Sandbox) -> String {
    let rotated = sandbox
        .rho("fixed")
        .args(["daemon", "token", "rotate", "desk"])
        .stdout(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(rotated.status.success());
    String::from_utf8(rotated.stdout).unwrap().trim().to_owned()
}

// Covers: an authenticated bridge frontend can send a file larger than one frame without
// putting it into the conversation, and deleting the session removes it.
// Owner: daemon host and bridge integration.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paired_frontend_sends_only_session_links() {
    use super::devices::{connect_over_bridge, serve_bridge};
    let sandbox = Sandbox::new();
    let token = token(&sandbox);
    let _local = sandbox.start_titling_daemon("tool-call").await;
    let (mut bridge, address) = serve_bridge(&sandbox).await;
    let (client, _) = connect_over_bridge(&address, &token, "").await;
    deliver(&sandbox, &client).await;
    bridge.kill().await.unwrap();
}

// The pairing fixture is Unix-only. Exercise native paths over the daemon pipe.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pipe_frontend_sends_only_session_links() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_titling_daemon("tool-call").await;
    deliver(&sandbox, &client).await;
}

async fn deliver(sandbox: &Sandbox, client: &Client) {
    assert!(client
        .daemon_features()
        .contains(&DaemonFeature::SessionUploads));
    let session = sandbox.new_session(client).await;
    let (mut live, _) = Follower::attach(sandbox, &session, Vec::new(), None).await;
    let mut bytes = vec![0xa7; 16 * 1024 * 1024 + 1];
    for (index, block) in bytes.chunks_mut(8192).enumerate() {
        block[0] = index as u8;
    }
    let mut acknowledged = 0;
    let files = client
        .upload_attachments(
            session.clone(),
            vec![Source(bytes.clone()), Source(Vec::new())],
            pending(),
            |progress| {
                if progress.file == 0 {
                    acknowledged = progress.acknowledged;
                }
            },
        )
        .await
        .unwrap();
    assert_eq!(acknowledged, bytes.len() as u64);
    let [first, last] = files.as_slice() else {
        panic!("expected both files")
    };
    let path = Path::new(first.path.as_str());
    assert!(path.ends_with("Küste.bin"));
    assert!(Path::new(last.path.as_str()).ends_with("00000001.bin"));
    assert!(fs::read(path).unwrap() == bytes);
    assert!(fs::read(last.path.as_str()).unwrap().is_empty());
    let link = |file: &rho_protocol::UploadedAttachment| ContentBlock::ResourceLink {
        uri: file.uri.clone(),
        name: "attachment".to_owned(),
        description: Some(file.path.as_str().to_owned()),
    };
    let attachments = vec![
        link(first),
        ContentBlock::Resource {
            uri: "file:///note".into(),
            text: "inline-control".into(),
        },
        link(last),
    ];
    // Keep the same turn open until the steer has been staged.
    let ask = serde_json::json!({"id": "color", "name": "questionnaire", "arguments": {
        "questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}]
    }});
    let mut content = vec![ContentBlock::Text {
        text: ask.to_string(),
    }];
    content.extend(attachments.clone());
    let turn = client
        .request::<SessionPrompt>(&SessionPromptParams {
            author: PromptAuthor::Person,
            session: session.clone(),
            content,
            timeout_ms: None,
            environment: sandbox.client_environment(),
            idempotency_key: None,
            grant: None,
        })
        .await
        .unwrap()
        .turn;
    live.read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    let steer = SessionSteerQuery::new(
        SessionSteerParams {
            session: session.clone(),
            text: "compare".into(),
        },
        attachments,
    );
    let error = client
        .request::<SessionSteerQueried>(&steer.clone().with_expected_turn(TurnId::new("stale")))
        .await
        .unwrap_err();
    assert_eq!(error.error_code(), Some(ErrorCode::NotSteerable));
    assert!(path.exists());
    let receipt = client
        .request::<SessionSteerQueried>(&steer.with_expected_turn(turn))
        .await
        .unwrap();
    answer(client, &session, first_request(&live.events).id, blue())
        .await
        .unwrap();
    live.read_until(is_state(JobState::Completed)).await;
    settled_job(sandbox, client, &session).await;
    let events = live.leave().await;
    let (mut replay, _) = Follower::attach(sandbox, &session, Vec::new(), None).await;
    replay.read_until(is_state(JobState::Completed)).await;
    let replayed = replay.leave().await;
    let digest = hex::encode(Sha256::digest(&bytes));
    let records = serde_json::to_string(&sandbox.session_records(&session)).unwrap();
    for text in [
        &serde_json::to_string(&events).unwrap(),
        &serde_json::to_string(&replayed).unwrap(),
        &records,
    ] {
        // Base64 of a run of 0xa7, anywhere in the binary.
        assert!(!text.contains("p6enp6enp6enp6en") && !text.contains(&digest));
    }
    for file in &files {
        assert!(records.contains(&file.uri));
    }
    let remote = |file: &rho_protocol::UploadedAttachment| ContentBlock::Text {
        text: format!("```resource {}\n{}\n```", file.uri, file.path.as_str()),
    };
    let sent = |text| {
        vec![
            ContentBlock::Text { text },
            remote(first),
            ContentBlock::Text {
                text: "```resource file:///note\ninline-control\n```".into(),
            },
            remote(last),
        ]
    };
    let prompt = sent(ask.to_string());
    let steer = sent("compare".into());
    for history in [&events, &replayed] {
        let messages: Vec<_> = history
            .iter()
            .filter_map(|(_, event)| match event {
                SessionEvent::UserMessage { content, .. } => Some(content),
                _ => None,
            })
            .collect();
        assert!(
            messages == [&prompt, &steer],
            "unexpected prompt or steer contents"
        );
    }
    let applied: Vec<_> = events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::UserMessage { steer, .. } => Some(steer.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(applied, vec![None, Some(&receipt.id)]);
    client
        .request::<SessionDelete>(&SessionDeleteParams {
            session,
            unless_attached: false,
            work: DeleteWork::Refuse,
        })
        .await
        .unwrap();
    assert!(!path.exists());
}

// Covers: a failed staging recovery must close direct calls as well as discovery.
// Owner: daemon startup.
#[tokio::test]
async fn unavailable_storage_refuses_even_a_direct_upload() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.isolated.rho_home().join("uploads"), []).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    assert!(!client
        .daemon_features()
        .contains(&DaemonFeature::SessionUploads));
    let error = client
        .request::<UploadBegin>(&UploadBeginParams {
            session,
            files: vec![UploadFile {
                bytes: 1,
                extension: None,
            }],
        })
        .await
        .unwrap_err();
    assert_eq!(error.error_code(), Some(ErrorCode::MethodNotFound));
}

use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

// Covers: a positional close cannot cancel a transfer. A real close must
// leave the reader ready for a fresh download before acknowledging it.
// Owner: connection dispatch.
#[tokio::test]
async fn close_settles_the_pending_read_and_only_takes_named_parameters() {
    let (client, server) = duplex(64 * 1024);
    let server = tokio::spawn(async move {
        serve_connection(
            server,
            &test_info(),
            Arc::new(HostingService::default()),
            std::future::pending(),
        )
        .await
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = MessageReader::new(read);
    let id = |n| Some(RequestId::Number(n));
    let params = json!({"session": "session", "workspace_sha256": vec![0; 32], "format": "html", "include_images": true, "include_tools": false, "include_timestamps": false});
    send_lines(
        &mut write,
        &[
            hello_line(1, PROTOCOL_VERSION),
            request_with_params(
                2,
                SESSION_EXPORT_BEGIN,
                json!(["session", vec![0; 32], "html", true, false, false]),
            ),
        ],
    )
    .await;
    assert_eq!(next_outcome(&mut reader).await, Some((id(1), Ok(()))));
    let invalid = Err(Some(ErrorCode::InvalidParams));
    assert_eq!(next_outcome(&mut reader).await, Some((id(2), invalid)));
    for begin in [3, 8] {
        send_lines(
            &mut write,
            &[request_with_params(
                begin,
                SESSION_EXPORT_BEGIN,
                params.clone(),
            )],
        )
        .await;
        let line = reader.read_line().await.unwrap().unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&line).unwrap();
        let transfer = answer["result"]["transfer"].as_u64().unwrap();
        send_lines(
            &mut write,
            &[
                request_with_params(begin + 1, SESSION_EXPORT_CLOSE, json!([transfer])),
                request_with_params(begin + 2, SESSION_EXPORT_READ, json!([transfer, 0])),
                request_with_params(
                    begin + 3,
                    SESSION_EXPORT_READ,
                    json!({"transfer": transfer, "offset": 0}),
                ),
                request_with_params(
                    begin + 4,
                    SESSION_EXPORT_CLOSE,
                    json!({ "transfer": transfer }),
                ),
            ],
        )
        .await;
        assert_eq!(
            next_outcome(&mut reader).await,
            Some((id(begin + 1), invalid))
        );
        assert_eq!(
            next_outcome(&mut reader).await,
            Some((id(begin + 2), invalid))
        );
        let line = tokio::time::timeout(RESPONSE_DEADLINE, reader.read_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let cancelled: serde_json::Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(
            (&cancelled["id"], &cancelled["error"]["data"]["kind"]),
            (&json!(begin + 3), &json!("interrupted"))
        );
        assert_eq!(
            next_outcome(&mut reader).await,
            Some((id(begin + 4), Ok(())))
        );
    }
    write.shutdown().await.unwrap();
    server.await.unwrap().unwrap();
}

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;
use crate::credentials::MemoryCredentialStore;

fn kimi_code() -> &'static ProviderLimits {
    let mut all = ProviderLimits::all().iter();
    all.find(|limits| limits.provider.name == "kimi-code")
        .unwrap()
}

// Covers: the request goes out without the sign-in, or a refused one that
// can't be renewed is taken for an answer or asked again
// Owner: provider limits request
#[tokio::test]
async fn limits_are_asked_with_the_providers_own_sign_in() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let limits = ProviderLimits {
        url: format!("http://{}/usages", listener.local_addr().unwrap()).leak(),
        ..*kimi_code()
    };
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let reply = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}";
        stream.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&request[..read]).to_ascii_lowercase()
    });
    let store = Arc::new(MemoryCredentialStore::default());
    assert!(limits.login(store.clone()).unwrap().is_none());
    let saved = json!({"access_token": "access-token"}).to_string();
    store
        .set_secret("provider:kimi-code:tokens", &saved)
        .unwrap();
    let login = limits.login(store).unwrap().unwrap();
    let response = limits
        .request(&crate::reqwest_client(), &login)
        .await
        .unwrap();
    assert!(response.status().is_success());
    let request = server.await.unwrap();
    assert!(request.contains("authorization: bearer access-token"));
    assert!(request.contains("accept: application/json"));
}

// Covers: a function that doesn't end, runs programs or gives anything but
// bars holds up /limits or reaches the view
// Owner: provider limits function
#[tokio::test]
async fn a_function_gives_bars_or_an_error() {
    for (body, fine) in [
        ("return [bar(window = 60, left = 0.5), None]", true),
        ("return [bar(window = 60, left = \"half\")]", false),
        (
            "return [bar(window = 60, left = 0.5, color = \"red\")]",
            false,
        ),
        ("return \"nonsense\"", false),
        ("run([\"true\"])", false),
        ("return [i for i in range(1000000000)]", false),
    ] {
        let source = format!("extension(name = \"x\")\ndef read(answer):\n    {body}\n").leak();
        let limits = ProviderLimits {
            read: "read",
            file: ("x.star", source),
            ..*kimi_code()
        };
        let bars = limits.bars(json!({})).await;
        assert_eq!(bars.is_ok(), fine, "{body}: {bars:?}");
    }
}

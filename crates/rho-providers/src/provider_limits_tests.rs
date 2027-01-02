use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;
use crate::{
    auth::account_token::{AccountAuthManager, AccountSignIn, AccountTokenSource},
    credentials::{AccountTokens, MemoryCredentialStore},
};

fn kimi_code() -> &'static ProviderLimits {
    let mut all = ProviderLimits::all().iter();
    all.find(|limits| limits.provider.name == "kimi-code")
        .unwrap()
}

// Covers: the request goes out without the saved sign-in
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

// Covers: a refused sign-in isn't renewed, or one that can't be is asked again
// Owner: provider limits request
#[tokio::test]
async fn a_refused_sign_in_is_renewed_once_if_it_can_be() {
    for (source, asked) in [
        (
            AccountTokenSource::Store,
            vec!["get /usages old", "post /token", "get /usages new"],
        ),
        (AccountTokenSource::Env, vec!["get /usages old"]),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let sign_in: &AccountSignIn = Box::leak(Box::new(AccountSignIn {
            name: "Example",
            id: "kimi-oauth",
            env_var: "EXAMPLE_ACCESS_TOKEN",
            account: "provider:example:tokens",
            missing_message: "missing example",
            client_id: "example-client",
            device_url: "",
            token_url: format!("{address}/token").leak(),
            key: None,
        }));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        // Takes the new token, refuses the old one and trades it.
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
                let (said, status, body) = if request.starts_with("post /token") {
                    let tokens =
                        r#"{"access_token":"new","refresh_token":"new","expires_in":3600}"#;
                    ("post /token", "200 OK", tokens)
                } else if request.contains("authorization: bearer new") {
                    ("get /usages new", "200 OK", "{}")
                } else {
                    ("get /usages old", "401 Unauthorized", "{}")
                };
                log.lock().unwrap().push(said);
                let length = body.len();
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {length}\r\nconnection: close\r\n\r\n{body}"
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let store = Arc::new(MemoryCredentialStore::default());
        let old = json!({"access_token": "old", "refresh_token": "old"});
        let tokens: AccountTokens = serde_json::from_value(old).unwrap();
        sign_in.save(store.as_ref(), &tokens).unwrap();
        let auth = AccountAuthManager::from_tokens(sign_in, store, source, tokens);
        let limits = ProviderLimits {
            url: format!("{address}/usages").leak(),
            ..*kimi_code()
        };

        let login = LimitsLogin(CompatibleAuth::Account(auth));
        let response = limits.request(&crate::reqwest_client(), &login).await;

        let answered = response.unwrap().status().is_success();
        assert_eq!(answered, source == AccountTokenSource::Store);
        assert_eq!(*seen.lock().unwrap(), asked);
        server.abort();
    }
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
            read: ProviderFunction {
                name: "read",
                file: ("x.star", source),
            },
            ..*kimi_code()
        };
        let bars = limits.bars(json!({})).await;
        assert_eq!(bars.is_ok(), fine, "{body}: {bars:?}");
    }
}

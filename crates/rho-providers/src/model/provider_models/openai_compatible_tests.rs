use reqwest::Url;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::fetch;
use crate::{
    auth::account_token::AccountSignIn,
    credentials::{CredentialStore as _, MemoryCredentialStore},
    model::{provider_models::ProviderModel, ReasoningCapabilities},
    provider::{self, AuthMode, ProviderAuthKind},
};

// Covers: model discovery remints once after HTTP 401 even when the key is not near expiry
// Owner: Meta model discovery
#[tokio::test]
async fn meta_model_discovery_remints_once_after_unauthorized() {
    let models = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let models_addr = models.local_addr().unwrap();
    let mint = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mint_addr = mint.local_addr().unwrap();

    let models_server = tokio::spawn(async move {
        for (expected, status, body) in [
            ("llm|old", "401 Unauthorized", r#"{"detail":"expired"}"#),
            (
                "llm|fresh",
                "200 OK",
                r#"{"data":[{"id":"muse-spark-1.2"}]}"#,
            ),
        ] {
            let (mut stream, _) = models.accept().await.unwrap();
            let mut request = vec![0; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
            assert!(
                request.contains(&format!("authorization: bearer {expected}")),
                "{request}"
            );
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let mint_server = tokio::spawn(async move {
        let (mut stream, _) = mint.accept().await.unwrap();
        let mut request = vec![0; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
        assert!(
            request.contains("authorization: bearer identity-token"),
            "{request}"
        );
        let body = r#"{"api_key":"LLM|fresh"}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let store = MemoryCredentialStore::default();
    let saved = r#"{"identity_token":"identity-token","api_key":"LLM|old","api_key_expires_at_unix":99999999999}"#;
    store.set_secret("provider:meta:muse", saved).unwrap();
    let muse = AccountSignIn::find("meta-muse").unwrap();
    let sign_in = AccountSignIn {
        key: muse
            .key
            .map(|key| key.at(format!("http://{mint_addr}/muse-code/key"))),
        ..*muse
    };
    let descriptor = provider::provider_descriptor("meta").unwrap();
    let auth = AuthMode {
        auth_kind: ProviderAuthKind::Account(Box::leak(Box::new(sign_in))),
        ..descriptor.auth_mode("meta-muse").unwrap()
    };

    let models = fetch(
        descriptor,
        auth,
        &Url::parse(&format!("http://{models_addr}")).unwrap(),
        &store,
    )
    .await
    .unwrap()
    .into_iter()
    .map(|record| record.model)
    .collect::<Vec<_>>();

    pretty_assertions::assert_eq!(
        models,
        vec![ProviderModel {
            provider: "meta".into(),
            model: "muse-spark-1.2".into(),
            display_name: "muse-spark-1.2".into(),
            context_window: None,
            max_output_tokens: None,
            reasoning_capabilities: ReasoningCapabilities::Unknown,
        }]
    );
    pretty_assertions::assert_eq!(
        muse.saved_tokens(&store).unwrap().unwrap().access_token,
        "LLM|fresh"
    );
    models_server.await.unwrap();
    mint_server.await.unwrap();
}

// Covers: a Copilot sign-in that Rho 3 saved doesn't work any more, its models
// are asked for at another address than the one its plan has, or Rho 3 can't
// use the sign-in afterwards
// Owner: trade of an account's token for a key
#[tokio::test]
async fn a_copilot_sign_in_of_rho_3_lists_the_models_of_its_plan() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let plan = format!("{base}/plan");
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        for body in [
            format!(
                r#"{{"token":"traded","expires_at":99999999999,"endpoints":{{"api":"{plan}"}}}}"#
            ),
            r#"{"data":[{"id":"gpt-4.1"}]}"#.to_owned(),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
            requests.push(String::from_utf8_lossy(&request[..read]).to_ascii_lowercase());
        }
        requests
    });
    let store = MemoryCredentialStore::default();
    let account = "provider:github-copilot:tokens";
    let saved = r#"{"github_access_token":"github","copilot_token":"old","copilot_expires_at_unix":99999999999}"#;
    store.set_secret(account, saved).unwrap();
    let copilot = AccountSignIn::find("github-copilot").unwrap();
    let sign_in = AccountSignIn {
        key: copilot.key.map(|key| key.at(format!("{base}/token"))),
        ..*copilot
    };
    let descriptor = provider::provider_descriptor("github-copilot").unwrap();
    let auth = AuthMode {
        auth_kind: ProviderAuthKind::Account(Box::leak(Box::new(sign_in))),
        ..descriptor.auth_mode("github-copilot").unwrap()
    };
    let own = Url::parse(descriptor.runtime.default_api_base().unwrap()).unwrap();
    let models = fetch(descriptor, auth, &own, &store).await.unwrap();
    assert_eq!(models[0].model.model, "gpt-4.1");
    let requests = server.await.unwrap();
    assert!(requests[0].starts_with("get /token "), "{}", requests[0]);
    assert!(requests[0].contains("authorization: token github\r\n"));
    assert!(
        requests[1].starts_with("get /plan/models "),
        "{}",
        requests[1]
    );
    assert!(requests[1].contains("authorization: bearer traded\r\n"));
    assert!(requests[1].contains("copilot-integration-id: vscode-chat\r\n"));
    let saved: serde_json::Value =
        serde_json::from_str(&store.get_secret(account).unwrap().unwrap()).unwrap();
    assert_eq!(saved["github_access_token"], "github");
}

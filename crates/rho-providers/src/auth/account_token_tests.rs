use super::*;
use crate::credentials::{CredentialError, CredentialResult, MemoryCredentialStore};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn tokens(expires_in: Option<u64>, expires_at_unix: Option<i64>) -> AccountTokens {
    AccountTokens {
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        expires_at_unix,
        scope: String::new(),
        token_type: "Bearer".into(),
        expires_in,
    }
}

#[test]
fn refresh_threshold_is_half_lifetime_with_five_minute_minimum() {
    let now = now_unix();
    for (case, expires_in, expires_at, expected) in [
        ("half of one hour", 3_600, now + 1_000, true),
        ("minimum keeps fresh", 600, now + 400, false),
        ("minimum marks expiring", 600, now + 200, true),
    ] {
        let tokens = tokens(Some(expires_in), Some(expires_at));
        assert_eq!(token_is_expiring(&tokens), expected, "{case}");
    }
    assert!(
        !token_is_expiring(&tokens(None, None)),
        "no expiration never refreshes"
    );
}

/// Holds a sign-in and cannot save a new one.
struct Unsavable(MemoryCredentialStore);

impl CredentialStore for Unsavable {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.0.get_secret(account)
    }
    fn set_secret(&self, _: &str, _: &str) -> CredentialResult<()> {
        Err(CredentialError::StoreUnavailable("locked".into()))
    }
    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.0.delete_secret(account)
    }
}

// Covers: an early renewal that the provider can't do for now stops a turn whose
// token still works, or a failure that needs the person stays hidden.
// Owner: account token renewal
#[tokio::test]
async fn only_a_passing_failure_of_an_early_renewal_keeps_the_token() {
    const DOWN: (&str, &str) = ("400 Bad Request", r#"{"error":"server_error"}"#);
    const REFUSED: (&str, &str) = ("400 Bad Request", r#"{"error":"invalid_grant"}"#);
    const RENEWED: (&str, &str) = (
        "200 OK",
        r#"{"access_token":"new","refresh_token":"new","expires_in":3600}"#,
    );
    let now = now_unix();
    for (case, (status, body), signed_in, expires_at, works) in [
        ("still valid", DOWN, true, now + 1_000, true),
        ("expired", DOWN, true, now - 1, false),
        ("refused", REFUSED, true, now + 1_000, false),
        ("signed out", DOWN, false, now + 1_000, false),
        ("not saved", RENEWED, true, now + 1_000, false),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let sign_in: &AccountSignIn = Box::leak(Box::new(AccountSignIn {
            name: "Example",
            id: "kimi-oauth",
            env_var: "EXAMPLE_ACCESS_TOKEN",
            account: "provider:example:tokens",
            missing_message: "missing example",
            expired_message: "expired example",
            client_id: "example-client",
            device_url: "",
            token_url: url.leak(),
            key: None,
        }));
        // None of these replies is retried, so the test waits for no clock.
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.read(&mut [0; 4096]).await.unwrap();
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let store = Unsavable(MemoryCredentialStore::default());
        let mut tokens = tokens(Some(3_600), Some(expires_at));
        if signed_in {
            sign_in.save(&store.0, &tokens).unwrap();
        }
        let renewed = ensure_fresh(&crate::reqwest_client(), &store, sign_in, &mut tokens).await;
        assert_eq!(renewed.is_ok(), works, "{case}: {renewed:?}");
        server.abort();
    }
}

// Covers: an empty variable hides the saved sign-in
// Owner: account tokens
#[test]
fn a_blank_variable_leaves_the_saved_sign_in() {
    struct Blank(MemoryCredentialStore);
    impl CredentialStore for Blank {
        fn environment_variable(&self, _: &str) -> Option<String> {
            Some("  ".into())
        }
        fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
            self.0.get_secret(account)
        }
        fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
            self.0.set_secret(account, secret)
        }
        fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
            self.0.delete_secret(account)
        }
    }
    let store = Blank(MemoryCredentialStore::default());
    let sign_in = AccountSignIn::find("kimi-oauth").unwrap();
    let saved = tokens(None, None);
    sign_in.save(&store, &saved).unwrap();
    assert_eq!(
        sign_in.tokens(&store).unwrap(),
        Some((AccountTokenSource::Store, saved))
    );
}

// Covers: an account's key isn't exchanged again once it has run out, or a Muse
// sign-in is saved where or how Rho 3 doesn't find it
// Owner: account token renewal
#[tokio::test]
async fn a_key_that_ran_out_is_exchanged_again_and_saved_as_rho_3_reads_it() {
    let muse = AccountSignIn::find("meta-muse").unwrap();
    for (status, body, renewed) in [
        ("200 OK", r#"{"api_key":"fresh"}"#, Some("fresh")),
        ("429 Too Many Requests", "", None),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let key = AccountKey {
            url: format!("http://{}/key", listener.local_addr().unwrap()),
            headers: muse.key.unwrap().headers.clone(),
            lasts: 86_400,
        };
        let sign_in: &AccountSignIn = Box::leak(Box::new(AccountSignIn {
            key: Some(Box::leak(Box::new(key))),
            ..*muse
        }));
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request[..read]).to_ascii_lowercase()
        });
        let store = MemoryCredentialStore::default();
        let old = r#"{"identity_token":"identity","api_key":"old","api_key_expires_at_unix":1}"#;
        store.set_secret("provider:meta:muse", old).unwrap();
        let mut tokens = sign_in.saved_tokens(&store).unwrap().unwrap();
        let client = crate::reqwest_client();
        let result = ensure_fresh(&client, &store, sign_in, &mut tokens).await;
        let request = server.await.unwrap();
        assert!(
            request.contains("authorization: bearer identity"),
            "{request}"
        );
        assert!(request.contains("x-api-version: 1.0.0"), "{request}");
        let saved = store.get_secret("provider:meta:muse").unwrap().unwrap();
        let Some(renewed) = renewed else {
            let error = result.unwrap_err();
            let limited = ProviderReportedErrorKind::RateLimit;
            assert!(
                matches!(&error, ModelError::ProviderReported { kind, .. } if *kind == limited),
                "{error}"
            );
            assert_eq!(saved, old);
            continue;
        };
        result.unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&saved).unwrap(),
            serde_json::json!({
                "identity_token": "identity",
                "api_key": renewed,
                "api_key_expires_at_unix": tokens.expires_at_unix.unwrap(),
            })
        );
    }
}

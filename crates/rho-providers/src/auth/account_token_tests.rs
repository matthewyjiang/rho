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
            client_id: "example-client",
            device_url: "",
            token_url: url.leak(),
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

use super::*;
use crate::credentials::{save_codex_tokens, FileCredentialStore, MemoryCredentialStore};
use pretty_assertions::assert_eq;
use tokio::{io::AsyncWriteExt, net::TcpListener};

/// Answers every request to `/<status>/<code>` with that status and OAuth
/// error code.
async fn token_endpoint() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut stream = stream;
                let raw = super::super::http_test_support::read_http_request(&mut stream).await;
                let request = String::from_utf8_lossy(&raw);
                let route = request.split_whitespace().nth(1).unwrap();
                let (status, code) = route[1..].split_once('/').unwrap();
                let body = serde_json::json!({ "error": code }).to_string();
                let reply = format!(
                    "HTTP/1.1 {status} Test\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    base
}

// Covers: a refresh token the endpoint refuses (expired or revoked) must read
// as missing credentials, the error hosts answer with a sign-in prompt, while
// a malformed request, an endpoint outage, or a proxy block stays an HTTP
// failure.
// Owner: Codex OAuth refresh, over real HTTP.
#[tokio::test]
async fn refused_refresh_grants_report_missing_credentials() {
    let base = token_endpoint().await;
    let client = crate::reqwest_client_builder().build().unwrap();
    let previous = CodexTokens {
        access_token: "access".into(),
        refresh_token: Some("refresh".into()),
        id_token: None,
        account_id: None,
    };
    let store = MemoryCredentialStore::default();
    save_codex_tokens(&store, &previous).unwrap();
    let missing = crate::model::registry::missing_credentials_error("codex").to_string();
    for (status, code, refused) in [
        (400, "invalid_grant", true),
        (400, "invalid_request", false),
        (401, "refresh_token_expired", true),
        (403, "forbidden", false),
        (503, "unavailable", false),
    ] {
        let error = refresh_codex_token_at(
            &client,
            &store,
            "refresh",
            CodexAuthSource::Store,
            &previous,
            &format!("{base}/{status}/{code}"),
        )
        .await
        .expect_err("refresh fails");
        let reported =
            matches!(&error, ModelError::MissingCredentials(_)).then(|| error.to_string());
        assert_eq!(
            reported,
            refused.then(|| missing.clone()),
            "HTTP {status} {code}"
        );
    }
}

fn old() -> CodexTokens {
    CodexTokens {
        access_token: "old".into(),
        refresh_token: Some("once".into()),
        account_id: None,
        id_token: Some("identity".into()),
    }
}

fn session(home: &tempfile::TempDir) -> Arc<dyn CredentialStore> {
    Arc::new(FileCredentialStore::with_rho_home(home.path()).unwrap())
}

async fn renew(store: Arc<dyn CredentialStore>, url: String) -> Result<String, ModelError> {
    renew_codex(
        crate::reqwest_client(),
        store,
        "once".into(),
        CodexAuthSource::Store,
        old(),
        url,
    )
    .await
    .map(|tokens| tokens.access_token)
}

// The first request spends the grant. Hold its reply until the test releases it.
async fn one_use(
    access: &'static str,
) -> (
    String,
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (accepted, waiting) = tokio::sync::oneshot::channel();
    let (release, reply) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut first = Some((accepted, reply));
        while let Ok((mut stream, _)) = listener.accept().await {
            let raw = super::super::http_test_support::read_http_request(&mut stream).await;
            assert!(String::from_utf8_lossy(&raw).contains("refresh_token=once"));
            let (status, body) = if let Some((accepted, reply)) = first.take() {
                accepted.send(()).unwrap();
                reply.await.unwrap();
                (
                    200,
                    serde_json::json!({"access_token":access,"refresh_token":"next","account_id":"resolved"}),
                )
            } else {
                (400, serde_json::json!({"error":"invalid_grant"}))
            };
            let response = format!(
                "HTTP/1.1 {status} Test\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.to_string().len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    (url, waiting, release)
}

// Covers: two sessions must not spend a rotating grant twice, even if the first
// stops waiting. A separate store with identical contents must proceed alone.
// Owner: Codex renewal across independently opened credential stores.
#[tokio::test]
async fn overlapping_codex_renewals_keep_the_next_grant() {
    for cancel in [false, true] {
        let home = tempfile::tempdir().unwrap();
        save_codex_tokens(session(&home).as_ref(), &old()).unwrap();
        let (url, accepted, release) = one_use("fresh").await;
        let mut first = Box::pin(renew(session(&home), url.clone()));
        tokio::select! { _ = &mut first => panic!("missing renewal"), r = accepted => r.unwrap() }
        let mut other = Box::pin(renew(session(&home), url));
        assert!(futures_util::poll!(&mut other).is_pending());
        let independent = tempfile::tempdir().unwrap();
        save_codex_tokens(session(&independent).as_ref(), &old()).unwrap();
        let (url, accepted, allow) = one_use("independent").await;
        allow.send(()).unwrap();
        let independent = renew(session(&independent), url);
        let (result, started) = tokio::join!(independent, accepted);
        started.unwrap();
        assert_eq!(result.unwrap(), "independent");
        if cancel {
            drop(first);
            release.send(()).unwrap();
        } else {
            release.send(()).unwrap();
            assert_eq!(first.await.unwrap(), "fresh");
        }
        assert_eq!(other.await.unwrap(), "fresh");
        assert_eq!(
            load_codex_tokens(session(&home).as_ref()).unwrap(),
            Some(CodexTokens {
                access_token: "fresh".into(),
                refresh_token: Some("next".into()),
                account_id: Some("resolved".into()),
                ..old()
            })
        );
    }
}

// Covers: a separate process has spent the grant but hasn't saved its replacement.
// Owner: Codex renewal through the file store and turn error boundary.
#[tokio::test]
async fn cross_process_codex_renewal() {
    const PORT: &str = "RHO_TEST_RENEWAL_PORT";
    if let Ok(port) = std::env::var(PORT) {
        let url = format!("http://127.0.0.1:{}", port.parse::<u16>().unwrap());
        crate::auth::set_renewal_process_kind("daemon");
        let store = Arc::new(FileCredentialStore::open().unwrap());
        assert_eq!(renew(store, url).await.unwrap(), "fresh");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    save_codex_tokens(session(&home).as_ref(), &old()).unwrap();
    let (url, accepted, release) = one_use("fresh").await;
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .arg("cross_process_codex_renewal")
        .env("HOME", home.path())
        .env("RHO_HOME", home.path())
        .env(PORT, url.rsplit_once(':').unwrap().1)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::select! { r = child.wait() => panic!("holder exited: {r:?}"), r = accepted => r.unwrap() }
    let duplicate = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", duplicate.local_addr().unwrap());
    let store = session(&home);
    let client = crate::reqwest_client();
    let previous = old();
    let waiter = || {
        refresh_codex_token_at(
            &client,
            store.as_ref(),
            "once",
            CodexAuthSource::Store,
            &previous,
            &endpoint,
        )
    };
    tokio::time::pause();
    let error = tokio::select! {
        _ = duplicate.accept() => panic!("sent the spent grant"),
        r = crate::auth::renewal::wait_for_turn(waiter()) => r.unwrap_err(),
    };
    let public = crate::providers::sdk_contract::provider_error_from_model_error(error);
    assert!(public.is_retryable());
    assert!(
        public.message().contains(&child.id().unwrap().to_string()),
        "{public:?}"
    );
    assert!(public.message().contains("daemon"));
    let error = tokio::select! {
        _ = duplicate.accept() => panic!("sent the spent grant on lock timeout"),
        r = waiter() => r.unwrap_err(),
    };
    tokio::time::resume();
    let public = crate::providers::sdk_contract::provider_error_from_model_error(error);
    assert!(public.is_retryable() && public.message().contains("45"));
    let mut retry = Box::pin(waiter());
    assert!(futures_util::poll!(&mut retry).is_pending());
    release.send(()).unwrap();
    assert!(child.wait().await.unwrap().success());
    assert_eq!(retry.await.unwrap().access_token, "fresh");
}

// Covers: shutdown with no caller left must save a spent grant's replacement.
// Owner: provider renewal lifetime.
#[tokio::test]
async fn shutdown_saves_the_rotated_grant_after_cancellation() {
    let home = tempfile::tempdir().unwrap();
    save_codex_tokens(session(&home).as_ref(), &old()).unwrap();
    let (url, accepted, release) = one_use("fresh").await;
    let mut caller = Box::pin(renew(session(&home), url));
    tokio::select! { _ = &mut caller => panic!("missing renewal"), r = accepted => r.unwrap() }
    drop(caller);
    let mut saves = Box::pin(crate::auth::renewal::wait_for_saves());
    assert!(futures_util::poll!(&mut saves).is_pending());
    release.send(()).unwrap();
    saves.await;
    let saved = load_codex_tokens(session(&home).as_ref()).unwrap().unwrap();
    assert_eq!(saved.refresh_token.as_deref(), Some("next"));
}

// Covers: the turn times out, but its retry still gets the one-use grant's reply.
// Owner: provider renewal wait and public error mapping.
#[tokio::test]
async fn slow_codex_renewal_survives_the_turn_deadline() {
    use std::time::Duration;
    use tokio::time::{advance, pause, resume};

    let home = tempfile::tempdir().unwrap();
    save_codex_tokens(session(&home).as_ref(), &old()).unwrap();
    let (url, accepted, release) = one_use("fresh").await;
    let mut first = Box::pin(renew(session(&home), url.clone()));
    tokio::select! { _ = &mut first => panic!("missing renewal"), r = accepted => r.unwrap() }
    pause();
    // Auto-advance is disabled while the renewal holds a blocking worker.
    // Tokio rounds a timer up to its next millisecond, so 30 seconds alone can fall short.
    advance(Duration::from_millis(30_001)).await;
    let error = futures_util::FutureExt::now_or_never(first)
        .expect("turn still waiting after 30 seconds")
        .unwrap_err();
    resume();
    let error = crate::providers::sdk_contract::provider_error_from_model_error(error);
    assert_eq!(error.kind(), rho_sdk::ProviderErrorKind::Timeout);
    assert!(error.is_retryable());
    assert!(error.message().contains("30"));

    let mut retry = Box::pin(renew(session(&home), url));
    assert!(futures_util::poll!(&mut retry).is_pending());
    release.send(()).unwrap();
    assert_eq!(retry.await.unwrap(), "fresh");
}

// Covers: a retry belongs to the account that sent the original request.
// Owner: Codex renewal after a second login.
#[tokio::test]
async fn a_replacement_login_cannot_take_over_a_codex_retry() {
    let store = MemoryCredentialStore::default();
    for account_id in [None, Some("first".into())] {
        let previous = CodexTokens {
            account_id,
            ..old()
        };
        save_codex_tokens(
            &store,
            &CodexTokens {
                account_id: Some("second".into()),
                id_token: Some("another identity".into()),
                refresh_token: Some("another grant".into()),
                ..old()
            },
        )
        .unwrap();
        let result = refresh_codex_token_at(
            &crate::reqwest_client(),
            &store,
            "once",
            CodexAuthSource::Store,
            &previous,
            "http://127.0.0.1:0",
        )
        .await;
        assert!(matches!(result, Err(ModelError::SignIn(_))));
    }
}

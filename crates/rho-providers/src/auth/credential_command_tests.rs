use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::UNIX_EPOCH,
};

use pretty_assertions::assert_eq;

use super::*;

const SECRET: &str = "s3cret-value";

/// Answers each run with the next of `answers`, the last one again once
/// they run out, and counts the runs.
struct Scripted {
    key: Vec<String>,
    answers: Vec<&'static str>,
    runs: AtomicUsize,
}

impl Scripted {
    fn new(key: &str, answers: &[&'static str]) -> Arc<Self> {
        Arc::new(Self {
            key: vec![key.to_owned()],
            answers: answers.to_vec(),
            runs: AtomicUsize::new(0),
        })
    }

    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}

impl CredentialCommand for Scripted {
    fn key(&self) -> &[String] {
        &self.key
    }

    fn run(&self) -> BoxFuture<'_, Result<Vec<u8>, String>> {
        let run = self.runs.fetch_add(1, Ordering::SeqCst);
        let answer = self.answers[run.min(self.answers.len() - 1)];
        Box::pin(async move { Ok(answer.as_bytes().to_vec()) })
    }
}

// Covers: an answer must become a token, or be refused with an error, and
// neither the error nor `Debug` may quote it.
// Owner: credential command answer reader.
#[test]
fn an_answer_becomes_a_token_or_is_refused_without_quoting_it() {
    let bearer = format!(r#"{{"token": " {SECRET} "}}"#);
    let expiring = format!(r#"{{"token": "{SECRET}", "expires_at": "2026-12-23T18:00:00Z"}}"#);
    let headers = format!(r#"{{"headers": {{"X-Api-Key": "{SECRET}"}}}}"#);
    let bad_expiry = format!(r#"{{"token": "{SECRET}", "expires_at": "{SECRET}"}}"#);
    let unknown = format!(r#"{{"token": "{SECRET}", "{SECRET}": 1}}"#);
    let control = format!(r#"{{"token": "{SECRET}\n{SECRET}"}}"#);
    let not_one = "it printed something other than one JSON object of `token` and `expires_at`";
    let unsendable = "its `token` is empty or holds a character a header can't";
    let cases: Vec<(&str, &str, Result<&str, &str>)> = vec![
        ("token", &bearer, Ok(SECRET)),
        ("token with expiry", &expiring, Ok(SECRET)),
        ("empty token", r#"{"token": " "}"#, Err(unsendable)),
        ("control character", &control, Err(unsendable)),
        (
            "no token",
            r#"{"expires_at": "2026-12-23T18:00:00Z"}"#,
            Err(not_one),
        ),
        ("headers", &headers, Err(not_one)),
        (
            "bad expiry",
            &bad_expiry,
            Err("its `expires_at` is not an RFC 3339 time"),
        ),
        ("unknown field", &unknown, Err(not_one)),
        ("not JSON", SECRET, Err(not_one)),
    ];
    for (case, stdout, expected) in cases {
        let parsed = IssuedCredential::parse(stdout.as_bytes());
        if let Ok(issued) = &parsed {
            assert!(
                !format!("{issued:?}").contains(SECRET),
                "{case}: Debug shows the token"
            );
        }
        assert_eq!(
            parsed
                .as_ref()
                .map(|issued| issued.token())
                .map_err(|why| *why),
            expected,
            "{case}"
        );
    }
}

// Covers: the command must run again only near `expires_at` or once per
// refusal, never once per request.
// Owner: credential command cache.
#[tokio::test]
async fn a_credential_runs_again_only_when_it_expires_or_is_refused() {
    let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
    // 1_800_000_000 is 2027-01-15T08:00:00Z.
    let expiring = r#"{"token": "first", "expires_at": "2027-01-15T08:00:00Z"}"#;
    let command = Scripted::new(
        "expiring",
        &[expiring, r#"{"token": "second"}"#, r#"{"token": "third"}"#],
    );
    let auth = CommandAuth::new("vllm", "https://vllm.example/v1", command.clone());

    let first = auth.current_at(at(1_799_990_000)).await.unwrap();
    let again = auth.current_at(at(1_799_999_000)).await.unwrap();
    assert!(Arc::ptr_eq(&first, &again), "a fresh credential is reused");
    assert_eq!(command.runs(), 1);

    let second = auth.current_at(at(1_799_999_980)).await.unwrap();
    assert_eq!(second.token(), "second");
    assert_eq!(
        command.runs(),
        2,
        "within the margin of expires_at it runs again"
    );

    let without_expiry = auth.current_at(at(1_900_000_000)).await.unwrap();
    assert!(
        Arc::ptr_eq(&second, &without_expiry),
        "no expires_at keeps it until refused"
    );

    let third = auth.refresh(&second).await.unwrap();
    assert_eq!(command.runs(), 3, "a refusal runs it once");
    let late = auth.refresh(&second).await.unwrap();
    assert!(
        Arc::ptr_eq(&third, &late),
        "a second refusal of the old one reuses the new one"
    );
    assert_eq!(command.runs(), 3);
}

// Covers: a config reload must keep the cached credential only while the
// command and the host's `base_url` are unchanged, so a moved host never
// gets the old host's token.
// Owner: credential command registry.
#[tokio::test]
async fn a_reload_keeps_the_cache_only_for_the_same_command_and_host() {
    let provider = "credential-command-reload-test";
    let (here, there) = ("https://here.example/v1", "https://there.example/v1");
    let answer = r#"{"token": "kept"}"#;
    let run_current = || async {
        credential_command(provider)
            .unwrap()
            .current()
            .await
            .unwrap();
    };
    let kept = Scripted::new("same", &[answer]);
    register_credential_command(provider, here, kept.clone());
    run_current().await;

    register_credential_command(provider, here, Scripted::new("same", &[answer]));
    run_current().await;
    assert_eq!(
        kept.runs(),
        1,
        "the same command and host keep the credential"
    );

    let moved = Scripted::new("same", &[answer]);
    register_credential_command(provider, there, moved.clone());
    run_current().await;
    assert_eq!(
        (kept.runs(), moved.runs()),
        (1, 1),
        "another base_url starts over"
    );

    let replaced = Scripted::new("other", &[answer]);
    register_credential_command(provider, there, replaced.clone());
    run_current().await;
    assert_eq!(
        (moved.runs(), replaced.runs()),
        (1, 1),
        "another command starts over"
    );
}

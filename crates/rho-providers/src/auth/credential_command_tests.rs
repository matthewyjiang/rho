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

    fn run(&self) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        let run = self.runs.fetch_add(1, Ordering::SeqCst);
        let answer = self.answers[run.min(self.answers.len() - 1)];
        Box::pin(async move { Ok(answer.as_bytes().to_vec()) })
    }
}

/// Header names and values, in order.
type Sent = Vec<(String, String)>;

fn sent(issued: &IssuedCredential) -> Sent {
    issued
        .headers()
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_str().unwrap().to_owned()))
        .collect()
}

// Covers: an answer must become sensitive headers, or be refused with an
// error and a `Debug` that never quote it.
// Owner: credential command answer reader.
#[test]
fn an_answer_becomes_headers_or_is_refused_without_quoting_it() {
    let bearer = format!(r#"{{"token": " {SECRET} "}}"#);
    let named = format!(r#"{{"headers": {{"X-Api-Key": "{SECRET}", "X-Team": "a"}}}}"#);
    let expiring = format!(r#"{{"token": "{SECRET}", "expires_at": "2026-12-23T18:00:00Z"}}"#);
    let both = format!(r#"{{"token": "{SECRET}", "headers": {{"X-Api-Key": "{SECRET}"}}}}"#);
    let reserved = format!(r#"{{"headers": {{"Host": "{SECRET}"}}}}"#);
    let bad_expiry = format!(r#"{{"token": "{SECRET}", "expires_at": "{SECRET}"}}"#);
    let unknown = format!(r#"{{"token": "{SECRET}", "{SECRET}": 1}}"#);
    let control = format!(r#"{{"headers": {{"X-Api-Key": "{SECRET}\n"}}}}"#);
    let too_many = format!(
        r#"{{"headers": {{{}}}}}"#,
        (0..17)
            .map(|n| format!(r#""X-{n}": "{SECRET}""#))
            .collect::<Vec<_>>()
            .join(",")
    );
    let bearer_header = vec![("authorization".to_owned(), format!("Bearer {SECRET}"))];
    let cases: Vec<(&str, &str, Result<Sent, &str>)> = vec![
        ("token", &bearer, Ok(bearer_header.clone())),
        (
            "headers",
            &named,
            Ok(vec![
                ("x-api-key".to_owned(), SECRET.to_owned()),
                ("x-team".to_owned(), "a".to_owned()),
            ]),
        ),
        ("token with expiry", &expiring, Ok(bearer_header)),
        ("empty token", r#"{"token": " "}"#, Err("its `token` is empty or holds a character a header can't")),
        ("both", &both, Err("it printed both `token` and `headers`")),
        ("neither", r#"{"expires_at": "2026-12-23T18:00:00Z"}"#, Err("it printed neither `token` nor `headers`")),
        ("no headers", r#"{"headers": {}}"#, Err("its `headers` must set 1 to 16 headers")),
        ("too many headers", &too_many, Err("its `headers` must set 1 to 16 headers")),
        ("reserved header", &reserved, Err("its `headers` set one rho writes itself, such as Host or Content-Type")),
        ("control character", &control, Err("a value in its `headers` holds a character a header can't")),
        ("bad expiry", &bad_expiry, Err("its `expires_at` is not an RFC 3339 time")),
        ("unknown field", &unknown, Err("it printed something other than one JSON object of `token` or `headers`, and `expires_at`")),
        ("not JSON", SECRET, Err("it printed something other than one JSON object of `token` or `headers`, and `expires_at`")),
    ];
    for (case, stdout, expected) in cases {
        let parsed = IssuedCredential::parse(stdout.as_bytes());
        if let Ok(issued) = &parsed {
            assert!(
                !format!("{issued:?}").contains(SECRET),
                "{case}: Debug shows the value"
            );
            assert!(
                issued.headers().values().all(HeaderValue::is_sensitive),
                "{case}"
            );
        }
        assert_eq!(
            parsed.as_ref().map(sent).map_err(|why| *why),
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
    let auth = CommandAuth::new("vllm", command.clone());

    let first = auth.current_at(at(1_799_990_000)).await.unwrap();
    let again = auth.current_at(at(1_799_999_000)).await.unwrap();
    assert!(Arc::ptr_eq(&first, &again), "a fresh credential is reused");
    assert_eq!(command.runs(), 1);

    let second = auth.current_at(at(1_799_999_980)).await.unwrap();
    assert_eq!(
        sent(&second),
        vec![("authorization".to_owned(), "Bearer second".to_owned())]
    );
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
// command is unchanged.
// Owner: credential command registry.
#[tokio::test]
async fn a_reload_keeps_the_cache_only_for_the_same_command() {
    let provider = "credential-command-reload-test";
    let answer = r#"{"token": "kept"}"#;
    let kept = Scripted::new("same", &[answer]);
    register_credential_command(provider, kept.clone());
    credential_command(provider)
        .unwrap()
        .current()
        .await
        .unwrap();

    register_credential_command(provider, Scripted::new("same", &[answer]));
    credential_command(provider)
        .unwrap()
        .current()
        .await
        .unwrap();
    assert_eq!(
        kept.runs(),
        1,
        "the same key keeps the first command and its credential"
    );

    let replaced = Scripted::new("other", &[answer]);
    register_credential_command(provider, replaced.clone());
    credential_command(provider)
        .unwrap()
        .current()
        .await
        .unwrap();
    assert_eq!(
        (kept.runs(), replaced.runs()),
        (1, 1),
        "another key starts over"
    );
}

use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

#[test]
fn backs_off_only_while_throttled() {
    let cases = [
        (1, true, None, Some(Duration::from_secs(1))),
        (2, true, None, Some(Duration::from_secs(2))),
        (3, true, None, Some(Duration::from_secs(4))),
        (MAX_ATTEMPTS, true, None, None),
        (
            1,
            true,
            Some(Duration::from_secs(7)),
            Some(Duration::from_secs(7)),
        ),
        (
            1,
            true,
            Some(Duration::from_secs(600)),
            Some(Duration::from_secs(20)),
        ),
        (1, false, Some(Duration::from_secs(7)), None),
    ];
    for (attempt, throttled, retry_after, expected) in cases {
        assert_eq!(
            throttle_delay(attempt, throttled, retry_after),
            expected,
            "attempt {attempt}, throttled {throttled}, retry-after {retry_after:?}"
        );
    }
}

#[test]
fn lists_active_profiles_that_serve_anthropic_models() {
    let summaries: Vec<ProfileSummary> = serde_json::from_value(json!([
        {
            "inferenceProfileId": "us.anthropic.claude-bedrock-test-b-v1:0",
            "inferenceProfileName": "US Claude B",
            "status": "ACTIVE",
            "type": "SYSTEM_DEFINED"
        },
        {
            "inferenceProfileId": "us.anthropic.claude-bedrock-test-a-v1:0",
            "inferenceProfileName": "US Claude A",
            "type": "SYSTEM_DEFINED"
        },
        {
            "inferenceProfileId": "us.anthropic.claude-bedrock-test-c-v1:0",
            "status": "INACTIVE",
            "type": "SYSTEM_DEFINED"
        },
        {
            "inferenceProfileId": "us.meta.llama-test-v1:0",
            "status": "ACTIVE",
            "type": "SYSTEM_DEFINED"
        },
        {
            "inferenceProfileId": "abc123",
            "inferenceProfileName": "team claude",
            "inferenceProfileArn": "arn:aws:bedrock:us-west-2:111122223333:application-inference-profile/abc123",
            "models": [{"modelArn": "arn:aws:bedrock:us-west-2::foundation-model/anthropic.claude-bedrock-test-d-v1:0"}],
            "status": "ACTIVE",
            "type": "APPLICATION"
        },
        {
            "inferenceProfileId": "def456",
            "inferenceProfileArn": "arn:aws:bedrock:us-west-2:111122223333:application-inference-profile/def456",
            "models": [{"modelArn": "arn:aws:bedrock:us-west-2::foundation-model/meta.llama-test-v1:0"}],
            "status": "ACTIVE",
            "type": "APPLICATION"
        }
    ]))
    .unwrap();
    let listed = records_from_profiles("aws-bedrock", summaries)
        .into_iter()
        .map(|record| (record.model.model, record.model.display_name))
        .collect::<Vec<_>>();
    assert_eq!(
        listed,
        [
            (
                "arn:aws:bedrock:us-west-2:111122223333:application-inference-profile/abc123",
                "team claude",
            ),
            ("us.anthropic.claude-bedrock-test-a-v1:0", "US Claude A"),
            ("us.anthropic.claude-bedrock-test-b-v1:0", "US Claude B"),
        ]
        .map(|(model, name)| (model.to_owned(), name.to_owned()))
    );
}

/// A store with `secrets` saved and `env` as its party's environment.
struct TestStore {
    saved: crate::credentials::MemoryCredentialStore,
    env: Vec<(&'static str, &'static str)>,
}

impl CredentialStore for TestStore {
    fn get_secret(&self, account: &str) -> crate::credentials::CredentialResult<Option<String>> {
        self.saved.get_secret(account)
    }
    fn set_secret(&self, account: &str, secret: &str) -> crate::credentials::CredentialResult<()> {
        self.saved.set_secret(account, secret)
    }
    fn delete_secret(&self, account: &str) -> crate::credentials::CredentialResult<bool> {
        self.saved.delete_secret(account)
    }
    fn environment_variable(&self, name: &str) -> Option<String> {
        self.env
            .iter()
            .find(|(set, _)| *set == name)
            .map(|(_, value)| (*value).to_owned())
    }
}

/// An auth, a saved key, the environment, and the key the listing sends
/// (`Err` for missing credentials).
type SelectionCase = (
    &'static str,
    Option<&'static str>,
    Vec<(&'static str, &'static str)>,
    Result<Option<&'static str>, ()>,
);

// Covers: credential selection by auth mode. An AWS login always signs
// with the CLI's credentials, even beside AWS_BEARER_TOKEN_BEDROCK; the API
// key mode sends its variable over a saved key, else the saved key, and
// fails as missing credentials with neither.
// Owner: Bedrock discovery
#[test]
fn the_auth_mode_picks_the_key_or_sigv4() {
    let bedrock = provider::provider_descriptor("aws-bedrock").unwrap();
    let mode = |id| bedrock.auth_mode(id).unwrap();
    let cases: [SelectionCase; 5] = [
        ("aws-login", None, vec![], Ok(None)),
        (
            "aws-login",
            Some("saved"),
            vec![("AWS_BEARER_TOKEN_BEDROCK", "env")],
            Ok(None),
        ),
        (
            "aws-bedrock-api-key",
            Some("saved"),
            vec![],
            Ok(Some("saved")),
        ),
        (
            "aws-bedrock-api-key",
            Some("saved"),
            vec![("AWS_BEARER_TOKEN_BEDROCK", "env")],
            Ok(Some("env")),
        ),
        ("aws-bedrock-api-key", None, vec![], Err(())),
    ];
    for (auth, saved, env, expected) in cases {
        let store = TestStore {
            saved: Default::default(),
            env,
        };
        if let Some(saved) = saved {
            store
                .set_secret(crate::provider::AWS_BEDROCK_API_KEY_ACCOUNT, saved)
                .unwrap();
        }
        let key = listing_api_key(mode(auth), &store);
        assert_eq!(
            key.as_ref().map(Option::as_deref).map_err(drop),
            expected,
            "{auth} saved={saved:?}"
        );
        if let Ok(key) = key {
            let selected = BedrockAuth::select(AwsEnvironment::default(), key, None);
            assert_eq!(selected.is_api_key(), expected.unwrap().is_some(), "{auth}");
        }
    }
}

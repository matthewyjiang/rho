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

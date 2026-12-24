use pretty_assertions::assert_eq;

use super::*;

#[test]
fn maps_bedrock_ids_to_the_anthropic_model() {
    let cases = [
        ("anthropic.claude-3-5-haiku-20241022-v1:0", Some("claude-3-5-haiku-20241022")),
        ("us.anthropic.claude-sonnet-4-5-20250929-v1:0", Some("claude-sonnet-4-5-20250929")),
        ("global.anthropic.claude-opus-4-5-20251101-v1:0", Some("claude-opus-4-5-20251101")),
        ("anthropic.claude-sonnet-4-6", Some("claude-sonnet-4-6")),
        (
            "arn:aws:bedrock:us-west-2:111122223333:inference-profile/eu.anthropic.claude-opus-4-1-20250805-v1:0",
            Some("claude-opus-4-1-20250805"),
        ),
        (
            "arn:aws:bedrock:us-west-2::foundation-model/anthropic.claude-3-haiku-20240307-v1:0",
            Some("claude-3-haiku-20240307"),
        ),
        ("arn:aws:bedrock:us-west-2:111122223333:application-inference-profile/abc123", None),
        ("meta.llama3-70b-instruct-v1:0", None),
        ("us.meta.anthropic.fake-v1:0", None),
    ];
    for (bedrock, anthropic) in cases {
        assert_eq!(anthropic_model_id(bedrock), anthropic, "{bedrock}");
    }
}

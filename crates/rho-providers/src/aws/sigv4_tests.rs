use std::time::{Duration, UNIX_EPOCH};

use pretty_assertions::assert_eq;

use super::*;

/// 2015-08-30T12:36:00Z, the time of the AWS SigV4 test suite.
fn suite_time() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_440_938_160)
}

fn suite_credentials(session_token: Option<&str>) -> AwsCredentials {
    AwsCredentials::new(
        "AKIDEXAMPLE",
        "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        session_token.map(str::to_owned),
        None,
    )
}

fn header<'a>(headers: &'a SignedHeaders, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn signs_the_published_test_suite_requests() {
    struct Case {
        name: &'static str,
        method: &'static str,
        url: &'static str,
        authorization: &'static str,
    }
    let cases = [
        Case {
            name: "get-vanilla",
            method: "GET",
            url: "https://example.amazonaws.com/",
            authorization: "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31",
        },
        Case {
            name: "get-vanilla-query-order-key-case",
            method: "GET",
            url: "https://example.amazonaws.com/?Param2=value2&Param1=value1",
            authorization: "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500",
        },
        Case {
            name: "post-vanilla",
            method: "POST",
            url: "https://example.amazonaws.com/",
            authorization: "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5da7c1a2acd57cee7505fc6676e4e544621c30862966e37dddb68e92efbe5d6b",
        },
    ];
    for case in cases {
        let signed = sign(
            case.method,
            &Url::parse(case.url).unwrap(),
            &[],
            b"",
            &suite_credentials(None),
            &SigningScope {
                region: "us-east-1",
                service: "service",
                time: suite_time(),
            },
        );
        assert_eq!(
            (
                header(&signed, "authorization"),
                header(&signed, "x-amz-date")
            ),
            (Some(case.authorization), Some("20150830T123600Z")),
            "{}",
            case.name
        );
    }
}

#[test]
fn signs_the_session_token_and_extra_headers() {
    let signed = sign(
        "POST",
        &Url::parse("https://bedrock-runtime.us-west-2.example.test/model/a%3A0/invoke").unwrap(),
        &[("content-type", "application/json")],
        b"{}",
        &suite_credentials(Some("token")),
        &SigningScope {
            region: "us-west-2",
            service: "bedrock",
            time: suite_time(),
        },
    );
    let authorization = header(&signed, "authorization").unwrap();
    assert_eq!(
        (
            header(&signed, "x-amz-security-token"),
            authorization.split(", ").nth(1),
        ),
        (
            Some("token"),
            Some("SignedHeaders=content-type;host;x-amz-date;x-amz-security-token"),
        )
    );
}

#[test]
fn canonical_uri_encodes_an_encoded_segment_again() {
    for (path, canonical) in [
        ("/", "/"),
        (
            "/model/us.anthropic.claude-v1%3A0/invoke",
            "/model/us.anthropic.claude-v1%253A0/invoke",
        ),
        (
            "/model/arn%3Aaws%2Fx/invoke",
            "/model/arn%253Aaws%252Fx/invoke",
        ),
    ] {
        let url = Url::parse(&format!("https://example.test{path}")).unwrap();
        assert_eq!(canonical_uri(&url), canonical, "{path}");
    }
}

#[test]
fn hmac_matches_rfc_4231() {
    // Test cases 1 and 6 (a key longer than the block).
    for (key, message, mac) in [
        (
            vec![0x0b; 20],
            b"Hi There".to_vec(),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ),
        (
            vec![0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First".to_vec(),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
        ),
    ] {
        assert_eq!(hex::encode(hmac_sha256(&key, &message)), mac);
    }
}

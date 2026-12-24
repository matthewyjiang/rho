use pretty_assertions::assert_eq;

use super::*;

const CONFIG: &str = "
# comment
[default]
region = us-west-2

[profile work]
region = eu-west-1 # trailing comment
sso_session = corp
s3 =
  max_concurrent_requests = 20

[sso-session corp]
sso_start_url = https://example.test/start#/
sso_region = us-east-1
";

const CREDENTIALS: &str = "
[default]
aws_access_key_id = AKIDDEFAULT
aws_secret_access_key = secret

[work]
region = ap-south-1
";

#[test]
fn reads_profiles_from_both_files() {
    let files = ProfileFiles::parse(CONFIG, CREDENTIALS);
    let cases = [
        ("default", "region", Some("us-west-2")),
        ("default", "aws_access_key_id", Some("AKIDDEFAULT")),
        // The credentials file wins over config.
        ("work", "region", Some("ap-south-1")),
        ("work", "sso_session", Some("corp")),
        // Indented sub-properties are not keys of the profile.
        ("work", "max_concurrent_requests", None),
        ("missing", "region", None),
    ];
    for (profile, key, expected) in cases {
        assert_eq!(
            files
                .profile(profile)
                .as_ref()
                .and_then(|profile| profile.get(key)),
            expected,
            "{profile}.{key}"
        );
    }
    assert_eq!(
        files
            .sso_session("corp")
            .as_ref()
            .and_then(|session| session.get("sso_start_url")),
        // A `#` with no space before it belongs to the value.
        Some("https://example.test/start#/")
    );
}

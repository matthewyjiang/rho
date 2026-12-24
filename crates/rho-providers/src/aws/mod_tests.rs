use pretty_assertions::assert_eq;

use super::*;

/// Environment variables a case sets.
type Vars = Vec<(&'static str, &'static str)>;

#[test]
fn picks_the_region_in_precedence_order() {
    let files = ProfileFiles::parse(
        "[default]\nregion = us-west-1\n[profile work]\nregion = eu-west-1\n",
        "",
    );
    let cases: [(Option<&str>, Vars, Result<&str, ()>); 6] = [
        (
            Some("ap-south-1"),
            vec![("AWS_REGION", "us-east-2")],
            Ok("ap-south-1"),
        ),
        (
            None,
            vec![
                ("AWS_REGION", "us-east-2"),
                ("AWS_DEFAULT_REGION", "us-east-1"),
            ],
            Ok("us-east-2"),
        ),
        (
            None,
            vec![("AWS_DEFAULT_REGION", "us-east-1")],
            Ok("us-east-1"),
        ),
        (None, vec![("AWS_PROFILE", "work")], Ok("eu-west-1")),
        (None, vec![], Ok("us-west-1")),
        // A region becomes part of a host name.
        (Some("us-east-1.evil.test/"), vec![], Err(())),
    ];
    for (configured, vars, expected) in cases {
        let env = AwsEnvironment::read(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        });
        assert_eq!(
            resolve_region(configured, &env, &files).map_err(drop),
            expected.map(str::to_owned),
            "{configured:?} {vars:?}"
        );
    }
}

#[test]
fn debug_output_hides_secrets() {
    let env = AwsEnvironment::read(|name| match name {
        "AWS_ACCESS_KEY_ID" => Some("AKID".into()),
        "AWS_SECRET_ACCESS_KEY" | "AWS_SESSION_TOKEN" | "AWS_BEARER_TOKEN_BEDROCK" => {
            Some("hunter2".into())
        }
        _ => None,
    });
    let debug = format!("{env:?}");
    assert_eq!(
        (debug.contains("AKID"), debug.contains("hunter2")),
        (true, false)
    );
}

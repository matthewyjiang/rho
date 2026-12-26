use pretty_assertions::assert_eq;

use super::*;

/// Environment variables a case sets.
type Vars = Vec<(&'static str, &'static str)>;

#[test]
fn picks_the_region_in_precedence_order() {
    let cases: [(Option<&str>, Vars, Result<&str, ()>); 5] = [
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
        (None, vec![("AWS_PROFILE", "work")], Err(())),
        // A region becomes part of a host name.
        (Some("us-east-1.evil.test/"), vec![], Err(())),
    ];
    for (configured, vars, expected) in cases {
        let region = AwsEnvironment::read_region(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        });
        let env = AwsEnvironment { region, full: None };
        assert_eq!(
            resolve_region(configured, &env).map_err(drop),
            expected.map(str::to_owned),
            "{configured:?} {vars:?}"
        );
    }
}

#[test]
fn debug_output_hides_secrets() {
    let env = AwsEnvironment {
        region: Some("us-west-2".into()),
        full: Some(vec![("AWS_SECRET_ACCESS_KEY".into(), "hunter3".into())]),
    };
    let debug = format!("{env:?}");
    assert_eq!(
        (debug.contains("us-west-2"), debug.contains("hunter3")),
        (true, false)
    );
}

use super::*;

// Covers: a blank profile field means the CLI's default credentials, and a
// typed one is trimmed.
// Owner: TUI Bedrock login
#[test]
fn the_profile_field_names_a_profile_or_the_defaults() {
    for (typed, profile) in [("", None), ("   ", None), (" work ", Some("work"))] {
        assert_eq!(profile_from_field(typed).as_deref(), profile, "{typed:?}");
    }
}

// Covers: the region field starts with config's region, then AWS_REGION,
// then AWS_DEFAULT_REGION, then us-east-1.
// Owner: TUI Bedrock login
#[test]
fn the_region_field_starts_with_the_region_already_chosen() {
    let env = |vars: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            vars.iter()
                .find(|(set, _)| *set == name)
                .map(|(_, value)| (*value).to_owned())
        }
    };
    let both: &[(&str, &str)] = &[
        ("AWS_REGION", "us-west-2"),
        ("AWS_DEFAULT_REGION", "eu-west-1"),
    ];
    // Config's region, the environment, and the field's start.
    type Case = (
        Option<&'static str>,
        &'static [(&'static str, &'static str)],
        &'static str,
    );
    let cases: [Case; 4] = [
        (Some("ap-south-1"), both, "ap-south-1"),
        (None, both, "us-west-2"),
        (None, &[("AWS_DEFAULT_REGION", "eu-west-1")], "eu-west-1"),
        (None, &[], "us-east-1"),
    ];
    for (configured, vars, expected) in cases {
        assert_eq!(
            region_prefill(configured, env(vars)),
            expected,
            "{configured:?} {vars:?}"
        );
    }
}

// Covers: only the AWS login mode signs in through the AWS CLI; the API
// key mode takes a key after its region.
// Owner: TUI Bedrock login
#[test]
fn only_the_aws_login_runs_the_cli() {
    for (auth, aws) in [("aws-login", true), ("aws-bedrock-api-key", false)] {
        let target = rho_providers::model::catalog::login_target_for_auth(auth).unwrap();
        assert_eq!(target.provider, "aws-bedrock");
        assert_eq!(is_aws_login(&target), aws, "{auth}");
    }
}

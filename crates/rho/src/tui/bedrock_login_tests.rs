use super::*;

// Covers: the profile picker leads with the environment's credentials,
// keeps the CLI's order, never offers a profile that would read as that
// row, and maps each row back to the profile the login names.
// Owner: TUI Bedrock login
#[test]
fn profile_rows_map_back_to_the_profile_the_login_names() {
    let listed = [
        "default".to_owned(),
        "work".to_owned(),
        ENVIRONMENT_PROFILE.to_owned(),
    ];
    let values: Vec<_> = profile_items(&listed)
        .into_iter()
        .map(|item| item.value)
        .collect();
    assert_eq!(values, [ENVIRONMENT_PROFILE, "default", "work"]);
    for (value, profile) in [
        (ENVIRONMENT_PROFILE, None),
        ("default", Some("default")),
        ("work", Some("work")),
    ] {
        assert_eq!(profile_from_value(value).as_deref(), profile, "{value}");
    }
}

// Covers: the region picker offers config's region, then the AWS
// settings', ahead of the built-in list without repeating either, and
// focuses the first one named, else us-east-1.
// Owner: TUI Bedrock login
#[test]
fn region_rows_lead_with_the_regions_config_and_the_environment_name() {
    // The regions named first, the rows they lead, and the focused one.
    type Case = (
        &'static [Option<&'static str>],
        &'static [&'static str],
        &'static str,
    );
    let cases: [Case; 4] = [
        (&[None, None], &["us-east-1", "us-east-2"], "us-east-1"),
        (
            &[Some("eu-west-1"), Some("us-west-2")],
            &["eu-west-1", "us-west-2", "us-east-1"],
            "eu-west-1",
        ),
        (
            &[None, Some("us-west-2")],
            &["us-west-2", "us-east-1", "us-east-2"],
            "us-west-2",
        ),
        // A region the list lacks still leads when the settings name it.
        (
            &[None, Some("xx-test-9")],
            &["xx-test-9", "us-east-1"],
            "xx-test-9",
        ),
    ];
    for (first, leading, focus) in cases {
        let regions: Vec<_> = region_items(first)
            .into_iter()
            .map(|item| item.value)
            .collect();
        assert_eq!(&regions[..leading.len()], leading, "{first:?}");
        let mut unique = regions.clone();
        unique.dedup();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), regions.len(), "{first:?}: no repeats");
        assert_eq!(preferred_region(first), focus, "{first:?}");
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

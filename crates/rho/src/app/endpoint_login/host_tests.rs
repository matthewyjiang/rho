use pretty_assertions::assert_eq;

use super::*;

/// The Bedrock region and profile `repository`'s config records.
fn recorded(repository: &ConfigRepository) -> Option<(Option<String>, Option<String>)> {
    repository
        .load()
        .unwrap()
        .providers
        .bedrock_login()
        .map(|(region, profile)| (region.map(String::from), profile.map(String::from)))
}

// Covers: Bedrock's AWS login saves its profile and region for the daemon
// to read, and a login that fails puts back what was there, a working
// setup or none; one an edit replaced since is left alone. An API key's
// region keeps the profile.
// Owner: endpoint login (Bedrock record)
#[test]
fn a_failed_bedrock_login_puts_back_the_setup_it_replaced() {
    let aws = catalog::login_target_for_auth("aws-login").unwrap();
    let key = catalog::login_target_for_auth("aws-bedrock-api-key").unwrap();
    let working = "[providers.aws-bedrock]\nprofile = \"work\"\nregion = \"us-west-2\"\n";
    let some = |region: &str, profile: Option<&str>| {
        Some((Some(region.to_owned()), profile.map(String::from)))
    };
    for (before, edited_since, after_undo) in [
        ("", false, None),
        (working, false, some("us-west-2", Some("work"))),
        (working, true, some("ap-south-1", None)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, before).unwrap();
        let repository = ConfigRepository::new(Some(path));
        let (login, _) =
            HostLogin::bedrock_aws(&repository, aws.clone(), Some("other"), "eu-west-1").unwrap();
        login.save(&repository).unwrap();
        assert_eq!(
            recorded(&repository),
            some("eu-west-1", Some("other")),
            "{before:?}"
        );
        if edited_since {
            repository
                .update(|config| config.providers.set_bedrock_aws_login(None, "ap-south-1"))
                .unwrap()
                .unwrap();
        }
        login.undo(&repository).unwrap();
        assert_eq!(
            recorded(&repository),
            after_undo,
            "{before:?} edited={edited_since}"
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, working).unwrap();
    let repository = ConfigRepository::new(Some(path));
    let (login, _) = HostLogin::bedrock_key(&repository, key, "eu-central-1").unwrap();
    login.save(&repository).unwrap();
    assert_eq!(recorded(&repository), some("eu-central-1", Some("work")));
}

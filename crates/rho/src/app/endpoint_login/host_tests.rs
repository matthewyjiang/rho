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

// Covers: whatever ends a login before it succeeded puts back what its
// saved settings replaced, and one that succeeded keeps them.
// Owner: endpoint login (Bedrock record)
#[test]
fn a_saved_host_is_put_back_unless_the_login_succeeded() {
    let aws = catalog::login_target_for_auth("aws-login").unwrap();
    for (succeeded, region) in [(false, "us-west-2"), (true, "eu-west-1")] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[providers.aws-bedrock]\nregion = \"us-west-2\"\n").unwrap();
        let repository = ConfigRepository::new(Some(path));
        let (login, _) =
            HostLogin::bedrock_aws(&repository, aws.clone(), None, "eu-west-1").unwrap();
        let saved = SavedHost::save(login, &repository).unwrap();
        assert_eq!(
            recorded(&repository),
            Some((Some("eu-west-1".to_owned()), None))
        );
        if succeeded {
            saved.keep();
        } else {
            drop(saved);
        }
        assert_eq!(
            recorded(&repository),
            Some((Some(region.to_owned()), None)),
            "succeeded={succeeded}"
        );
    }
}

// Covers: a key login that fails puts back exactly the config it found, for
// every provider that saves settings before its key is checked, whether or
// not it was signed in to before.
// Owner: endpoint login
#[test]
fn a_failed_key_login_leaves_the_config_as_it_was() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    type Prepare = fn(&ConfigRepository) -> HostLogin;
    let ollama: Prepare = |repository| {
        HostLogin::builtin(repository, "ollama", "http://127.0.0.1:2/v1")
            .unwrap()
            .0
    };
    let custom: Prepare = |repository| {
        let api = OpenAiCompatibleApi::Responses;
        HostLogin::custom(repository, "lab", "http://127.0.0.1:2/v1", api)
            .unwrap()
            .0
    };
    let bedrock: Prepare = |repository| {
        let key = catalog::login_target_for_auth("aws-bedrock-api-key").unwrap();
        HostLogin::bedrock_key(repository, key, "eu-west-1")
            .unwrap()
            .0
    };
    for (before, prepare) in [
        ("", ollama),
        (
            "[providers.ollama]\nbase_url = \"http://127.0.0.1:1/v1\"\n",
            ollama,
        ),
        ("", custom),
        (
            "[providers.custom.lab]\nbase_url = \"http://127.0.0.1:1/v1\"\ncatalog = \"openai\"\n",
            custom,
        ),
        ("", bedrock),
        (
            "[providers.aws-bedrock]\nregion = \"us-west-2\"\nprofile = \"work\"\n",
            bedrock,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, before).unwrap();
        let repository = ConfigRepository::new(Some(path.clone()));
        let config = || std::fs::read_to_string(&path).unwrap();
        let saved = SavedHost::save(prepare(&repository), &repository).unwrap();
        assert_ne!(config(), before);
        drop(saved);
        assert_eq!(config(), before);
    }
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
}

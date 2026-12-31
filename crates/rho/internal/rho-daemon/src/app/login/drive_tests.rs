use pretty_assertions::assert_eq;

use super::*;

// Covers: an approved AWS login records its profile and region over what
// the login found, is done when they are recorded already, and leaves a
// change someone made to the table meanwhile alone, saying so.
// Owner: login driver
#[test]
fn an_approved_aws_login_leaves_a_table_changed_meanwhile_alone() {
    let found = "[providers.aws-bedrock]\nprofile = \"work\"\n";
    let approved = "[providers.aws-bedrock]\nregion = \"us-west-2\"\nprofile = \"work\"\n";
    let changed = "[providers.aws-bedrock]\nregion = \"eu-west-1\"\nprofile = \"other\"\n";
    let bedrock = *rho_providers::provider::provider_descriptor("aws-bedrock").unwrap();
    let refusal = "aws-bedrock changed during the login; start again";
    for (meanwhile, saved, kept) in [
        (found, Ok(()), approved),
        (approved, Ok(()), approved),
        (changed, Err(refusal.to_owned()), changed),
        ("", Err(refusal.to_owned()), ""),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let record = |text: &str| {
            std::fs::write(&path, text).unwrap();
            let repository = ConfigRepository::new(Some(path.clone()));
            repository
                .load()
                .unwrap()
                .providers
                .login_record(bedrock.name)
        };
        let expected = record(kept);
        let target = AwsLoginTarget {
            profile: Some("work".into()),
            region: Some("us-west-2".into()),
            recorded: record(found),
        };
        record(meanwhile);
        let repository = ConfigRepository::new(Some(path.clone()));
        let credentials = rho_providers::credentials::MemoryCredentialStore::default();
        let ended = Approval::Aws(target).save(bedrock, &repository, &credentials);
        assert_eq!(
            (
                ended.map_err(|error| error.to_string()),
                repository
                    .load()
                    .unwrap()
                    .providers
                    .login_record(bedrock.name)
            ),
            (saved, expected),
            "{meanwhile:?}"
        );
    }
}

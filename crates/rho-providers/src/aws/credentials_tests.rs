use pretty_assertions::assert_eq;

use super::*;

/// Environment variables a case sets.
type Vars = Vec<(&'static str, &'static str)>;

fn source(config: &str, credentials: &str, profile: &str) -> ProfileSource {
    let files = ProfileFiles::parse(config, credentials);
    profile_source(&files.profile(profile).unwrap(), &files)
}

#[test]
fn classifies_a_profile_by_its_credential_keys() {
    let sso = ProfileSource::Sso(SsoProfile {
        start_url: "https://example.test/start".into(),
        region: "us-east-1".into(),
        account_id: "111122223333".into(),
        role_name: "Dev".into(),
    });
    let cases = [
        (
            "static keys",
            "",
            "[p]\naws_access_key_id = AKID\naws_secret_access_key = secret\naws_session_token = token\n",
            ProfileSource::Static(AwsCredentials::new(
                "AKID",
                "secret",
                Some("token".into()),
                None,
            )),
        ),
        (
            "process",
            "[profile p]\ncredential_process = helper --json\n",
            "",
            ProfileSource::Process("helper --json".into()),
        ),
        (
            "sso session",
            "[profile p]\nsso_session = s\nsso_account_id = 111122223333\nsso_role_name = Dev\n[sso-session s]\nsso_start_url = https://example.test/start\nsso_region = us-east-1\n",
            "",
            sso.clone(),
        ),
        (
            "legacy sso",
            "[profile p]\nsso_start_url = https://example.test/start\nsso_region = us-east-1\nsso_account_id = 111122223333\nsso_role_name = Dev\n",
            "",
            sso,
        ),
        (
            "an incomplete SSO profile is refused, not skipped",
            "[profile p]\nsso_session = s\nsso_account_id = 1\n[sso-session s]\nsso_start_url = u\n",
            "[p]\naws_access_key_id = AKID\naws_secret_access_key = secret\n",
            ProfileSource::Unsupported(
                "the AWS SSO profile is incomplete; it needs sso_start_url, sso_region, sso_account_id, and sso_role_name",
            ),
        ),
        (
            "role assumption is refused, not skipped",
            "[profile p]\nrole_arn = arn:aws:iam::1:role/r\nsource_profile = default\n",
            "[p]\naws_access_key_id = AKID\naws_secret_access_key = secret\n",
            ProfileSource::Unsupported(
                "assuming a role from an AWS profile (role_arn) is not supported; use a profile with SSO, static keys, or credential_process",
            ),
        ),
        ("region only", "[profile p]\nregion = us-west-2\n", "", ProfileSource::Empty),
    ];
    for (name, config, credentials, expected) in cases {
        assert_eq!(source(config, credentials, "p"), expected, "{name}");
    }
}

#[tokio::test]
async fn resolves_through_the_chain_in_order() {
    let home = tempfile::tempdir().unwrap();
    let aws = home.path().join(".aws");
    std::fs::create_dir_all(&aws).unwrap();
    std::fs::write(
        aws.join("credentials"),
        "[default]\naws_access_key_id = AKIDFILE\naws_secret_access_key = file\n",
    )
    .unwrap();
    let home = home.path().to_str().unwrap().to_owned();
    let client = crate::reqwest_client_builder().build().unwrap();
    let cases: [(&str, Vars, Result<&str, &str>); 4] = [
        (
            "environment keys win over the profile",
            vec![
                ("AWS_ACCESS_KEY_ID", "AKIDENV"),
                ("AWS_SECRET_ACCESS_KEY", "env"),
            ],
            Ok("AKIDENV"),
        ),
        ("default profile", vec![], Ok("AKIDFILE")),
        (
            "a named profile that does not exist",
            vec![("AWS_PROFILE", "nope")],
            Err("AWS profile 'nope' is not in the AWS config or credentials file"),
        ),
        (
            "nothing configured",
            vec![
                ("AWS_SHARED_CREDENTIALS_FILE", "/nonexistent/credentials"),
                ("AWS_EC2_METADATA_DISABLED", "true"),
            ],
            Err("no AWS credentials found; set AWS_PROFILE or AWS_ACCESS_KEY_ID, run `aws sso login`, or configure the default profile"),
        ),
    ];
    for (name, vars, expected) in cases {
        let env = AwsEnvironment::read(|key| {
            (key == "HOME").then(|| home.clone()).or_else(|| {
                vars.iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).to_owned())
            })
        });
        let resolved = CredentialChain::new(env, client.clone())
            .credentials()
            .await;
        let resolved = match &resolved {
            Ok(credentials) => Ok(credentials.access_key_id()),
            Err(ModelError::Credentials(message)) => Err(message.as_str()),
            Err(other) => panic!("{name}: {other}"),
        };
        assert_eq!(resolved, expected, "{name}");
    }
}

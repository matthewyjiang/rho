use http::StatusCode;
use pretty_assertions::assert_eq;

use rho_providers::credentials::{CredentialResult, CredentialStore, MemoryCredentialStore};

use super::{load_config_and_store, status_check, ApiKeyAuth, CredentialWriteError, KeyCheck};
use crate::{app::config_repository::ConfigRepository, settled_file::clock};

// Covers: a sign-in or sign-out gives up before it opens any store while
// `config.toml` keeps changing, so no key is saved to or deleted from the
// default store instead of the one the finished file chooses.
// Owner: credential writes (the store a request writes).
#[test]
fn a_config_being_saved_opens_no_credential_store() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let repository = ConfigRepository::new(Some(path.clone()));
    std::fs::write(&path, "").unwrap();
    let mut lines = 0;
    clock::on_pause(move |_| {
        lines += 1;
        std::fs::write(&path, format!("# {lines}\n")).unwrap();
    });
    assert!(matches!(
        load_config_and_store(&repository),
        Err(CredentialWriteError::Config(_))
    ));
}

// Covers: what a failing models-endpoint status does to a key: 400 and 401
// refuse it, saying what failed; 403 saves it unchecked, since a key that
// may not list models may still run them; any other status saves it
// unchecked as unreachable (#1662).
// Owner: credential writes (API-key check).
#[test]
fn only_a_refusing_status_refuses_a_key() {
    let statuses = [
        StatusCode::BAD_REQUEST,
        StatusCode::UNAUTHORIZED,
        StatusCode::FORBIDDEN,
        StatusCode::NOT_FOUND,
    ];
    assert_eq!(
        statuses.map(|status| status_check(status, "OpenAI").map_err(|error| error.to_string())),
        [
            Err(
                "OpenAI refused the key: its models endpoint answered HTTP 400 Bad Request"
                    .to_owned()
            ),
            Err(
                "OpenAI refused the key: its models endpoint answered HTTP 401 Unauthorized"
                    .to_owned()
            ),
            Ok(KeyCheck::Forbidden),
            Ok(KeyCheck::Unreachable("HTTP 404 Not Found".into())),
        ]
    );
}

/// A store whose party has `AWS_REGION` set to `region`, if any.
struct InRegion {
    saved: MemoryCredentialStore,
    region: Option<&'static str>,
}

impl CredentialStore for InRegion {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.saved.get_secret(account)
    }
    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.saved.set_secret(account, secret)
    }
    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.saved.delete_secret(account)
    }
    fn environment_variable(&self, name: &str) -> Option<String> {
        self.region
            .filter(|_| name == "AWS_REGION")
            .map(str::to_owned)
    }
}

// Covers: a first Bedrock key records the region of the environment of
// whoever saves it, keeps one the table names, and is refused when neither
// names one, since no request could be sent with it.
// Owner: credential writes (Bedrock's first key).
#[test]
fn a_bedrock_key_needs_a_region() {
    let table = "[providers.aws-bedrock]\nregion = \"eu-west-1\"\n";
    for (before, environment, recorded) in [
        ("", Some("us-west-2"), Ok("us-west-2")),
        (table, Some("us-west-2"), Ok("eu-west-1")),
        (table, None, Ok("eu-west-1")),
        ("", None, Err("AWS_REGION")),
        ("", Some("not a region"), Err("AWS_REGION")),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, before).unwrap();
        let repository = ConfigRepository::new(Some(path));
        let store = InRegion {
            saved: MemoryCredentialStore::default(),
            region: environment,
        };
        let login = ApiKeyAuth::resolve("aws-bedrock-api-key", &store).unwrap();
        let mut config = repository.load().unwrap();
        let settled = login.settle_region(&mut config, &store);
        match recorded {
            Ok(region) => {
                settled.unwrap();
                login.record_login(&repository, &config).unwrap();
                let config = repository.load().unwrap();
                assert_eq!(config.providers.aws_region("aws-bedrock"), Some(region));
            }
            Err(names) => {
                let refusal = settled.unwrap_err().to_string();
                assert!(refusal.contains(names), "{refusal}");
            }
        }
    }
}

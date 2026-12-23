use http::StatusCode;
use pretty_assertions::assert_eq;

use rho_providers::credentials::CredentialStoreBackend;

use super::{load_config_and_store, status_check, CredentialWriteError, KeyCheck};
use crate::{app::config_repository::ConfigRepository, config::Config, settled_file::clock};

// Covers: a sign-in or sign-out that catches `config.toml` during a save
// reads the store the finished file chooses, and gives up before it opens
// any store while the file keeps changing, so no key is saved to or deleted
// from the default store instead.
// Owner: credential writes (the store a request writes).
#[test]
fn a_config_being_saved_chooses_no_other_credential_store() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let repository = ConfigRepository::new(Some(path.clone()));
    std::fs::write(&path, "").unwrap();
    let (saving, mut lines) = (path.clone(), 0);
    clock::on_pause(move |_| {
        lines += 1;
        std::fs::write(&saving, format!("# {lines}\n")).unwrap();
    });
    assert!(matches!(
        load_config_and_store(&repository),
        Err(CredentialWriteError::Config(_))
    ));

    let mut finished = false;
    clock::on_pause(move |_| {
        if !std::mem::replace(&mut finished, true) {
            std::fs::write(&path, "[behavior]\ncredential_store = \"file\"\n").unwrap();
        }
    });
    let store = repository
        .load()
        .map(|config: Config| config.credential_store);
    assert_eq!(store.unwrap(), Some(CredentialStoreBackend::File));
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

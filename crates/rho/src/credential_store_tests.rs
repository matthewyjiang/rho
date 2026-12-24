use std::fs;

use pretty_assertions::assert_eq;
use rho_providers::credentials::{save_openrouter_oauth_key, MemoryCredentialStore};

use super::*;

fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    crate::paths::process_env_lock()
}

// Covers: an environment backend overrides the configured one and says so,
// config comes next, the OS store is the default, and an unknown
// environment value is an error instead of a silent fallback.
// Owner: credential store backend resolution
#[test]
fn environment_backend_overrides_config_and_rejects_unknown_values() {
    use CredentialStoreBackend::{File, Os};
    let resolve = |environment: Option<&str>, config| {
        selection::parse_environment(environment)
            .map(|environment| StoreSelection::resolve(environment, config))
    };
    let selected = |backend, selected_by| StoreSelection {
        backend,
        selected_by,
    };
    assert_eq!(
        [
            resolve(Some("os"), Some(File)).unwrap(),
            resolve(Some(" "), Some(File)).unwrap(),
            resolve(None, None).unwrap(),
        ],
        [
            selected(Os, SelectedBy::Environment),
            selected(File, SelectedBy::Config),
            selected(Os, SelectedBy::Default),
        ]
    );
    assert!(resolve(Some("plaintext-maybe"), Some(File)).is_err());
}

#[test]
fn set_backend_persists_in_config() {
    let _guard = env_lock();
    let rho_dir = tempfile::tempdir().unwrap();
    let path = rho_dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"
"#,
    )
    .unwrap();

    let previous = std::env::var_os("RHO_HOME");
    std::env::set_var("RHO_HOME", rho_dir.path());

    // Use the file backend so CI hosts without an OS keyring still exercise
    // persistence + activation.
    let result = std::panic::catch_unwind(|| {
        let saved = set_backend(CredentialStoreBackend::File, Some(path.clone())).unwrap();
        assert_eq!(saved, path);

        let config = Config::load(Some(path.clone())).unwrap();
        assert_eq!(config.credential_store, Some(CredentialStoreBackend::File));
        let text = fs::read_to_string(saved).unwrap();
        assert!(text.contains("credential_store = \"file\""));
    });

    match previous {
        Some(value) => std::env::set_var("RHO_HOME", value),
        None => std::env::remove_var("RHO_HOME"),
    }
    result.unwrap();
}

#[test]
fn configured_provider_rebuild_uses_selected_auth_mode() {
    let store = Arc::new(MemoryCredentialStore::default());
    save_openrouter_oauth_key(store.as_ref(), "oauth-secret").unwrap();
    let config = Config::with_model("openrouter", "openai/gpt-4o", "openrouter-oauth");

    let provider = build_provider_from_config(&config, store).unwrap();

    assert_eq!(provider.identity().provider, "openrouter");
    assert_eq!(provider.identity().model, "openai/gpt-4o");
}

// Covers: the legacy choice is used by each start, and its file goes only once
// the default config holds a choice: not when the save fails, and not for
// another config. A choice in config wins over the file.
// Owner: credential store backend resolution
#[test]
fn a_legacy_choice_stays_until_the_default_config_has_one() {
    use CredentialStoreBackend::{File, Os};
    let _guard = env_lock();
    // A relative `RHO_HOME`, while a start makes its config's path absolute.
    let rho_dir = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let legacy_path = rho_dir.path().join(LEGACY_POLICY_FILE);
    let previous = std::env::var_os("RHO_HOME");
    std::env::set_var("RHO_HOME", rho_dir.path().file_name().unwrap());

    let result = std::panic::catch_unwind(|| {
        let default = rho_dir.path().join("config.toml");
        let other = rho_dir.path().join("other.toml");
        // What the start uses, what config then says, and whether the file stays.
        let start = |path: &Path| {
            let mut config = Config::load(Some(path.to_path_buf())).unwrap();
            initialize_from_config(&mut config, path).unwrap();
            let saved = Config::load(Some(path.to_path_buf())).unwrap();
            (
                config.credential_store,
                saved.credential_store,
                legacy_path.exists(),
            )
        };
        fs::write(&legacy_path, "file\n").unwrap();
        let locked = crate::config_writer::edit_lock::acquire_edit_lock(&default).unwrap();
        assert_eq!(start(&default), (Some(File), None, true));
        assert_eq!(saved_policy_backend(None).unwrap(), Some(File));
        drop(locked);
        assert_eq!(start(&other), (Some(File), Some(File), true));
        assert_eq!(start(&default), (Some(File), Some(File), false));

        fs::write(&default, "[behavior]\ncredential_store = \"os\"\n").unwrap();
        fs::write(&legacy_path, "file\n").unwrap();
        assert_eq!(start(&default), (Some(Os), Some(Os), false));
    });

    match previous {
        Some(value) => std::env::set_var("RHO_HOME", value),
        None => std::env::remove_var("RHO_HOME"),
    }
    result.unwrap();
}

// Covers: a first credential read while `config.toml` keeps changing opens
// no store, which would stay the process's, while a file that is broken
// still leaves the default one and an environment choice needs no file.
// Owner: credential store backend resolution
#[test]
fn a_config_still_being_saved_chooses_no_store() {
    use CredentialStoreBackend::{File, Os};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    fs::write(&path, "").unwrap();
    let read = || Ok(Config::load(Some(path.clone()))?.credential_store);
    let (saving, mut lines) = (path.clone(), 0);
    crate::settled_file::clock::on_pause(move |_| {
        lines += 1;
        fs::write(&saving, format!("# {lines}\n")).unwrap();
    });
    assert!(matches!(
        backend_from(None, read),
        Err(CredentialError::StoreUnavailable(_))
    ));
    assert_eq!(backend_from(Some(File), read).unwrap(), File);

    crate::settled_file::clock::on_pause(|_| {});
    fs::write(&path, "[behavior").unwrap();
    assert_eq!(backend_from(None, read).unwrap(), Os);
}
